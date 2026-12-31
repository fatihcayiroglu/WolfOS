//! Exceptions as Windows programs know them (ADR-0515): what a fault becomes,
//! who is asked about it, and unwinding to who takes it.
//!
//! The walk up the stack is `wolfos_winpe::unwind`'s. This program's own
//! functions have no unwinding tables. The only ones between a program's frames
//! are those that ask its handlers about an exception, and from there the walk
//! goes on where that exception was raised (`Asked`).

use alloc::vec::Vec;
use core::arch::global_asm;

use crate::Word;
use crate::global::Global;
use crate::load;
use crate::machine::{self, FLAGS, State, Trap};
use crate::{memory, thread};
use wolfos_winpe::unwind::{self, Function, Handler, Registers};

pub const ACCESS_VIOLATION: u32 = 0xc000_0005;
const BREAKPOINT: u32 = 0x8000_0003;
const GUARD_PAGE: u32 = 0x8000_0001;
const STACK_OVERFLOW: u32 = 0xc000_00fd;
const FAST_FAIL: u32 = 0xc000_0409;
const UNWIND: u32 = 0xc000_0027;
/// C++: where to go on is asked of a function of the program.
pub const CONSOLIDATE: u32 = 0x8000_0029;
pub const LONG_JUMP: u32 = 0x8000_0026;

const NONCONTINUABLE: u32 = 1;
const UNWINDING: u32 = 2;
const EXIT_UNWIND: u32 = 4;
pub const TARGET_UNWIND: u32 = 0x20;
/// Any of these: the frames are being left, nobody is asked.
pub const LEAVING: u32 = 0x66;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Record {
    pub code: u32,
    pub flags: u32,
    pub next: Word,
    pub address: Word,
    pub count: u32,
    pub gap: u32,
    pub information: [Word; 15],
}
impl Record {
    pub const NONE: Self = Self { code: 0, flags: 0, next: 0, address: 0, count: 0, gap: 0, information: [0; 15] };
}

/// Windows' CONTEXT for x86-64.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct Context {
    home: [Word; 6],
    what: u32,
    mxcsr: u32,
    segments: [u16; 6],
    flags: u32,
    debug: [Word; 6],
    /// RAX, RCX, RDX, RBX, RSP, RBP, RSI, RDI, R8 to R15.
    general: [Word; 16],
    pub rip: Word,
    /// As FXSAVE writes it.
    float: [u8; 512],
    vector: [Word; 58],
}
const CONTEXT_BYTES: usize = core::mem::size_of::<Context>();
const _: () = assert!(CONTEXT_BYTES == 1232 && core::mem::size_of::<Record>() == 152);
const _: () = assert!(core::mem::offset_of!(Context, general) == 0x78 && core::mem::offset_of!(Context, float) == 0x100);

const RAX: usize = 0;
const RSP: usize = 4;
/// Where `State` keeps each of `Context::general` but RSP.
const PLACE: [usize; 16] = [14, 12, 11, 13, 0, 8, 10, 9, 7, 6, 5, 4, 3, 2, 1, 0];

impl Context {
    fn of(state: &State, vectors: *const u8) -> Self {
        let mut general = PLACE.map(|n| state.r[n]);
        general[RSP] = state.rsp;
        let mut float = [0; 512];
        // SAFETY: XSAVE and FXSAVE both begin with these 512 bytes.
        unsafe { float.as_mut_ptr().copy_from_nonoverlapping(vectors, 512) };
        let mxcsr = u32::from_le_bytes([float[24], float[25], float[26], float[27]]);
        Self {
            home: [0; 6],
            what: 0x10_000f,
            mxcsr,
            segments: [0x33, 0x2b, 0x2b, 0x53, 0x2b, 0x2b],
            flags: state.flags as u32,
            debug: [0; 6],
            general,
            rip: state.rip,
            float,
            vector: [0; 58],
        }
    }

    fn state(&self) -> State {
        let mut state = State { r: [0; 15], rip: self.rip, flags: Word::from(self.flags), rsp: self.general[RSP] };
        for (n, &place) in PLACE.iter().enumerate().filter(|&(n, _)| n != RSP) {
            state.r[place] = self.general[n];
        }
        state
    }

    /// The parts `what` names, of another.
    fn take(&mut self, from: &Self, what: u32) {
        if what & 1 != 0 {
            (self.rip, self.flags, self.general[RSP]) = (from.rip, from.flags, from.general[RSP]);
            (self.segments[0], self.segments[5]) = (from.segments[0], from.segments[5]);
        }
        if what & 2 != 0 {
            let rsp = self.general[RSP];
            self.general = from.general;
            self.general[RSP] = rsp;
        }
        if what & 4 != 0 {
            self.segments[1..5].copy_from_slice(&from.segments[1..5]);
        }
        if what & 8 != 0 {
            (self.float, self.mxcsr) = (from.float, from.mxcsr);
        }
        if what & 16 != 0 {
            self.debug = from.debug;
        }
    }

    /// The first two arguments of `win_throw`, and who called it.
    pub fn thrown(&self) -> (Word, Word, Word) {
        (self.general[1], self.general[2], self.rip)
    }

    fn registers(&self) -> Registers {
        let xmm = core::array::from_fn(|n| {
            let mut bytes = [0; 16];
            bytes.copy_from_slice(&self.float[160 + n * 16..176 + n * 16]);
            u128::from_le_bytes(bytes)
        });
        Registers { general: self.general, rip: self.rip, xmm }
    }

    fn set(&mut self, registers: &Registers) {
        self.general = registers.general;
        self.rip = registers.rip;
        for (n, xmm) in registers.xmm.iter().enumerate() {
            self.float[160 + n * 16..176 + n * 16].copy_from_slice(&xmm.to_le_bytes());
        }
    }
}

#[repr(C)]
struct Pointers {
    record: *mut Record,
    context: *mut Context,
}

/// What a handler is told besides the exception: DISPATCHER_CONTEXT.
#[repr(C)]
pub struct Dispatcher {
    pub pc: Word,
    base: Word,
    /// Its entry in the image's table.
    pub function: Word,
    frame: Word,
    target: Word,
    context: *mut Context,
    handler: Word,
    pub data: Word,
    history: Word,
    scope: u32,
    gap: u32,
}

/// Handlers of the program that are being asked: by which thread, and about an
/// exception raised where.
struct Asked {
    thread: u32,
    context: *const Context,
}

struct Faults {
    asked: Vec<Asked>,
    /// `AddVectoredExceptionHandler`'s functions, in the order they are asked.
    first: Vec<Word>,
    last: Word,
}

static FAULTS: Global<Faults> = Global::new(Faults { asked: Vec::new(), first: Vec::new(), last: 0 });

global_asm!(
    // Every register of the caller of the function this is in, whose return
    // address is at RSP + `above`, into the CONTEXT at `to`. RAX is lost.
    ".macro KEEP_CONTEXT to, above",
    "    mov [\\to + 0x78], rax",
    "    pushfq",
    "    pop rax",
    "    mov [\\to + 0x44], eax",
    "    mov [\\to + 0x80], rcx",
    "    mov [\\to + 0x88], rdx",
    "    mov [\\to + 0x90], rbx",
    "    lea rax, [rsp + \\above + 8]",
    "    mov [\\to + 0x98], rax",
    "    mov [\\to + 0xa0], rbp",
    "    mov [\\to + 0xa8], rsi",
    "    mov [\\to + 0xb0], rdi",
    "    mov [\\to + 0xb8], r8",
    "    mov [\\to + 0xc0], r9",
    "    mov [\\to + 0xc8], r10",
    "    mov [\\to + 0xd0], r11",
    "    mov [\\to + 0xd8], r12",
    "    mov [\\to + 0xe0], r13",
    "    mov [\\to + 0xe8], r14",
    "    mov [\\to + 0xf0], r15",
    "    mov rax, [rsp + \\above]",
    "    mov [\\to + 0xf8], rax",
    "    stmxcsr [\\to + 0x34]",
    "    fxsave64 [\\to + 0x100]",
    "    mov dword ptr [\\to + 0x30], 0x10000f",
    "    mov dword ptr [\\to + 0x38], 0x2b0033",
    "    mov dword ptr [\\to + 0x3c], 0x53002b",
    "    mov dword ptr [\\to + 0x40], 0x2b002b",
    ".endm",
    ".global win_capture",
    "win_capture:",
    "    KEEP_CONTEXT rcx, 0",
    "    mov rax, [rcx + 0x78]",
    "    ret",
    // These two get the caller's registers on the stack and never return.
    ".global win_raise",
    "win_raise:",
    "    sub rsp, 1240",
    "    KEEP_CONTEXT rsp, 1240",
    "    mov rdi, rsp",
    "    call {raised}",
    "    ud2",
    ".global win_throw",
    "win_throw:",
    "    sub rsp, 1240",
    "    KEEP_CONTEXT rsp, 1240",
    "    mov rdi, rsp",
    "    call {thrown}",
    "    ud2",
    ".global win_unwind",
    "win_unwind:",
    "    sub rsp, 1240",
    "    KEEP_CONTEXT rsp, 1240",
    "    mov rdi, rsp",
    "    call {unwound}",
    "    ud2",
    // `_setjmp(buffer, frame)`: what a function keeps for its caller, as
    // _JUMP_BUFFER has it. And `longjmp(buffer, value)`.
    ".global win_setjmp",
    "win_setjmp:",
    "    mov [rcx], rdx",
    "    mov [rcx + 8], rbx",
    "    lea rax, [rsp + 8]",
    "    mov [rcx + 0x10], rax",
    "    mov [rcx + 0x18], rbp",
    "    mov [rcx + 0x20], rsi",
    "    mov [rcx + 0x28], rdi",
    "    mov [rcx + 0x30], r12",
    "    mov [rcx + 0x38], r13",
    "    mov [rcx + 0x40], r14",
    "    mov [rcx + 0x48], r15",
    "    mov rax, [rsp]",
    "    mov [rcx + 0x50], rax",
    "    stmxcsr [rcx + 0x58]",
    "    fnstcw [rcx + 0x5c]",
    "    movdqu [rcx + 0x60], xmm6",
    "    movdqu [rcx + 0x70], xmm7",
    "    movdqu [rcx + 0x80], xmm8",
    "    movdqu [rcx + 0x90], xmm9",
    "    movdqu [rcx + 0xa0], xmm10",
    "    movdqu [rcx + 0xb0], xmm11",
    "    movdqu [rcx + 0xc0], xmm12",
    "    movdqu [rcx + 0xd0], xmm13",
    "    movdqu [rcx + 0xe0], xmm14",
    "    movdqu [rcx + 0xf0], xmm15",
    "    xor eax, eax",
    "    ret",
    ".global win_longjmp",
    "win_longjmp:",
    "    sub rsp, 1240",
    "    KEEP_CONTEXT rsp, 1240",
    "    mov rdi, rsp",
    "    call {jumped}",
    "    ud2",
    jumped = sym jumped,
    raised = sym raised,
    thrown = sym crate::cxx::throw,
    unwound = sym unwound,
);

unsafe extern "C" {
    /// `RtlCaptureContext`, `RaiseException` and `RtlUnwindEx`, as programs
    /// call them.
    pub fn win_capture();
    pub fn win_raise();
    pub fn win_unwind();
    /// `_CxxThrowException`.
    pub fn win_throw();
    /// `_setjmp` and `longjmp`.
    pub fn win_setjmp();
    pub fn win_longjmp();
}

pub use crate::catch::handler as win_cxx_handler;

/// A new thread's TEB: nobody is there to be asked yet, which here nothing says.
pub fn first_frame(_teb: *mut u8) {}

/// This thread's stack.
struct Stack(Word, Word);
impl Stack {
    fn mine() -> Self {
        let teb = thread::teb().cast::<Word>();
        // SAFETY: the TEB begins with where the stack ends and begins.
        unsafe { Self(teb.add(2).read(), teb.add(1).read()) }
    }
    fn holds(&self, at: Word, bytes: Word) -> bool {
        at >= self.0 && at.checked_add(bytes).is_some_and(|end| end <= self.1)
    }
}
impl unwind::Memory for Stack {
    fn word(&self, at: Word) -> Option<Word> {
        // SAFETY: on this thread's stack, which is mapped.
        self.holds(at, 8).then(|| unsafe { (at as *const Word).read_unaligned() })
    }
}

/// A fault of the program becomes an exception: the state in which it is asked
/// about, on the stack it has, below where it was.
pub fn raise(trap: &Trap, vectors: *const u8) -> State {
    let state = &trap.state;
    let mut is_full = false;
    if trap.vector == 14 {
        let to_run = trap.error & 16 != 0;
        if (to_run || trap.error & 2 != 0) && memory::turn(trap.address as Word, to_run) {
            return *state;
        }
        is_full = thread::stack_is_full(trap.address as Word);
        // Ours goes on, on what there is now; the program hears of it when it
        // comes there itself.
        if is_full && load::own_code(state.rip) {
            return *state;
        }
    }
    let is_guard = trap.vector == 14 && !is_full && memory::is_guard(trap.address as Word);
    let (code, information): (u32, &[Word]) = match (trap.vector, trap.error) {
        (0, _) => (0xc000_0094, &[]),
        (1, _) => (0x8000_0004, &[]),
        // INT 3 and INT 0x29 are not this program's to call: the number is in
        // the error code.
        (13, 0x1a) => (BREAKPOINT, &[]),
        (13, 0x14a) => (FAST_FAIL, &[]),
        (6, _) => (0xc000_001d, &[]),
        (14, error) => (if is_full { STACK_OVERFLOW } else if is_guard { GUARD_PAGE } else { ACCESS_VIOLATION }, &[if error & 16 != 0 { 8 } else { error >> 1 & 1 }, trap.address]),
        (16 | 19, _) => (float_error(trap.vector, vectors), &[]),
        (17, _) => (0x8000_0002, &[]),
        _ => (ACCESS_VIOLATION, &[0, Word::MAX]),
    };
    if load::own_code(state.rip) || code == FAST_FAIL {
        // What the program gave a function of ours was not its memory, or it
        // found itself damaged. There is nobody to ask.
        println!("win: the program ended: error {code:#x} at {:#x}, address {:#x}", load::place(state.rip), trap.address);
        wolfos::exit(code as i32);
    }
    let stack = Stack::mine();
    let room = (CONTEXT_BYTES + core::mem::size_of::<Record>()) as Word;
    let context = state.rsp.wrapping_sub(room) & !15;
    if !stack.holds(context.wrapping_sub(0x4000), 0x4000 + room) {
        println!("win: the program ended: its stack is full, at {:#x}", load::place(state.rip));
        wolfos::exit(STACK_OVERFLOW as i32);
    }
    let record = context + CONTEXT_BYTES as Word;
    let mut told = Record { code, flags: 0, next: 0, address: state.rip, count: information.len() as u32, gap: 0, information: [0; 15] };
    told.information[..information.len()].copy_from_slice(information);
    // SAFETY: free room on the thread's stack, as was just checked.
    unsafe {
        (context as *mut Context).write(Context::of(state, vectors));
        (record as *mut Record).write(told);
    }
    let mut to = State { rip: dispatch as *const () as Word, flags: FLAGS, rsp: context - 8, ..State::default() };
    // RDI and RSI.
    (to.r[9], to.r[10]) = (context, record);
    to
}

fn float_error(vector: Word, vectors: *const u8) -> u32 {
    // SAFETY: the area begins as FXSAVE writes it.
    let (status, mxcsr) = unsafe { (u32::from(vectors.add(2).cast::<u16>().read()), vectors.add(24).cast::<u32>().read()) };
    let raised = if vector == 16 { status } else { mxcsr & !(mxcsr >> 7) };
    match raised & 0x3f {
        r if r & 1 != 0 => 0xc000_0090,
        r if r & 4 != 0 => 0xc000_008e,
        r if r & 8 != 0 => 0xc000_0091,
        r if r & 16 != 0 => 0xc000_0093,
        r if r & 2 != 0 => 0xc000_008d,
        _ => 0xc000_008f,
    }
}

/// `RaiseException(code, flags, count, arguments)`.
extern "C" fn raised(context: *mut Context) -> ! {
    // SAFETY: on this stack, written by `win_raise`.
    let [_, code, flags, _] = unsafe { &(*context).general }.first_chunk::<4>().copied().unwrap_or_default();
    // SAFETY: as above.
    let (count, arguments, address) = unsafe { ((*context).general[8], (*context).general[9], (*context).rip) };
    let count = if arguments == 0 { 0 } else { (count as u32).min(15) };
    let mut record =
        Record { code: code as u32, flags: flags as u32 & NONCONTINUABLE, next: 0, address, count, gap: 0, information: [0; 15] };
    for n in 0..count as usize {
        // SAFETY: the caller says that there are so many.
        record.information[n] = unsafe { (arguments as *const Word).add(n).read_unaligned() };
    }
    dispatch(context, &mut record)
}

/// One frame of the walk.
struct Frame {
    up: Registers,
    frame: Word,
    base: Word,
    function: Word,
    handler: Option<Handler>,
}

/// The frame `context` is in. Out of our own code it goes on with what the
/// innermost exception was raised in.
fn walk(context: &mut Context, stack: &Stack) -> Option<Frame> {
    if load::own_code(context.rip) {
        let sp = context.general[RSP];
        let me = thread::id();
        let faults = FAULTS.get();
        let asked = faults.asked.iter().rev().find(|a| a.thread == me && a.context as Word > sp)?;
        // SAFETY: it stays on the stack while its handlers are asked.
        *context = unsafe { *asked.context };
    }
    let registers = context.registers();
    let (base, image, table) = load::image_at(context.rip)?;
    let rip = (context.rip - base) as u32;
    let found = table.and_then(|table| unwind::find(image, table, rip));
    let Some(function) = found else {
        let up = unwind::leaf(&registers, stack)?;
        return Some(Frame { up, frame: registers.general[RSP], base, function: 0, handler: None });
    };
    let step = unwind::step(image, base, function, &registers, stack)?;
    // A stack that does not get shorter is no stack.
    if step.caller.general[RSP] <= registers.general[RSP] {
        return None;
    }
    Some(Frame { up: step.caller, frame: step.frame, base, function: base + function.at as Word, handler: step.handler })
}

type Asks = extern "win64" fn(*mut Record, Word, *mut Context, *mut Dispatcher) -> i32;

/// Ask everyone the program has for this, from the innermost out.
pub extern "C" fn dispatch(context: *mut Context, record: *mut Record) -> ! {
    let me = thread::id();
    FAULTS.get().asked.push(Asked { thread: me, context });
    let pointers = Pointers { record, context };
    let first = FAULTS.get().first.clone();
    for handler in first {
        // SAFETY: the program said that this is a function of this kind.
        let handler: extern "win64" fn(*const Pointers) -> i32 = unsafe { core::mem::transmute(handler) };
        if handler(&pointers) == -1 {
            go_on(context);
        }
    }
    let stack = Stack::mine();
    // SAFETY: both are on this thread's stack, and stay.
    let mut at = unsafe { *context };
    while let Some(frame) = walk(&mut at, &stack) {
        let mut here = at;
        if let Some(handler) = frame.handler.filter(|h| h.kind & 1 != 0) {
            let mut told = Dispatcher {
                pc: at.rip,
                base: frame.base,
                function: frame.function,
                frame: frame.frame,
                target: 0,
                context: &mut here,
                handler: frame.base + Word::from(handler.at),
                data: frame.base + handler.data as Word,
                history: 0,
                scope: 0,
                gap: 0,
            };
            // SAFETY: the image's table says that this is its handler.
            let ask: Asks = unsafe { core::mem::transmute(told.handler) };
            // SAFETY: as above.
            if ask(record, frame.frame, context, &mut told) == 0 && unsafe { (*record).flags } & NONCONTINUABLE == 0 {
                go_on(context);
            }
        }
        at.set(&frame.up);
    }
    let last = FAULTS.get().last;
    // SAFETY: the program said that this is a function of this kind.
    let answer = (last != 0).then(|| unsafe { core::mem::transmute::<Word, extern "win64" fn(*const Pointers) -> i32>(last) }(&pointers));
    if answer == Some(-1) {
        go_on(context);
    }
    // SAFETY: as above.
    let record = unsafe { *record };
    if answer != Some(1) {
        println!("win: the program ended: exception {:#x} at {:#x}", record.code, load::place(record.address));
        if let Some(name) = crate::cxx::name(&record) {
            println!("win: nobody caught a {name}");
        }
        if record.code == ACCESS_VIOLATION {
            let how = match record.information[0] { 0 => "read", 1 => "written", _ => "run" };
            println!("win: {:#x} can not be {how}", record.information[1]);
            // SAFETY: as above.
            let top = unsafe { (*context).general[RSP] };
            if let Some(from) = Some(record.information[0]).filter(|&how| how == 8).and_then(|_| unwind::Memory::word(&Stack::mine(), top)) {
                println!("win: it was called before {:#x}", load::place(from));
            }
        }
    }
    crate::process::end(record.code)
}

/// `RtlUnwindEx(frame, target, record, value, context, history)`.
extern "C" fn unwound(context: *mut Context) -> ! {
    // SAFETY: on this stack, written by `win_unwind`.
    let context = unsafe { *context };
    let [_, frame, target, ..] = context.general;
    unwind_to(context, frame, target, context.general[8] as *mut Record, context.general[9])
}

/// `longjmp(buffer, value)`: with a frame in the buffer, those above it are
/// told that they are left.
extern "C" fn jumped(context: *mut Context) -> ! {
    // SAFETY: on this stack, written by `win_longjmp`.
    let context = unsafe { *context };
    let [_, buffer, value, ..] = context.general;
    let value = Word::from((value as u32).max(1));
    let frame = crate::raw::get(buffer as *const Word);
    if frame == 0 {
        jump(context, buffer, value);
    }
    let mut record = Record { code: LONG_JUMP, flags: 0, next: 0, address: context.rip, count: 1, gap: 0, information: [0; 15] };
    record.information[0] = buffer;
    let target = crate::raw::get((buffer + 0x50) as *const Word);
    unwind_to(context, frame, target, &mut record, value)
}

/// Go on where `setjmp` returned, which now returns `value`.
fn jump(mut context: Context, buffer: Word, value: Word) -> ! {
    let word = |at: Word| crate::raw::get((buffer + at) as *const Word);
    context.general[RAX] = value;
    // RBX, RSP, RBP, RSI, RDI and R12 to R15.
    for (n, register) in [3, 4, 5, 6, 7, 12, 13, 14, 15].into_iter().enumerate() {
        context.general[register] = word(8 + 8 * n as Word);
    }
    context.rip = word(0x50);
    context.float[256..416].copy_from_slice(crate::raw::bytes((buffer + 0x60) as *const u8, 160));
    go_on(&context)
}

/// Leave every frame up to `frame`, telling each, and go on at `target` there.
pub fn unwind_to(mut at: Context, frame: Word, target: Word, record: *mut Record, value: Word) -> ! {
    let mut own = Record { code: UNWIND, flags: 0, next: 0, address: at.rip, count: 0, gap: 0, information: [0; 15] };
    let record = if record.is_null() { &raw mut own } else { record };
    // SAFETY: the program's record, or the one here.
    unsafe { (*record).flags |= UNWINDING | if frame == 0 { EXIT_UNWIND } else { 0 } };
    let stack = Stack::mine();
    while let Some(step) = walk(&mut at, &stack) {
        let last = step.frame == frame;
        // SAFETY: as above.
        crate::cxx::leave(at.general[RSP], unsafe { &*record });
        at.general[RAX] = value;
        if let Some(handler) = step.handler.filter(|h| h.kind & 2 != 0) {
            if last {
                // SAFETY: as above.
                unsafe { (*record).flags |= TARGET_UNWIND };
            }
            let mut here = at;
            let mut told = Dispatcher {
                pc: at.rip,
                base: step.base,
                function: step.function,
                frame: step.frame,
                target,
                context: &mut here,
                handler: step.base + Word::from(handler.at),
                data: step.base + handler.data as Word,
                history: 0,
                scope: 0,
                gap: 0,
            };
            // SAFETY: the image's table says that this is its handler.
            let tell: Asks = unsafe { core::mem::transmute(told.handler) };
            tell(record, step.frame, told.context, &mut told);
        }
        crate::cxx::left(step.frame);
        if last {
            // SAFETY: as above.
            let told = unsafe { *record };
            if told.code == LONG_JUMP {
                jump(at, told.information[0], value);
            }
            at.rip = if told.code == CONSOLIDATE && told.count != 0 {
                // SAFETY: C++'s own convention: the first argument is the
                // function that says where to go on.
                let next: extern "win64" fn(*mut Record) -> Word = unsafe { core::mem::transmute(told.information[0]) };
                // It runs a `catch` on this stack: from there the walk goes
                // on in the frame that has it.
                FAULTS.get().asked.push(Asked { thread: thread::id(), context: &raw const at });
                next(record)
            } else {
                target
            };
            go_on(&at);
        }
        at.set(&step.up);
    }
    if frame == 0 {
        go_on(&at);
    }
    println!("win: the program ended: it unwinds to a frame that is not there");
    crate::process::end(0xc000_0028)
}

/// Go on from a context: `RtlRestoreContext`, and an exception that is over.
pub fn go_on(context: *const Context) -> ! {
    #[repr(C, align(64))]
    struct Vectors([u8; 4096]);
    let mut vectors = Vectors([0; 4096]);
    // SAFETY: a context of the program or of this file. The upper halves of the
    // vector registers are in no context: they stay as they are.
    let state = unsafe {
        machine::keep(vectors.0.as_mut_ptr());
        vectors.0[..416].copy_from_slice(&(&raw const (*context).float).read()[..416]);
        vectors.0[512] |= 3;
        (*context).state()
    };
    let me = thread::id();
    FAULTS.get().asked.retain(|a| a.thread != me || a.context as Word >= state.rsp);
    // SAFETY: what the program is to go on with.
    unsafe { machine::go(&state, vectors.0.as_ptr()) }
}

pub extern "win64" fn restore(context: *const Context, _record: Word) {
    go_on(context)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Scope {
    begin: u32,
    end: u32,
    handler: u32,
    /// Where to go on; 0: the handler is what is always done (`__finally`).
    to: u32,
}

/// `__C_specific_handler`: `__try`, `__except` and `__finally`.
pub extern "win64" fn c_handler(record: *mut Record, frame: Word, context: *mut Context, told: *mut Dispatcher) -> i32 {
    // SAFETY: our own arguments (`dispatch`, `unwind_to`), and a table of the
    // image that is being asked.
    let (told, flags) = unsafe { (&mut *told, (*record).flags) };
    let scopes = told.data as *const u32;
    // SAFETY: as above.
    let count = unsafe { scopes.read() };
    // SAFETY: as above.
    let scope = |n: u32| unsafe { scopes.add(1).cast::<Scope>().add(n as usize).read_unaligned() };
    let pc = told.pc.wrapping_sub(told.base) as u32;
    let covers = |s: &Scope, pc: u32| (s.begin..s.end).contains(&pc);
    if flags & LEAVING == 0 {
        let pointers = Pointers { record, context };
        for s in (0..count).map(scope).filter(|s| covers(s, pc) && s.to != 0) {
            let answer = match s.handler {
                1 => 1,
                // SAFETY: the table's filter function.
                at => unsafe {
                    let filter: extern "win64" fn(*const Pointers, Word) -> i32 = core::mem::transmute(told.base + Word::from(at));
                    filter(&pointers, frame)
                },
            };
            if answer < 0 {
                return 0;
            }
            if answer > 0 {
                // SAFETY: as above.
                let (at, code) = unsafe { (*context, (*record).code) };
                unwind_to(at, frame, told.base + Word::from(s.to), record, Word::from(code));
            }
        }
        return 1;
    }
    let target = told.target.wrapping_sub(told.base) as u32;
    while told.scope < count {
        let s = scope(told.scope);
        told.scope += 1;
        if !covers(&s, pc) {
            continue;
        }
        if flags & TARGET_UNWIND != 0 && (covers(&s, target) || s.to == target) {
            break;
        }
        if s.to == 0 {
            // SAFETY: the table's function for the end of the block.
            let over: extern "win64" fn(u8, Word) = unsafe { core::mem::transmute(told.base + Word::from(s.handler)) };
            over(1, frame);
        }
    }
    1
}

/// `RtlLookupFunctionEntry(pc, base, history)`.
pub extern "win64" fn lookup(pc: Word, base: *mut Word, _history: Word) -> Word {
    let Some((at, image, table)) = load::image_at(pc) else { return 0 };
    if !base.is_null() {
        // SAFETY: the caller's.
        unsafe { base.write(at) };
    }
    table.and_then(|table| unwind::find(image, table, (pc - at) as u32)).map_or(0, |f| at + f.at as Word)
}

/// `RtlVirtualUnwind(kind, base, pc, function, context, data, frame, pointers)`.
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn virtual_unwind(
    kind: u32,
    base: Word,
    pc: Word,
    function: *const [u32; 3],
    context: *mut Context,
    data: *mut Word,
    frame: *mut Word,
    _pointers: Word,
) -> Word {
    let Some((at, image, _)) = load::image_at(pc).filter(|&(at, ..)| at == base) else { return 0 };
    // SAFETY: the caller's own, as Windows has them.
    unsafe {
        let [begin, end, info] = function.read_unaligned();
        let f = Function { begin, end, info, at: 0 };
        let mut registers = (*context).registers();
        registers.rip = pc;
        let Some(step) = unwind::step(image, at, f, &registers, &Stack::mine()) else { return 0 };
        (*context).set(&step.caller);
        frame.write(step.frame);
        match step.handler.filter(|h| u32::from(h.kind) & kind != 0) {
            Some(handler) => {
                data.write(base + handler.data as Word);
                base + Word::from(handler.at)
            }
            None => 0,
        }
    }
}

/// `GetThreadContext`: as much of it as is asked for.
pub extern "win64" fn get_context(thread: Word, to: *mut Context) -> u32 {
    let Some(id) = crate::kernel::thread_of(thread) else { return 0 };
    crate::io::answer(
        thread::registers(id, |state, vectors| {
            let mut told = crate::raw::get(to);
            let what = told.what;
            told.take(&Context::of(state, vectors), what);
            crate::raw::put(to, told);
            false
        })
        .then_some(())
        .ok_or(crate::files::error::INVALID_PARAMETER),
    )
}
/// `SetThreadContext`: the thread goes on there.
pub extern "win64" fn set_context(thread: Word, from: *const Context) -> u32 {
    let Some(id) = crate::kernel::thread_of(thread) else { return 0 };
    let from = crate::raw::get(from);
    crate::io::answer(
        thread::registers(id, |state, vectors| {
            let mut whole = Context::of(state, vectors);
            whole.take(&from, from.what);
            *state = whole.state();
            crate::raw::room(vectors, 416).copy_from_slice(&whole.float[..416]);
            // Bits that are none would be a fault; and in XSAVE's header, that
            // both are there.
            let control = vectors.wrapping_add(24).cast::<u32>();
            crate::raw::put(control, crate::raw::get(control) & 0xffff);
            let header = vectors.wrapping_add(512).cast::<u64>();
            crate::raw::put(header, crate::raw::get(header) | 3);
            true
        })
        .then_some(())
        .ok_or(crate::files::error::INVALID_PARAMETER),
    )
}

/// `RaiseFailFastException`: nobody is asked.
pub extern "win64" fn fail_fast(record: *const Record, _context: Word, _flags: u32) {
    let code = if record.is_null() { FAST_FAIL } else { crate::raw::get(record).code };
    println!("win: the program gave up: exception {code:#x}");
    crate::process::end(code)
}

pub extern "win64" fn add_vectored(first: u32, handler: Word) -> Word {
    let mut faults = FAULTS.get();
    let at = if first != 0 { 0 } else { faults.first.len() };
    faults.first.insert(at, handler);
    handler
}

pub extern "win64" fn remove_vectored(handler: Word) -> u32 {
    let mut faults = FAULTS.get();
    let at = faults.first.iter().position(|&h| h == handler);
    at.map(|at| faults.first.remove(at)).is_some().into()
}

/// `SetUnhandledExceptionFilter`.
pub extern "win64" fn set_last(handler: Word) -> Word {
    core::mem::replace(&mut FAULTS.get().last, handler)
}

/// `UnhandledExceptionFilter`: the program asks what we would do, which is to
/// end it, after its own filter.
pub extern "win64" fn unhandled(pointers: Word) -> i32 {
    let last = FAULTS.get().last;
    match last {
        0 => 1,
        // SAFETY: the program said that this is a function of this kind.
        last => unsafe {
            let filter: extern "win64" fn(Word) -> i32 = core::mem::transmute(last);
            filter(pointers)
        },
    }
}

// `RtlRaiseException`: the record's code, flags and words are what
// `RaiseException` takes.
core::arch::global_asm!(
    ".global win_raise_record",
    "win_raise_record:",
    "    mov rax, rcx",
    "    mov ecx, [rax]",
    "    mov edx, [rax + 4]",
    "    mov r8d, [rax + 24]",
    "    lea r9, [rax + 32]",
    "    jmp {raise}",
    raise = sym win_raise,
);
unsafe extern "C" {
    pub fn win_raise_record();
}
