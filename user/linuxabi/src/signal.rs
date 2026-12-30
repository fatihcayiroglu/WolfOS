//! Signals: what each does, and what a handler finds on its stack.

use alloc::vec::Vec;

pub const HUP: u32 = 1;
pub const INT: u32 = 2;
pub const ILL: u32 = 4;
pub const TRAP: u32 = 5;
pub const ABRT: u32 = 6;
pub const BUS: u32 = 7;
pub const FPE: u32 = 8;
pub const KILL: u32 = 9;
pub const SEGV: u32 = 11;
pub const PIPE: u32 = 13;
pub const ALRM: u32 = 14;
pub const CHLD: u32 = 17;
pub const CONT: u32 = 18;
pub const STOP: u32 = 19;
pub const WINCH: u32 = 28;
pub const COUNT: u32 = 64;

/// A set of them, as Linux has it: signal 1 is bit 0.
pub const fn bit(signal: u32) -> u64 {
    1 << (signal - 1)
}
/// What nobody can block, ignore or handle.
pub const FIRM: u64 = bit(KILL) | bit(STOP);

/// `struct sigaction` of the kernel's.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Action {
    /// 0 what is usual, 1 nothing, or a function.
    pub handler: u64,
    pub flags: u64,
    pub restorer: u64,
    pub mask: u64,
}

pub mod flag {
    /// Nobody asks how children ended.
    pub const NOCLDWAIT: u64 = 2;
    pub const SIGINFO: u64 = 4;
    pub const RESTORER: u64 = 0x0400_0000;
    pub const ONSTACK: u64 = 0x0800_0000;
    pub const RESTART: u64 = 0x1000_0000;
    pub const NODEFER: u64 = 0x4000_0000;
    pub const RESETHAND: u64 = 0x8000_0000;
}

/// Whether a signal nobody handles does nothing.
pub const fn harmless(signal: u32) -> bool {
    // CHLD, URG, WINCH, and CONT for one that is not stopped.
    matches!(signal, CHLD | CONT | 23 | 28)
}

/// What a shell says of a program that a signal ended.
pub const fn text(signal: u32) -> &'static str {
    match signal {
        ILL => "Illegal instruction",
        TRAP => "Trace/breakpoint trap",
        ABRT => "Aborted",
        BUS => "Bus error",
        FPE => "Floating point exception",
        KILL => "Killed",
        SEGV => "Segmentation fault",
        PIPE => "Broken pipe",
        ALRM => "Alarm clock",
        15 => "Terminated",
        _ => "Ended by a signal",
    }
}

/// The registers of a program: R15 to R8, RBP, RDI, RSI, RDX, RCX, RBX, RAX,
/// as WolfOS keeps them (ADR-0514).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct State {
    pub r: [u64; 15],
    pub rip: u64,
    pub flags: u64,
    pub rsp: u64,
}
impl State {
    /// Whether WolfOS lets a program go on with it: in its own half.
    pub fn is_fit(&self) -> bool {
        const END: u64 = 0x8000_0000_0000;
        (0x1_0000..END).contains(&self.rip) && self.rsp < END
    }
}
pub const RAX: usize = 14;
pub const RBX: usize = 13;
pub const RCX: usize = 12;
pub const RDX: usize = 11;
pub const RSI: usize = 10;
pub const RDI: usize = 9;
pub const RBP: usize = 8;
pub const R8: usize = 7;
pub const R9: usize = 6;
pub const R10: usize = 5;
pub const R11: usize = 4;

/// The order `struct sigcontext` has them in.
const ORDER: [usize; 15] = [R8, R9, R10, R11, 3, 2, 1, 0, RDI, RSI, RBP, RBX, RDX, RAX, RCX];

/// Why there is a signal.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Why {
    pub signal: u32,
    /// `si_code`: 0 a program sent it, -6 a thread did, above 0 a fault.
    pub code: i32,
    /// The address of a fault, or who sent it (process and person).
    pub value: u64,
    /// The processor's own numbers of a fault, for `struct sigcontext`.
    pub vector: u64,
    pub error: u64,
}

/// The stack signals are handled on, if the program made one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Stack {
    pub at: u64,
    pub size: u64,
}
impl Stack {
    pub fn holds(self, sp: u64) -> bool {
        self.size != 0 && sp > self.at && sp - self.at <= self.size
    }
}

const CONTEXT: usize = 40;
const MASK: usize = CONTEXT + 256;
const INFO: usize = MASK + 8;
const FRAME: usize = 8 + INFO + 128;

/// What a handler is started with: the registers, and the bytes from their
/// stack pointer up to the vector registers', which are at the second address.
pub fn frame(state: &State, why: &Why, action: &Action, mask: u64, stack: Stack, vectors: usize) -> (State, Vec<u8>, u64) {
    let own = action.flags & flag::ONSTACK != 0 && stack.size != 0 && !stack.holds(state.rsp);
    // The 128 bytes below the stack pointer are the running function's.
    let top = if own { stack.at + stack.size } else { state.rsp.wrapping_sub(128) };
    let above = top.wrapping_sub(vectors as u64) & !63;
    // As after a call.
    let sp = (above.wrapping_sub(FRAME as u64) & !15).wrapping_sub(8);
    let mut out = alloc::vec![0; (above.wrapping_sub(sp)) as usize];
    let mut put = |at: usize, value: u64| out[at..at + 8].copy_from_slice(&value.to_le_bytes());
    put(0, action.restorer);
    let context = 8;
    put(context + 16, stack.at);
    // SS_ONSTACK, SS_DISABLE
    put(context + 24, if stack.size == 0 { 2 } else { u64::from(stack.holds(state.rsp)) });
    put(context + 32, stack.size);
    let registers = context + CONTEXT;
    for (n, which) in ORDER.into_iter().enumerate() {
        put(registers + n * 8, state.r[which]);
    }
    put(registers + 120, state.rsp);
    put(registers + 128, state.rip);
    put(registers + 136, state.flags);
    // The segments of a 64-bit program under Linux
    put(registers + 144, 0x33 | 0x2b << 48);
    put(registers + 152, why.error);
    put(registers + 160, why.vector);
    put(registers + 168, mask);
    put(registers + 176, if why.code > 0 { why.value } else { 0 });
    put(registers + 184, above);
    put(context + MASK, mask);
    let info = context + INFO;
    put(info, u64::from(why.signal));
    put(info + 8, u64::from(why.code as u32));
    put(info + 16, why.value);
    let mut to = State { rip: action.handler, rsp: sp, flags: state.flags & !0x500, ..*state };
    to.r[RDI] = why.signal.into();
    to.r[RSI] = sp + info as u64;
    to.r[RDX] = sp + context as u64;
    to.r[RAX] = 0;
    (to, out, above)
}

/// How much of the stack `back` needs, from where the handler's `ret` left it.
pub const BACK: usize = MASK + 8;

/// What the program goes on with after a handler: its registers, the signals
/// it blocks, and where its vector registers are, or 0.
pub fn back(bytes: &[u8; BACK]) -> (State, u64, u64) {
    let get = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]));
    let mut state = State { rsp: get(CONTEXT + 120), rip: get(CONTEXT + 128), flags: get(CONTEXT + 136), ..State::default() };
    for (n, which) in ORDER.into_iter().enumerate() {
        state.r[which] = get(CONTEXT + n * 8);
    }
    (state, get(MASK) & !FIRM, get(CONTEXT + 184))
}

/// The bytes XSAVE wrote, back from the program: what XRSTOR would refuse is
/// put right. `has` are the parts this processor's XSAVE knows, 0 without it.
pub fn vectors(bytes: &mut [u8], has: u64) {
    // MXCSR: bits no processor has
    let control = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) & 0xffff;
    bytes[24..28].copy_from_slice(&control.to_le_bytes());
    if has != 0 && bytes.len() >= 576 {
        let parts = u64::from_le_bytes(bytes[512..520].try_into().unwrap_or([0; 8])) & has;
        bytes[512..520].copy_from_slice(&parts.to_le_bytes());
        bytes[520..576].fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State { r: core::array::from_fn(|n| 100 + n as u64), rip: 0x5000, flags: 0x246, rsp: 0x8_0008 }
    }

    #[test]
    fn a_handler_finds_everything_and_goes_back() {
        let action = Action { handler: 0x7000, flags: flag::SIGINFO | flag::RESTORER, restorer: 0x7100, mask: 0 };
        let why = Why { signal: SEGV, code: 1, value: 0xdead, vector: 14, error: 6 };
        let (to, bytes, above) = frame(&state(), &why, &action, bit(HUP), Stack::default(), 832);
        assert_eq!((to.rip, to.rsp % 16, above % 64), (0x7000, 8, 0));
        assert!(to.rsp + bytes.len() as u64 == above && above + 832 <= 0x8_0008 - 128);
        assert_eq!((to.r[RDI], to.r[RBX]), (11, 113));
        let word = |at: u64| u64::from_le_bytes(bytes[(at - to.rsp) as usize..][..8].try_into().unwrap());
        assert_eq!((word(to.rsp), word(to.r[RSI]), word(to.r[RSI] + 16)), (0x7100, 11, 0xdead));
        // uc_mcontext.gregs[REG_RIP], [REG_CR2], [REG_RAX]
        let gregs = to.r[RDX] + 40;
        assert_eq!((word(gregs + 16 * 8), word(gregs + 22 * 8), word(gregs + 13 * 8)), (0x5000, 0xdead, 114));
        let (again, mask, vectors) = back(bytes[8..8 + BACK].try_into().unwrap());
        assert_eq!((again, mask, vectors), (state(), bit(HUP), above));
    }

    #[test]
    fn a_stack_of_its_own_is_used_once() {
        let action = Action { handler: 1, flags: flag::ONSTACK, ..Action::default() };
        let stack = Stack { at: 0x1000, size: 0x4000 };
        let (to, _, _) = frame(&state(), &Why::default(), &action, 0, stack, 512);
        assert!(stack.holds(to.rsp));
        // Another one while it is handled goes below.
        let (nested, _, _) = frame(&to, &Why::default(), &action, 0, stack, 512);
        assert!(stack.holds(nested.rsp) && nested.rsp < to.rsp);
    }

    #[test]
    fn what_comes_back_can_be_loaded() {
        let mut bytes = [0xff; 832];
        vectors(&mut bytes, 7);
        assert_eq!((bytes[24..28].to_vec(), bytes[512], bytes[519], bytes[520], bytes[575], bytes[576]), (vec![0xff, 0xff, 0, 0], 7, 0, 0, 0, 0xff));
        let mut old = [0xff; 512];
        vectors(&mut old, 0);
        assert_eq!(old[26], 0);
    }
}
