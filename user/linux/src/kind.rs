//! Which of two programs this is: `linux`, or `mac` (WolfDarwin, ADR-0544), which
//! has one program for Linux in it that starts those for macOS.

unsafe extern "C" {
    // build.rs links it: `user/darwin` for `mac`, nothing for `linux`.
    static wolfos_darwin_start: u8;
    static wolfos_darwin_end: u8;
}

/// What starts a program for macOS; empty for `linux`.
pub fn starter() -> &'static [u8] {
    let (start, end) = (&raw const wolfos_darwin_start, &raw const wolfos_darwin_end);
    // SAFETY: the linker put them at the ends of what it linked, which is only
    // read, as long as this program runs.
    unsafe { core::slice::from_raw_parts(start, end as usize - start as usize) }
}
pub fn name() -> &'static str {
    if starter().is_empty() { "linux" } else { "mac" }
}
/// The folder its programs may write in, which is `/` for them.
pub fn own() -> &'static str {
    if starter().is_empty() { "data/linux/" } else { "data/mac/" }
}
