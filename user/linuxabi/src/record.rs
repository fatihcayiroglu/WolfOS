//! What Linux writes into a program's memory about files and itself.

use alloc::vec::Vec;

pub const FOLDER: u32 = 0o040_000;
pub const FILE: u32 = 0o100_000;
pub const LINK: u32 = 0o120_000;
pub const DEVICE: u32 = 0o020_000;
pub const PIPE: u32 = 0o010_000;
pub const SOCKET: u32 = 0o140_000;

/// What there is to say about a file.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct About {
    pub number: u64,
    /// The kind and who may do what.
    pub mode: u32,
    pub size: u64,
    /// Seconds since 1970.
    pub date: u64,
}

const BLOCK: u64 = 4096;
/// The one volume there is.
const VOLUME: u64 = 1;
/// The one person there is.
pub const PERSON: u32 = 1000;

fn put(out: &mut [u8], at: usize, bytes: &[u8]) {
    out[at..at + bytes.len()].copy_from_slice(bytes);
}

/// `struct stat`
pub fn stat(about: &About) -> [u8; 144] {
    let mut out = [0; 144];
    for (at, value) in [(0, VOLUME), (8, about.number), (16, 1), (48, about.size), (56, BLOCK), (64, about.size.div_ceil(512)), (72, about.date), (88, about.date), (104, about.date)] {
        put(&mut out, at, &value.to_le_bytes());
    }
    for (at, value) in [(24, about.mode), (28, PERSON), (32, PERSON)] {
        put(&mut out, at, &value.to_le_bytes());
    }
    out
}

/// `struct statx`, with everything but when it was made.
pub fn statx(about: &About) -> [u8; 256] {
    let mut out = [0; 256];
    for (at, value) in [(0, 0x7ffu32), (4, BLOCK as u32), (16, 1), (20, PERSON), (24, PERSON), (140, VOLUME as u32)] {
        put(&mut out, at, &value.to_le_bytes());
    }
    put(&mut out, 28, &(about.mode as u16).to_le_bytes());
    for (at, value) in [(32, about.number), (40, about.size), (48, about.size.div_ceil(512)), (64, about.date), (96, about.date), (112, about.date)] {
        put(&mut out, at, &value.to_le_bytes());
    }
    out
}

/// What there is to say about where files are.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Volume {
    pub kind: u64,
    /// KiB.
    pub all: u64,
    pub free: u64,
    pub writes: bool,
}
impl Volume {
    /// WolfFS, which has no number on Linux, and Linux' number for `/proc`.
    pub const WOLFFS: u64 = 0x574f_4c46;
    pub const PROC: u64 = 0x9fa0;
    pub const MEMORY: u64 = 0x0102_1994;
}

/// `struct statfs`. How many files there may be is not told.
pub fn statfs(volume: &Volume) -> [u8; 120] {
    let mut out = [0; 120];
    let blocks = |kib: u64| kib * 1024 / BLOCK;
    // The flags are known: 0x20, with 1 for what is only read.
    let flags = 0x20 | u64::from(!volume.writes);
    for (at, value) in [(0, volume.kind), (8, BLOCK), (16, blocks(volume.all)), (24, blocks(volume.free)), (32, blocks(volume.free)), (56, VOLUME), (64, crate::path::NAME as u64), (72, BLOCK), (80, flags)] {
        put(&mut out, at, &value.to_le_bytes());
    }
    out
}

/// `struct linux_dirent64`; `next` is where reading goes on after it.
pub fn entry(number: u64, next: u64, mode: u32, name: &[u8]) -> Vec<u8> {
    let length = (19 + name.len() + 1).next_multiple_of(8);
    let mut out = Vec::with_capacity(length);
    out.extend(number.to_le_bytes());
    out.extend(next.to_le_bytes());
    out.extend((length as u16).to_le_bytes());
    out.push((mode >> 12) as u8);
    out.extend(name);
    out.resize(length, 0);
    out
}

/// `struct utsname`
pub fn names() -> [u8; 390] {
    let mut out = [0; 390];
    // The version is one whose calls are the ones answered here: C libraries
    // look whether it is new enough for them.
    for (n, text) in ["Linux", "wolfos", "5.10.0-wolfos", "WolfLinux", "x86_64", "(none)"].iter().enumerate() {
        put(&mut out, n * 65, text.as_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_aligned_and_end() {
        for length in 1..40 {
            let name = vec![b'a'; length];
            let one = entry(5, 9, FILE, &name);
            assert_eq!(one.len() % 8, 0);
            assert_eq!(u16::from_le_bytes([one[16], one[17]]) as usize, one.len());
            assert_eq!((one[18], &one[19..19 + length], one[19 + length]), (8, &name[..], 0));
        }
        assert_eq!(entry(1, 1, FOLDER, b"x")[18], 4);
    }

    /// On Linux itself: the fields are where its C library reads them.
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn a_volume_is_told_as_linux_does() {
        let ours = statfs(&Volume { kind: Volume::WOLFFS, all: 4000, free: 1000, writes: false });
        let word = |at: usize| u64::from_le_bytes(ours[at..at + 8].try_into().unwrap());
        assert_eq!([0, 8, 16, 24, 32, 64, 72, 80].map(word), [0x574f_4c46, 4096, 1000, 250, 250, 255, 4096, 0x21]);
    }

    /// On Linux itself: the same file, told by it and by this.
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn a_stat_is_where_linux_has_it() {
        use std::os::unix::fs::MetadataExt;
        let real = std::fs::metadata("Cargo.toml").unwrap();
        let ours = stat(&About { number: real.ino(), mode: real.mode(), size: real.size(), date: real.mtime() as u64 });
        let word = |at: usize| u64::from_le_bytes(ours[at..at + 8].try_into().unwrap());
        assert_eq!((word(8), word(48), word(88)), (real.ino(), real.size(), real.mtime() as u64));
        assert_eq!(u32::from_le_bytes(ours[24..28].try_into().unwrap()), real.mode());
    }
}
