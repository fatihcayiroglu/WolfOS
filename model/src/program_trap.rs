//! A program that handles its own faults and shares its time out itself
//! (ADR-0514): what the kernel keeps for it, the record it is handed, and
//! what it may ask to go on with.
//!
//! The program names a place in its own memory. When it faults, or, if it
//! wants that too, when the clock ends its turn, its registers are written
//! there and it goes on at an address it chose, on the stack below the
//! record. It goes on from any record by `TRAP_RETURN`. Nothing in here can
//! give it more than Ring 3 has: segments are the kernel's to say, and of
//! the flags only those any program can change are taken.

pub const SYS_TRAPS: u64 = 38;
pub const SYS_TRAP_RETURN: u64 = 39;
/// `FS_BASE(address)`: where the running code's FS begins (ADR-0541).
pub const SYS_FS_BASE: u64 = 97;

/// `TRAPS(entry, record, gs)`: bit 0 of the entry asks for the clock too.
pub const CLOCK: u64 = 1;
/// The record's vector for the clock's turn: no exception has it.
pub const VECTOR_CLOCK: u64 = 0x100;

/// Fifteen registers as the trap entry pushes them (R15 first, RAX last).
pub const REGISTERS: usize = 15;
/// Registers, RIP, RFLAGS and RSP: what a program goes on with.
pub const STATE: usize = REGISTERS + 3;
/// The state, then the vector, the error code and the address of a page fault.
pub const RECORD: usize = STATE + 3;
pub const RECORD_BYTES: usize = RECORD * 8;
/// The least there has to be below the record: where the kernel puts nothing.
pub const ALIGN: u64 = 16;

const USER_MIN: u64 = 0x1_0000;
const USER_END: u64 = 0x0000_8000_0000_0000;

/// The carry, parity, adjust, zero, sign, direction and overflow flags.
const STATUS_FLAGS: u64 = 0xcd5;
/// With a state's flags: its code is 32-bit code (ADR-0545). No processor has a
/// flag there.
const SHORT: u64 = 1 << 32;
/// The bit that is always set, and interrupts: a program can't be without.
const FIXED_FLAGS: u64 = 0x202;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct State {
    pub registers: [u64; REGISTERS],
    pub rip: u64,
    pub rflags: u64,
    pub rsp: u64,
    /// Whether it is 32-bit code, for programs that may have any.
    pub short: bool,
}

/// What a program asked for.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Traps {
    entry: u64,
    record: u64,
    clock: bool,
    /// The record is in use: until the program goes on from one, a fault ends
    /// it, and the clock leaves it alone.
    busy: bool,
}

fn user(address: u64) -> bool {
    (USER_MIN..USER_END).contains(&address)
}

impl Traps {
    pub const NONE: Self = Self { entry: 0, record: 0, clock: false, busy: false };

    /// None: not something to agree to. Entry 0 ends the arrangement.
    pub fn ask(entry: u64, record: u64) -> Option<Self> {
        if entry == 0 {
            return (record == 0).then_some(Self::NONE);
        }
        let (entry, clock) = (entry & !CLOCK, entry & CLOCK != 0);
        let fits = user(entry) && user(record) && user(record + RECORD_BYTES as u64) && record.is_multiple_of(ALIGN);
        fits.then_some(Self { entry, record, clock, busy: false })
    }

    /// The arrangement changes while the program handles a trap: it still does.
    pub fn replace(&mut self, new: Self) {
        *self = Self { busy: self.busy && new.entry != 0, ..new };
    }

    /// Where the record of a trap with `vector` goes, if it is handled.
    pub fn takes(&self, vector: u64) -> Option<u64> {
        (self.entry != 0 && !self.busy && (vector != VECTOR_CLOCK || self.clock)).then_some(self.record)
    }

    /// The record is written: what the program goes on with. RDI is the
    /// record, and the stack is as after a call.
    pub fn enter(&mut self) -> State {
        self.busy = true;
        let mut registers = [0; REGISTERS];
        registers[RDI] = self.record;
        State { registers, rip: self.entry, rflags: FIXED_FLAGS, rsp: self.record - 8, short: false }
    }

    pub fn done(&mut self) {
        self.busy = false;
    }
}

/// RDI's place among the registers.
const RDI: usize = 9;

/// The record of a trap.
pub fn record(state: &State, vector: u64, error: u64, address: u64) -> [u8; RECORD_BYTES] {
    let mut bytes = [0; RECORD_BYTES];
    let tail = [state.rip, state.rflags | if state.short { SHORT } else { 0 }, state.rsp, vector, error, address];
    for (word, value) in bytes.chunks_exact_mut(8).zip(state.registers.iter().chain(&tail)) {
        word.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// What a program goes on with, if a program may: an address outside its half
/// is refused, and flags it can't change are not its to say. `may` it have
/// 32-bit code, that is below 4 GiB.
pub fn resumed(bytes: &[u8; STATE * 8], may: bool) -> Option<State> {
    let mut words = bytes.chunks_exact(8).map(|word| u64::from_le_bytes(word.try_into().unwrap_or([0; 8])));
    let mut next = || words.next().unwrap_or(0);
    let registers = core::array::from_fn(|_| next());
    let (rip, rflags, rsp) = (next(), next(), next());
    let short = may && rflags & SHORT != 0;
    let fits = !short || (rip | rsp) >> 32 == 0;
    (user(rip) && rsp < USER_END && fits).then_some(State { registers, rip, rflags: rflags & STATUS_FLAGS | FIXED_FLAGS, rsp, short })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: u64 = 0x80_0040_1000;
    const RECORD_AT: u64 = 0x80_0100_0f00;

    fn state() -> State {
        State { registers: core::array::from_fn(|n| n as u64 + 1), rip: ENTRY + 4, rflags: 0x246, rsp: RECORD_AT - 0x500, short: false }
    }

    #[test]
    fn a_record_is_what_the_program_goes_on_with() {
        let bytes = record(&state(), 14, 6, 0x1234);
        assert_eq!(resumed(bytes[..STATE * 8].try_into().unwrap(), false), Some(state()));
        let word = |n: usize| u64::from_le_bytes(bytes[n * 8..n * 8 + 8].try_into().unwrap());
        assert_eq!([word(STATE), word(STATE + 1), word(STATE + 2)], [14, 6, 0x1234]);
    }

    #[test]
    fn a_program_goes_on_only_as_a_program() {
        let with = |change: fn(&mut State)| {
            let mut state = state();
            change(&mut state);
            resumed(record(&state, 0, 0, 0)[..STATE * 8].try_into().unwrap(), false)
        };
        let refused: [fn(&mut State); 5] = [|s| s.rip = 0xffff_8000_0000_0000, |s| s.rip = USER_END, |s| s.rip = 0, |s| s.rsp = USER_END, |s| s.rsp = u64::MAX];
        for refused in refused {
            assert_eq!(with(refused), None);
        }
        // Not without interrupts, not with the I/O level, the trap, nested,
        // resume or alignment flags.
        assert_eq!(with(|s| s.rflags = 0).unwrap().rflags, 0x202);
        assert_eq!(with(|s| s.rflags = u64::MAX).unwrap().rflags, 0xcd5 | 0x202);
    }

    #[test]
    fn only_some_programs_have_32_bit_code() {
        let low = State { rip: 0x40_1000, rsp: 0x50_0000, short: true, ..state() };
        let again = |state: &State, may| resumed(record(state, 0, 0, 0)[..STATE * 8].try_into().unwrap(), may);
        assert_eq!((again(&low, true), again(&low, false)), (Some(low), Some(State { short: false, ..low })));
        assert_eq!(again(&State { rip: ENTRY, ..low }, true), None);
        assert_eq!(again(&State { rsp: RECORD_AT, ..low }, true), None);
        assert_eq!(again(&state(), true), Some(state()));
        assert!(!Traps::ask(ENTRY, RECORD_AT).unwrap().enter().short);
    }

    #[test]
    fn a_trap_in_a_trap_is_not_handled() {
        let mut traps = Traps::ask(ENTRY | CLOCK, RECORD_AT).unwrap();
        assert_eq!((traps.takes(14), traps.takes(VECTOR_CLOCK)), (Some(RECORD_AT), Some(RECORD_AT)));
        let state = traps.enter();
        assert_eq!((state.rip, state.rsp, state.registers[RDI], state.rflags), (ENTRY, RECORD_AT - 8, RECORD_AT, 0x202));
        assert_eq!((traps.takes(14), traps.takes(VECTOR_CLOCK)), (None, None));
        traps.replace(Traps::ask(ENTRY, RECORD_AT).unwrap());
        assert_eq!(traps.takes(14), None);
        traps.done();
        assert_eq!((traps.takes(14), traps.takes(VECTOR_CLOCK)), (Some(RECORD_AT), None));
        traps.replace(Traps::NONE);
        assert_eq!(traps.takes(14), None);
    }

    #[test]
    fn what_may_be_asked_for() {
        assert_eq!(Traps::ask(0, 0), Some(Traps::NONE));
        for (entry, at) in [(0, RECORD_AT), (ENTRY, 0), (ENTRY, RECORD_AT + 8), (ENTRY, USER_END - 16), (u64::MAX, RECORD_AT), (USER_END, RECORD_AT), (1, RECORD_AT)] {
            assert_eq!(Traps::ask(entry, at), None, "{entry:#x} {at:#x}");
        }
        assert_eq!(Traps::NONE.takes(14), None);
    }
}
