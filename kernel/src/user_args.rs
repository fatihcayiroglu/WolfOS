//! A desktop program's arguments on its first stack page (ADR-0344).
//!
//! `run NAME ARG...` hands the program its name and arguments the way a
//! C `main` expects them: RDI = argc, RSI = argv, an array of argc
//! pointers to NUL-terminated strings followed by a null pointer. The
//! strings sit at the top of the program's stack page, the array below
//! them, and RSP starts 16-byte aligned at the array. The kernel writes
//! them into the stack frame it owns before the address space is
//! published; nothing else is placed there. A program's first act is to go
//! to a larger stack (ADR-0438), so at most half of the page is theirs.

/// Most argument bytes, each argument's NUL included.
pub const ARG_BYTES: usize = 1024;
/// Most arguments after the name.
pub const MAX_ARGS: usize = 63;

/// Where a program starts: its stack pointer, argc and argv.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Start {
    pub rsp: u64,
    pub argc: u64,
    pub argv: u64,
}

/// Lay out `name` and `args` (each argument NUL-terminated, one after
/// another) at the top of `stack`, the page mapped at `stack_va`. None if
/// they are too many or too long, or a name holds a NUL.
pub fn place(stack: &mut [u8; 4096], stack_va: u64, name: &[u8], args: &[u8]) -> Option<Start> {
    if name.is_empty() || name.contains(&0) || args.len() > ARG_BYTES || args.last().is_some_and(|b| *b != 0) {
        return None;
    }
    let count = args.iter().filter(|b| **b == 0).count();
    if count > MAX_ARGS || args.windows(2).any(|w| w == [0, 0]) || args.first() == Some(&0) {
        return None;
    }
    let argc = 1 + count;
    let strings = name.len() + 1 + args.len();
    let top = stack_va.checked_add(4096)?;
    let strings_at = (top - strings as u64) & !7;
    let argv = (strings_at - 8 * (argc as u64 + 1)) & !15;
    // The strings: the name, then each argument, as given.
    let at = (strings_at - stack_va) as usize;
    stack[at..at + name.len()].copy_from_slice(name);
    stack[at + name.len()] = 0;
    stack[at + name.len() + 1..at + strings].copy_from_slice(args);
    // The pointers, then the null that ends them.
    let mut pointer = strings_at;
    let mut slot = (argv - stack_va) as usize;
    for part in core::iter::once(name).chain(args.split(|b| *b == 0).take(count)) {
        stack[slot..slot + 8].copy_from_slice(&pointer.to_le_bytes());
        pointer += part.len() as u64 + 1;
        slot += 8;
    }
    stack[slot..slot + 8].fill(0);
    Some(Start { rsp: argv, argc: argc as u64, argv })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VA: u64 = 0x404000;

    fn string_at(stack: &[u8; 4096], va: u64) -> &[u8] {
        let at = (va - VA) as usize;
        let end = stack[at..].iter().position(|b| *b == 0).unwrap();
        &stack[at..at + end]
    }

    fn pointer(stack: &[u8; 4096], va: u64) -> u64 {
        let at = (va - VA) as usize;
        u64::from_le_bytes(stack[at..at + 8].try_into().unwrap())
    }

    #[test]
    fn name_and_arguments_are_laid_out_as_main_expects() {
        let mut stack = [0u8; 4096];
        let start = place(&mut stack, VA, b"reader", b"docs/keys.txt\0two words\0").unwrap();
        assert_eq!(start.argc, 3);
        assert_eq!(start.rsp, start.argv);
        assert_eq!(start.rsp % 16, 0);
        assert!(start.rsp > VA && start.rsp < VA + 4096);
        let got: Vec<&[u8]> = (0..3).map(|i| string_at(&stack, pointer(&stack, start.argv + 8 * i))).collect();
        assert_eq!(got, [&b"reader"[..], b"docs/keys.txt", b"two words"]);
        assert_eq!(pointer(&stack, start.argv + 24), 0);
        // Everything below the array is untouched.
        assert!(stack[..(start.rsp - VA) as usize].iter().all(|b| *b == 0));
    }

    #[test]
    fn a_program_with_no_arguments_gets_its_name() {
        let mut stack = [0u8; 4096];
        let start = place(&mut stack, VA, b"hello", b"").unwrap();
        assert_eq!(start.argc, 1);
        assert_eq!(string_at(&stack, pointer(&stack, start.argv)), b"hello");
        assert_eq!(pointer(&stack, start.argv + 8), 0);
    }

    #[test]
    fn too_many_too_long_or_malformed_arguments_are_refused() {
        let mut stack = [0u8; 4096];
        let many = b"1\0".repeat(MAX_ARGS + 1);
        assert_eq!(place(&mut stack, VA, b"x", &many), None);
        let most = place(&mut stack, VA, b"x", &many[2..]).unwrap();
        assert_eq!((most.argc, pointer(&stack, most.argv + 8 * most.argc)), (1 + MAX_ARGS as u64, 0));
        let long = [b'a'; ARG_BYTES];
        assert_eq!(place(&mut stack, VA, b"x", &long), None);
        let mut fits = [b'a'; ARG_BYTES];
        fits[ARG_BYTES - 1] = 0;
        assert!(place(&mut stack, VA, b"x", &fits).is_some_and(|start| start.rsp > VA + 2048));
        for bad in [&b"no-nul"[..], b"\0", b"a\0\0b\0"] {
            assert_eq!(place(&mut stack, VA, b"x", bad), None, "{bad:?}");
        }
        assert_eq!(place(&mut stack, VA, b"", b""), None);
        assert_eq!(place(&mut stack, VA, b"a\0b", b""), None);
    }
}
