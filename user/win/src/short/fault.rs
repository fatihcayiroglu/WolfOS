//! Exceptions as 32-bit Windows programs know them (ADR-0545). What `fault.rs`
//! finds in an image's tables they put on the stack themselves: a chain that
//! begins at FS:[0], each part with the function that is to be asked and
//! whatever its compiler keeps behind it. The kinds of that function which
//! compilers leave to the C library are here too.

use alloc::vec::Vec;
use core::arch::{global_asm, naked_asm};

use crate::Word;
use crate::global::Global;
use crate::machine::{self, FLAGS, State, Trap};
use crate::raw::{get, put};
use crate::{load, memory, thread};

pub const ACCESS_VIOLATION: u32 = 0xc000_0005;
const BREAKPOINT: u32 = 0x8000_0003;
const GUARD_PAGE: u32 = 0x8000_0001;
const STACK_OVERFLOW: u32 = 0xc000_00fd;
const FAST_FAIL: u32 = 0xc000_0409;
pub const UNWIND: u32 = 0xc000_0027;

const NONCONTINUABLE: u32 = 1;
const UNWINDING: u32 = 2;
const EXIT_UNWIND: u32 = 4;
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
    pub information: [Word; 15],
}
impl Record {
    pub const NONE: Self = Self { code: 0, flags: 0, next: 0, address: 0, count: 0, information: [0; 15] };
}

/// Windows' CONTEXT for x86.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Context {
    what: u32,
    debug: [u32; 6],
    /// As FNSAVE writes it, and one word more.
    old_float: [u32; 28],
    /// GS, FS, ES, DS.
    segments: [u32; 4],
    edi: u32,
    esi: u32,
    ebx: u32,
    edx: u32,
    ecx: u32,
    eax: u32,
    pub ebp: u32,
    pub eip: Word,
    cs: u32,
    flags: u32,
    pub esp: Word,
    ss: u32,
    /// As FXSAVE writes it.
    float: [u8; 512],
}
const CONTEXT_BYTES: usize = core::mem::size_of::<Context>();
const _: () = assert!(CONTEXT_BYTES == 716 && core::mem::size_of::<Record>() == 80);
const _: () = assert!(core::mem::offset_of!(Context, edi) == 0x9c && core::mem::offset_of!(Context, float) == 0xcc);

/// Everything is in it.
const ALL: u32 = 0x1_003f;
/// `old_float` of a processor whose x87 registers are empty.
const OLD_FLOAT: [u32; 28] = {
    let mut words = [0; 28];
    (words[0], words[1], words[2]) = (0xffff_027f, 0xffff_0000, 0xffff_ffff);
    words
};

impl Context {
    fn of(state: &State, vectors: *const u8) -> Self {
        let mut float = [0; 512];
        // SAFETY: XSAVE and FXSAVE both begin with these 512 bytes.
        unsafe { float.as_mut_ptr().copy_from_nonoverlapping(vectors, 512) };
        let [ebp, edi, esi, edx, ecx, ebx, eax] = [8, 9, 10, 11, 12, 13, 14].map(|n: usize| state.r[n] as u32);
        Self {
            what: ALL,
            debug: [0; 6],
            old_float: OLD_FLOAT,
            segments: [0, 0x3b, 0x23, 0x23],
            edi, esi, ebx, edx, ecx, eax, ebp,
            eip: state.rip as Word,
            cs: 0x1b,
            flags: state.flags as u32,
            esp: state.rsp as Word,
            ss: 0x23,
            float,
        }
    }

    fn state(&self) -> State {
        let mut state = State { r: [0; 15], rip: self.eip.into(), flags: FLAGS | u64::from(self.flags), rsp: self.esp.into() };
        for (n, value) in [(8, self.ebp), (9, self.edi), (10, self.esi), (11, self.edx), (12, self.ecx), (13, self.ebx), (14, self.eax)] {
            state.r[n] = value.into();
        }
        state
    }

    /// The parts `what` names, of another.
    fn take(&mut self, from: &Self, what: u32) {
        if what & 1 != 0 {
            (self.ebp, self.eip, self.flags, self.esp) = (from.ebp, from.eip, from.flags, from.esp);
            (self.cs, self.ss) = (from.cs, from.ss);
        }
        if what & 2 != 0 {
            (self.eax, self.ebx, self.ecx, self.edx) = (from.eax, from.ebx, from.ecx, from.edx);
            (self.esi, self.edi) = (from.esi, from.edi);
        }
        if what & 4 != 0 {
            self.segments = from.segments;
        }
        if what & 8 != 0 {
            self.old_float = from.old_float;
        }
        if what & 16 != 0 {
            self.debug = from.debug;
        }
        if what & 32 != 0 {
            self.float = from.float;
        }
    }

    /// `_CxxThrowException`'s two arguments, and who called it.
    pub fn thrown(&self) -> (Word, Word, Word) {
        (self.argument(0), self.argument(1), self.eip)
    }

    /// Argument `n` of the function whose caller's registers these are.
    pub fn argument(&self, n: Word) -> Word {
        get(self.esp.wrapping_add(4 * n) as *const Word)
    }
}

#[repr(C)]
struct Pointers {
    record: *mut Record,
    context: *mut Context,
}

/// One part of the chain. What is behind it is its function's own business.
#[repr(C)]
#[derive(Clone, Copy)]
struct Link {
    next: Word,
    handler: Word,
}
/// The chain is over.
const END: Word = Word::MAX;

struct Faults {
    /// `AddVectoredExceptionHandler`'s functions, in the order they are asked.
    first: Vec<Word>,
    last: Word,
}

static FAULTS: Global<Faults> = Global::new(Faults { first: Vec::new(), last: 0 });

global_asm!(
    // Every register of the caller of the function this is in, whose return
    // address is at ESP + `above`, into the CONTEXT at `to`. EAX is lost.
    ".macro KEEP_SHORT_CONTEXT to, above",
    "    mov [\\to + 0xb0], eax",
    "    pushfd",
    "    pop eax",
    "    mov [\\to + 0xc0], eax",
    "    mov [\\to + 0x9c], edi",
    "    mov [\\to + 0xa0], esi",
    "    mov [\\to + 0xa4], ebx",
    "    mov [\\to + 0xa8], edx",
    "    mov [\\to + 0xac], ecx",
    "    mov [\\to + 0xb4], ebp",
    "    lea eax, [esp + \\above + 4]",
    "    mov [\\to + 0xc4], eax",
    "    mov eax, [esp + \\above]",
    "    mov [\\to + 0xb8], eax",
    "    mov dword ptr [\\to + 0xbc], 0x1b",
    "    mov dword ptr [\\to + 0xc8], 0x23",
    "    mov dword ptr [\\to + 0x8c], 0",
    "    mov dword ptr [\\to + 0x90], 0x3b",
    "    mov dword ptr [\\to + 0x94], 0x23",
    "    mov dword ptr [\\to + 0x98], 0x23",
    ".endm",
    // `RtlCaptureContext(to)`
    ".global win_capture",
    "win_capture:",
    "    push ecx",
    "    mov ecx, [esp + 8]",
    "    KEEP_SHORT_CONTEXT ecx, 4",
    "    mov dword ptr [ecx], 0x10007",
    "    mov eax, [esp]",
    "    mov [ecx + 0xac], eax",
    "    pop ecx",
    "    ret 4",
    // The others get the caller's registers on the stack and never return.
    // FXSAVE wants a multiple of 16.
    ".macro WITH_SHORT_CONTEXT name, function",
    ".global \\name",
    "\\name:",
    "    sub esp, 1244",
    "    KEEP_SHORT_CONTEXT esp, 1244",
    "    mov dword ptr [esp], 0x1003f",
    "    lea edi, [esp + 731]",
    "    and edi, -16",
    "    fxsave [edi]",
    "    mov esi, edi",
    "    lea edi, [esp + 0xcc]",
    "    mov ecx, 128",
    "    cld",
    "    rep movsd",
    "    mov eax, esp",
    "    push eax",
    "    call \\function",
    "    ud2",
    ".endm",
    "    WITH_SHORT_CONTEXT win_raise, {raised}",
    "    WITH_SHORT_CONTEXT win_raise_record, {raised_record}",
    "    WITH_SHORT_CONTEXT win_throw, {thrown}",
    "    WITH_SHORT_CONTEXT win_unwind, {unwound}",
    "    WITH_SHORT_CONTEXT win_longjmp, {jumped}",
    // `_setjmp(buffer)` and `_setjmp3(buffer, count, ...)`: what a function
    // keeps for its caller, as _JUMP_BUFFER has it.
    ".global win_setjmp",
    "win_setjmp:",
    "    mov edx, [esp + 4]",
    "    push 0",
    "    jmp 2f",
    ".global win_setjmp3",
    "win_setjmp3:",
    "    mov edx, [esp + 4]",
    "    push dword ptr [esp + 8]",
    "2:  mov [edx], ebp",
    "    mov [edx + 4], ebx",
    "    mov [edx + 8], edi",
    "    mov [edx + 0xc], esi",
    "    lea eax, [esp + 8]",
    "    mov [edx + 0x10], eax",
    "    mov eax, [esp + 4]",
    "    mov [edx + 0x14], eax",
    "    lea eax, [esp + 16]",
    "    push eax",
    "    push [esp + 4]",
    "    push edx",
    "    call {kept}",
    "    add esp, 16",
    "    xor eax, eax",
    "    ret",
    // `__CxxFrameHandler`: EAX is where the function's tables are.
    ".global win_cxx_handler",
    "win_cxx_handler:",
    "    push eax",
    "    push [esp + 16]",
    "    push [esp + 16]",
    "    push [esp + 16]",
    "    call {cxx}",
    "    add esp, 16",
    "    ret",
    raised = sym raised,
    raised_record = sym raised_record,
    thrown = sym crate::cxx::throw,
    unwound = sym unwound,
    jumped = sym jumped,
    kept = sym kept,
    cxx = sym crate::catch::handler,
);

unsafe extern "C" {
    /// `RtlCaptureContext`, `RaiseException`, `RtlRaiseException` and
    /// `RtlUnwind`, as programs call them.
    pub fn win_capture();
    pub fn win_raise();
    pub fn win_raise_record();
    pub fn win_unwind();
    /// `_CxxThrowException`.
    pub fn win_throw();
    /// `_setjmp`, `_setjmp3` and `longjmp`.
    pub fn win_setjmp();
    pub fn win_setjmp3();
    pub fn win_longjmp();
    pub fn win_cxx_handler();
}

/// Call a piece of a function, which finds that one's variables by EBP and may
/// change every other register: what it leaves in EAX.
#[unsafe(naked)]
pub unsafe extern "C" fn piece(at: Word, ebp: Word) -> Word {
    naked_asm!(
        "push ebp", "push ebx", "push esi", "push edi",
        "mov eax, [esp + 20]",
        "mov ebp, [esp + 24]",
        "xor ebx, ebx", "xor ecx, ecx", "xor edx, edx", "xor esi, esi", "xor edi, edi",
        "call eax",
        "pop edi", "pop esi", "pop ebx", "pop ebp",
        "ret",
    )
}
/// Go on in a function: at `at`, with its EBP, and ESP where it had it.
#[unsafe(naked)]
pub unsafe extern "C" fn go_into(at: Word, ebp: Word, esp: Word) -> ! {
    naked_asm!("mov eax, [esp + 4]", "mov ebp, [esp + 8]", "mov ecx, [esp + 12]", "mov esp, ecx", "xor ebx, ebx", "jmp eax")
}

/// This thread's stack.
struct Stack(Word, Word);
impl Stack {
    fn mine() -> Self {
        let teb = thread::teb().cast::<Word>();
        // SAFETY: the TEB begins with the chain, and where the stack begins
        // and ends.
        unsafe { Self(teb.add(2).read(), teb.add(1).read()) }
    }
    fn holds(&self, at: Word, bytes: Word) -> bool {
        at >= self.0 && at.checked_add(bytes).is_some_and(|end| end <= self.1)
    }
}
/// The innermost part of this thread's chain.
fn chain() -> Word {
    get(thread::teb().cast::<Word>())
}
fn set_chain(to: Word) {
    put(thread::teb().cast::<Word>(), to);
}
/// A new thread's TEB: its chain is empty.
pub fn first_frame(teb: *mut u8) {
    put(teb.cast::<Word>(), END);
}
/// A part of the chain, if it is one: on the stack, and where an address can be.
fn link(at: Word, stack: &Stack) -> Option<Link> {
    (at % 4 == 0 && stack.holds(at, 8)).then(|| get(at as *const Link)).filter(|link| !stack.holds(link.handler, 1))
}

/// A fault of the program becomes an exception: the state in which it is asked
/// about, on the stack it has, below where it was.
pub fn raise(trap: &Trap, vectors: *const u8) -> State {
    let state = &trap.state;
    let address = state.rip as Word;
    let how = trap.error as u32;
    let mut is_full = false;
    if trap.vector == 14 {
        let to_run = trap.error & 16 != 0;
        if (to_run || trap.error & 2 != 0) && memory::turn(trap.address as Word, to_run) {
            return *state;
        }
        is_full = thread::stack_is_full(trap.address as Word);
        // Ours goes on, on what there is now; the program hears of it when it
        // comes there itself.
        if is_full && load::own_code(address) {
            return *state;
        }
    }
    let is_guard = trap.vector == 14 && !is_full && memory::is_guard(trap.address as Word);
    let (code, information): (u32, &[Word]) = match (trap.vector, trap.error) {
        (0, _) => (0xc000_0094, &[]),
        (1, _) => (0x8000_0004, &[]),
        // INT 3 and INT 0x29 are not this program's to call: the number is in
        // the error code.
        (3, _) | (13, 0x1a) => (BREAKPOINT, &[]),
        (4, _) => (0xc000_0095, &[]),
        (5, _) => (0xc000_008c, &[]),
        (13, 0x14a) => (FAST_FAIL, &[]),
        (6, _) => (0xc000_001d, &[]),
        (14, _) => (if is_full { STACK_OVERFLOW } else if is_guard { GUARD_PAGE } else { ACCESS_VIOLATION }, &[if how & 16 != 0 { 8 } else { how >> 1 & 1 }, trap.address as Word]),
        (16 | 19, _) => (float_error(trap.vector, vectors), &[]),
        (17, _) => (0x8000_0002, &[]),
        _ => (ACCESS_VIOLATION, &[0, Word::MAX]),
    };
    if load::own_code(address) || code == FAST_FAIL {
        // What the program gave a function of ours was not its memory, or it
        // found itself damaged. There is nobody to ask.
        println!("win: the program ended: error {code:#x} at {:#x}, address {:#x}", load::place(address), trap.address);
        wolfos::exit(code as i32);
    }
    let stack = Stack::mine();
    let room = (CONTEXT_BYTES + core::mem::size_of::<Record>()) as Word;
    let context = (state.rsp as Word).wrapping_sub(room) & !15;
    if !stack.holds(context.wrapping_sub(0x4000), 0x4000 + room) {
        println!("win: the program ended: its stack is full, at {:#x}", load::place(address));
        wolfos::exit(STACK_OVERFLOW as i32);
    }
    let record = context + CONTEXT_BYTES as Word;
    let mut told = Record { code, flags: 0, next: 0, address, count: information.len() as u32, information: [0; 15] };
    told.information[..information.len()].copy_from_slice(information);
    // Free room on the thread's stack, as was just checked; below it the
    // arguments of `dispatch`, and where it would return to.
    put(context as *mut Context, Context::of(state, vectors));
    put(record as *mut Record, told);
    put((context - 12) as *mut [Word; 3], [0, context, record]);
    machine::fresh(dispatch as *const () as Word, context - 12)
}

fn float_error(vector: u64, vectors: *const u8) -> u32 {
    // The area begins as FXSAVE writes it.
    let (status, mxcsr) = (u32::from(get(vectors.wrapping_add(2).cast::<u16>())), get(vectors.wrapping_add(24).cast::<u32>()));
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

/// `RaiseException(code, flags, count, arguments)`. Who goes on after it goes
/// on behind it, its arguments gone.
extern "C" fn raised(context: *mut Context) -> ! {
    // SAFETY: on this stack, written by `win_raise`.
    let context = unsafe { &mut *context };
    let [code, flags, count, arguments] = [0, 1, 2, 3].map(|n| context.argument(n));
    let count = if arguments == 0 { 0 } else { count.min(15) };
    let mut record = Record { code, flags: flags & NONCONTINUABLE, next: 0, address: context.eip, count, information: [0; 15] };
    for (n, word) in record.information.iter_mut().enumerate().take(count as usize) {
        *word = get((arguments as *const Word).wrapping_add(n));
    }
    context.esp += 16;
    dispatch(context, &mut record)
}
/// `RtlRaiseException(record)`
extern "C" fn raised_record(context: *mut Context) -> ! {
    // SAFETY: as above.
    let context = unsafe { &mut *context };
    let record = context.argument(0) as *mut Record;
    context.esp += 4;
    dispatch(context, record)
}

/// What a part's function is asked, and told when it is left: 0 go on where
/// the exception was, 1 ask the next.
type Asks = extern "C" fn(*mut Record, Word, *mut Context, *mut Word) -> i32;

/// Ask everyone the program has for this, from the innermost out.
pub extern "C" fn dispatch(context: *mut Context, record: *mut Record) -> ! {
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
    let mut at = chain();
    while let Some(here) = link(at, &stack) {
        // SAFETY: the chain says that this is its function.
        let ask: Asks = unsafe { core::mem::transmute(here.handler) };
        let mut told = 0;
        if ask(record, at, context, &mut told) == 0 && get(record).flags & NONCONTINUABLE == 0 {
            go_on(context);
        }
        at = here.next;
    }
    let last = FAULTS.get().last;
    // SAFETY: the program said that this is a function of this kind.
    let answer = (last != 0).then(|| unsafe { core::mem::transmute::<Word, extern "win64" fn(*const Pointers) -> i32>(last) }(&pointers));
    if answer == Some(-1) {
        go_on(context);
    }
    let record = get(record);
    if answer != Some(1) {
        println!("win: the program ended: exception {:#x} at {:#x}", record.code, load::place(record.address));
        if let Some(name) = crate::cxx::name(&record) {
            println!("win: nobody caught a {name}");
        }
        if record.code == ACCESS_VIOLATION {
            let how = match record.information[0] { 0 => "read", 1 => "written", _ => "run" };
            println!("win: {:#x} can not be {how}", record.information[1]);
            let top = get(context).esp;
            if record.information[0] == 8 && stack.holds(top, 4) {
                println!("win: it was called before {:#x}", load::place(get(top as *const Word)));
            }
        }
    }
    crate::process::end(record.code)
}

/// `RtlUnwind(frame, target, record, value)`: it returns, whatever the target,
/// to who called it, with the value.
extern "C" fn unwound(context: *mut Context) -> ! {
    // SAFETY: on this stack, written by `win_unwind`.
    let context = unsafe { &mut *context };
    let [frame, _, record, value] = [0, 1, 2, 3].map(|n| context.argument(n));
    leave(frame, record as *mut Record, context);
    (context.eax, context.esp) = (value, context.esp + 16);
    go_on(context)
}

/// Leave every part of the chain before `frame`, or all with 0, telling each.
pub fn leave(frame: Word, record: *mut Record, context: *mut Context) {
    let mut own = Record { code: UNWIND, address: get(context).eip, ..Record::NONE };
    let record = if record.is_null() { &raw mut own } else { record };
    // SAFETY: the program's record, or the one here.
    unsafe { (*record).flags |= UNWINDING | if frame == 0 { EXIT_UNWIND } else { 0 } };
    let stack = Stack::mine();
    loop {
        let at = chain();
        if at == frame {
            crate::cxx::leave(at, &get(record));
            return;
        }
        let Some(here) = link(at, &stack) else { break };
        crate::cxx::leave(at + 1, &get(record));
        // SAFETY: as in `dispatch`.
        let tell: Asks = unsafe { core::mem::transmute(here.handler) };
        let mut told = 0;
        tell(record, at, context, &mut told);
        crate::cxx::left(at);
        set_chain(here.next);
    }
    if frame != 0 {
        println!("win: the program ended: it unwinds to a frame that is not there");
        crate::process::end(0xc000_0028)
    }
}

/// `_setjmp3`'s rest: who has to be told if the function is left by `longjmp`.
/// More words say how; without any it is one of `scoped`'s.
extern "C" fn kept(buffer: *mut Word, count: Word, more: *const Word) {
    let chain = chain();
    let mut level = if chain == END { END } else { get((chain + 12) as *const Word) };
    let mut over = 0;
    if count > 0 {
        over = get(more);
        if count > 1 {
            level = get(more.wrapping_add(1));
        }
        for n in 2..count.min(8) as usize {
            put(buffer.wrapping_add(8 + n), get(more.wrapping_add(n)));
        }
    }
    for (n, value) in [(6, chain), (7, level), (8, NEW), (9, over)] {
        put(buffer.wrapping_add(n), value);
    }
}
/// "VC20": the buffer has the word that says whom to call.
const NEW: Word = 0x5643_3230;

/// `longjmp(buffer, value)`
extern "C" fn jumped(context: *mut Context) -> ! {
    // SAFETY: on this stack, written by `win_longjmp`.
    let context = unsafe { &mut *context };
    let (buffer, value) = (context.argument(0) as *const Word, context.argument(1));
    let word = |n: usize| get(buffer.wrapping_add(n));
    let to = word(6);
    if to != chain() {
        leave(if to == END { 0 } else { to }, core::ptr::null_mut(), context);
    }
    if to != END {
        match word(9) {
            0 => scopes_left(to, word(7), Scopes::Old),
            over => {
                // SAFETY: the compiler's own function for this, which takes the
                // buffer.
                let tell = unsafe { core::mem::transmute::<Word, extern "win64" fn(*const Word)>(over) };
                tell(buffer);
            }
        }
    }
    set_chain(to);
    (context.ebp, context.ebx, context.edi, context.esi) = (word(0), word(1), word(2), word(3));
    (context.esp, context.eip, context.eax) = (word(4), word(5), value.max(1));
    go_on(context)
}

/// Go on from a context: `NtContinue`, and an exception that is over.
pub fn go_on(context: *const Context) -> ! {
    #[repr(C, align(64))]
    struct Vectors([u8; 4096]);
    let mut vectors = Vectors([0; 4096]);
    let context = get(context);
    // SAFETY: a context of the program or of this file. The upper halves of the
    // vector registers are in no context: they stay as they are.
    unsafe {
        machine::keep(vectors.0.as_mut_ptr());
        if context.what & 0x20 != 0 {
            vectors.0[..288].copy_from_slice(&context.float[..288]);
            vectors.0[512] |= 3;
        }
        machine::go(&context.state(), vectors.0.as_ptr())
    }
}

// `__try`, `__except` and `__finally`, whose compiler keeps behind a part of the
// chain where its table is and which row of it the function is in.

/// The two kinds of table.
#[derive(Clone, Copy)]
enum Scopes {
    /// `_except_handler3`'s.
    Old,
    /// `_except_handler4`'s: its address is hidden, there is a head, and the
    /// rows end with another number.
    New(Word),
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Scope {
    outer: Word,
    /// 0: the function is what is always done.
    filter: Word,
    handler: Word,
}
/// How far behind the chain's part the function's EBP is.
const FRAME: Word = 16;

impl Scopes {
    fn none(self) -> Word {
        if matches!(self, Self::Old) { Word::MAX } else { Word::MAX - 1 }
    }
    fn row(self, at: Word, n: Word) -> Scope {
        let table = get((at + 8) as *const Word);
        let rows = match self {
            Self::Old => table,
            Self::New(hidden) => (table ^ hidden) + 16,
        };
        get((rows as *const Scope).wrapping_add(n as usize))
    }
}
fn level(at: Word) -> *mut Word {
    (at + 12) as *mut Word
}
/// Leave the rows down to `until`, doing what is always done.
fn scopes_left(at: Word, until: Word, kind: Scopes) {
    loop {
        let n = get(level(at));
        if n == kind.none() || n == until {
            return;
        }
        let row = kind.row(at, n);
        put(level(at), row.outer);
        if row.filter == 0 {
            // SAFETY: the table's function, which is a piece of the one whose
            // frame this is.
            unsafe { piece(row.handler, at + FRAME) };
        }
    }
}
fn scoped(record: *mut Record, at: Word, context: *mut Context, kind: Scopes) -> i32 {
    if get(record).flags & LEAVING != 0 {
        scopes_left(at, kind.none(), kind);
        return 1;
    }
    let pointers = Pointers { record, context };
    // Where the filter looks for them: `GetExceptionInformation`.
    put((at - 4) as *mut Word, &raw const pointers as Word);
    let mut n = get(level(at));
    while n != kind.none() {
        let row = kind.row(at, n);
        // SAFETY: as above.
        let answer = if row.filter == 0 { 0 } else { unsafe { piece(row.filter, at + FRAME) as i32 } };
        if answer < 0 {
            return 0;
        }
        if answer > 0 {
            leave(at, record, context);
            scopes_left(at, n, kind);
            put(level(at), row.outer);
            // The piece takes ESP from the function's frame itself.
            // SAFETY: as above.
            unsafe { go_into(row.handler, at + FRAME, get((at - 8) as *const Word)) }
        }
        n = row.outer;
    }
    1
}
pub extern "C" fn handler3(record: *mut Record, at: Word, context: *mut Context, _told: Word) -> i32 {
    scoped(record, at, context, Scopes::Old)
}
/// `_except_handler4_common(cookie, check, record, frame, context, told)`
pub extern "C" fn handler4(cookie: *const Word, _check: Word, record: *mut Record, at: Word, context: *mut Context, _told: Word) -> i32 {
    scoped(record, at, context, Scopes::New(get(cookie)))
}
/// `_local_unwind2(frame, level)`
pub extern "C" fn local_unwind2(at: Word, until: Word) {
    scopes_left(at, until, Scopes::Old);
}
/// `_local_unwind4(cookie, frame, level)`
pub extern "C" fn local_unwind4(cookie: *const Word, at: Word, until: Word) {
    scopes_left(at, until, Scopes::New(get(cookie)));
}
/// `_global_unwind2(frame)`
pub extern "C" fn global_unwind2(at: Word) {
    let mut context = Context::of(&machine::fresh(global_unwind2 as *const () as Word, 0), [0u8; 512].as_ptr());
    leave(at, core::ptr::null_mut(), &mut context);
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
