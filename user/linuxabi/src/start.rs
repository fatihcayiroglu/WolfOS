//! The stack a program begins with: its words, its surroundings and what the
//! kernel tells its C library.

use alloc::vec::Vec;

/// The numbers of the auxiliary vector.
pub mod aux {
    pub const PHDR: u64 = 3;
    pub const PHENT: u64 = 4;
    pub const PHNUM: u64 = 5;
    pub const PAGESZ: u64 = 6;
    pub const BASE: u64 = 7;
    pub const FLAGS: u64 = 8;
    pub const ENTRY: u64 = 9;
    pub const UID: u64 = 11;
    pub const EUID: u64 = 12;
    pub const GID: u64 = 13;
    pub const EGID: u64 = 14;
    pub const PLATFORM: u64 = 15;
    pub const HWCAP: u64 = 16;
    pub const CLKTCK: u64 = 17;
    pub const SECURE: u64 = 23;
    pub const RANDOM: u64 = 25;
    pub const EXECFN: u64 = 31;
}

/// What is to be at the end of the stack that ends at `top`: where the stack
/// pointer is then, 16-byte aligned, and the bytes from there on. `known` goes
/// into the auxiliary vector as it is; the ones that point at the stack are
/// added.
pub fn stack(top: u64, words: &[&[u8]], surroundings: &[&[u8]], known: &[(u64, u64)], random: &[u8; 16], name: &[u8]) -> (u64, Vec<u8>) {
    // The texts are at the very end; first where each is among them.
    let mut texts = Vec::new();
    let mut add = |text: &[u8]| {
        let at = texts.len();
        texts.extend_from_slice(text);
        texts.push(0);
        at
    };
    let words: Vec<usize> = words.iter().map(|w| add(w)).collect();
    let surroundings: Vec<usize> = surroundings.iter().map(|w| add(w)).collect();
    let (name, platform) = (add(name), add(b"x86_64"));
    let random_at = texts.len();
    texts.extend_from_slice(random);
    texts.resize(texts.len().next_multiple_of(16), 0);
    let place = (top & !15) - texts.len() as u64;
    let own = [(aux::RANDOM, random_at), (aux::PLATFORM, platform), (aux::EXECFN, name)];
    let mut out: Vec<u64> = Vec::new();
    out.push(words.len() as u64);
    for list in [&words, &surroundings] {
        out.extend(list.iter().map(|&at| place + at as u64));
        out.push(0);
    }
    for (kind, value) in known.iter().copied().chain(own.map(|(kind, at)| (kind, place + at as u64))).chain([(0, 0)]) {
        out.extend([kind, value]);
    }
    // The pointer is at a multiple of 16.
    let gap = out.len() % 2;
    let sp = place - 8 * (out.len() + gap) as u64;
    let mut bytes: Vec<u8> = out.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.resize(bytes.len() + 8 * gap, 0);
    bytes.extend(texts);
    (sp, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_c_library_finds_everything() {
        for count in 0..5 {
            let words: Vec<&[u8]> = [&b"/bin/one"[..], b"two", b"", b"four", b"5"][..count].to_vec();
            let top = 0x10_0000;
            let (sp, bytes) = stack(top, &words, &[b"A=1", b"B="], &[(aux::PAGESZ, 4096)], &[7; 16], b"/bin/one");
            assert_eq!((sp % 16, sp + bytes.len() as u64), (0, top));
            let word = |at: u64| u64::from_le_bytes(bytes[(at - sp) as usize..][..8].try_into().unwrap());
            let text = |at: u64| bytes[(at - sp) as usize..].split(|&b| b == 0).next().unwrap();
            assert_eq!(word(sp), count as u64);
            let mut at = sp + 8;
            for want in &words {
                assert_eq!(text(word(at)), *want);
                at += 8;
            }
            assert_eq!(word(at), 0);
            assert_eq!((text(word(at + 8)), text(word(at + 16)), word(at + 24)), (&b"A=1"[..], &b"B="[..], 0));
            at += 32;
            let mut seen = Vec::new();
            while word(at) != 0 {
                seen.push((word(at), word(at + 8)));
                at += 16;
            }
            let get = |kind| seen.iter().find(|s| s.0 == kind).unwrap().1;
            assert_eq!(get(aux::PAGESZ), 4096);
            assert_eq!(text(get(aux::EXECFN)), b"/bin/one");
            assert_eq!(text(get(aux::PLATFORM)), b"x86_64");
            assert_eq!(bytes[(get(aux::RANDOM) - sp) as usize..][..16], [7; 16]);
        }
    }
}
