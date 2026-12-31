//! What turns a person's files on the disk (ADR-0534): AES-256 in XTS mode
//! (IEEE 1619) for contents, with the block's number, and for names a Feistel
//! network of four rounds over AES-256, so that all of a name depends on all
//! of it. In the constant-time form without vector code: .cargo/config.toml.

use aes::Aes256;
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use wolfos_model::file_seal::{self, Cipher, NAME, PIECE};
use wolfos_model::vault::{KEY, wipe};

/// Pieces that are turned at once: what the cipher does fastest.
const AT_ONCE: usize = 8;

pub struct FileCipher {
    contents: Aes256,
    tweaks: Aes256,
    names: Aes256,
}

impl FileCipher {
    /// With the keys that come of `key`.
    pub fn new(key: &[u8; KEY]) -> Option<Self> {
        let mut parts = file_seal::parts(key)?;
        let own = Self::of(&parts);
        parts.iter_mut().for_each(|part| wipe(part));
        Some(own)
    }

    fn of([contents, tweaks, names]: &[[u8; KEY]; 3]) -> Self {
        Self { contents: Aes256::new(contents.into()), tweaks: Aes256::new(tweaks.into()), names: Aes256::new(names.into()) }
    }

    /// One half of a name, mixed into the other: AES twice in a chain, first
    /// over where the name stands and which round it is.
    fn mix(&self, parent: u16, round: u8, half: &[u8; PIECE], into: &mut [u8; PIECE]) {
        let mut piece = [0; PIECE];
        piece[..2].copy_from_slice(&parent.to_le_bytes());
        piece[2] = round;
        let mut block = piece.into();
        self.names.encrypt_block(&mut block);
        for (byte, half) in block.iter_mut().zip(half) {
            *byte ^= half;
        }
        self.names.encrypt_block(&mut block);
        for (byte, mixed) in into.iter_mut().zip(&block) {
            *byte ^= mixed;
        }
    }
}

/// The tweak of the next piece: times x in GF(2^128).
fn next(tweak: u128) -> u128 {
    tweak << 1 ^ if tweak >> 127 != 0 { 0x87 } else { 0 }
}

impl Cipher for FileCipher {
    fn block(&self, lba: u64, bytes: &mut [u8], seal: bool) {
        let mut first = u128::from(lba).to_le_bytes().into();
        self.tweaks.encrypt_block(&mut first);
        let mut tweak = u128::from_le_bytes(first.into());
        let (pieces, rest) = bytes.as_chunks_mut::<PIECE>();
        debug_assert!(rest.is_empty(), "blocks are whole pieces");
        for pieces in pieces.chunks_mut(AT_ONCE) {
            let mut blocks = [aes::Block::default(); AT_ONCE];
            let mut tweaks = [0; AT_ONCE];
            for ((block, own), piece) in blocks.iter_mut().zip(&mut tweaks).zip(&*pieces) {
                *own = tweak;
                *block = (u128::from_le_bytes(*piece) ^ tweak).to_le_bytes().into();
                tweak = next(tweak);
            }
            let turned = &mut blocks[..pieces.len()];
            if seal { self.contents.encrypt_blocks(turned) } else { self.contents.decrypt_blocks(turned) }
            for ((block, own), piece) in turned.iter().zip(&tweaks).zip(pieces) {
                *piece = (u128::from_le_bytes((*block).into()) ^ own).to_le_bytes();
            }
        }
    }

    fn name(&self, parent: u16, name: &mut [u8; NAME], seal: bool) {
        let ([left, right], _) = name.as_chunks_mut::<PIECE>() else { return };
        for round in 0..4 {
            let round = if seal { round } else { 3 - round };
            if round % 2 == 0 { self.mix(parent, round, right, left) } else { self.mix(parent, round, left, right) }
        }
    }

    /// AES in a chain (CBC-MAC) over what it is for and how long it is, then
    /// the text. The third byte tells it from a round of `mix`.
    fn mix_text(&self, parent: u16, place: u8, text: &[u8], into: &mut [u8; PIECE]) {
        let mut piece = [0; PIECE];
        piece[..2].copy_from_slice(&parent.to_le_bytes());
        (piece[2], piece[3]) = (4, place);
        piece[4..12].copy_from_slice(&(text.len() as u64).to_le_bytes());
        let mut block = piece.into();
        self.names.encrypt_block(&mut block);
        for part in text.chunks(PIECE) {
            block.iter_mut().zip(part).for_each(|(byte, part)| *byte ^= part);
            self.names.encrypt_block(&mut block);
        }
        into.iter_mut().zip(&block).for_each(|(byte, mixed)| *byte ^= mixed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &str) -> Vec<u8> {
        (0..text.len() / 2).map(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).unwrap()).collect()
    }

    /// IEEE 1619-2007, vector 10: XTS-AES-256, data unit 0xff.
    #[test]
    fn contents_are_turned_as_the_standard_says() {
        let keys = [
            bytes("2718281828459045235360287471352662497757247093699959574966967627").try_into().unwrap(),
            bytes("3141592653589793238462643383279502884197169399375105820974944592").try_into().unwrap(),
            [0; KEY],
        ];
        let cipher = FileCipher::of(&keys);
        let plain: Vec<u8> = (0..512).map(|at| at as u8).collect();
        let mut block = plain.clone();
        cipher.block(0xff, &mut block, true);
        assert_eq!(block[..32], bytes("1c3b3a102f770386e4836c99e370cf9bea00803f5e482357a4ae12d414a3e63b"));
        cipher.block(0xff, &mut block, false);
        assert_eq!(block, plain);
    }

    #[test]
    fn a_block_is_another_in_another_place_and_comes_back() {
        let cipher = FileCipher::new(&[5; KEY]).unwrap();
        for size in [512, 4096] {
            let (mut one, mut other) = (vec![7; size], vec![7; size]);
            cipher.block(9, &mut one, true);
            cipher.block(10, &mut other, true);
            assert!(one != other && one[..16] != one[16..32]);
            cipher.block(9, &mut one, false);
            assert!(one.iter().all(|&byte| byte == 7));
        }
    }

    #[test]
    fn every_bit_of_a_name_changes_all_of_it() {
        let cipher = FileCipher::new(&[5; KEY]).unwrap();
        let mut name = [0; NAME];
        name[..9].copy_from_slice(b"diary.txt");
        let mut sealed = name;
        cipher.name(3, &mut sealed, true);
        for bit in 0..8 * NAME {
            let mut other = name;
            other[bit / 8] ^= 1 << (bit % 8);
            cipher.name(3, &mut other, true);
            let same = other.iter().zip(&sealed).filter(|(a, b)| a == b).count();
            assert!(same < 6 && other[..16] != sealed[..16] && other[16..] != sealed[16..], "bit {bit}: {same} bytes are the same");
        }
        let mut elsewhere = name;
        cipher.name(4, &mut elsewhere, true);
        assert_ne!(elsewhere, sealed);
        cipher.name(3, &mut sealed, false);
        assert_eq!(sealed, name);
    }
}
