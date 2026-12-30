//! What a package is packed with (ADR-0571): gzip, xz and zstd, given in pieces. Each says
//! whether all of it came as it was packed.

use alloc::{vec, vec::Vec};
use lzma_rust2::{Lzma2Reader, Read as _};
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};
use wolfos_model::deflate;

/// The most a package may want remembered of what came before.
const WINDOW: u64 = 128 << 20;
const PIECE: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Plain,
    Gzip,
    Xz,
    Zstd,
}
impl How {
    /// By the end of the name, as Debian has it.
    pub fn of(name: &str) -> Option<Self> {
        Some(match name.rsplit_once(".tar")?.1 {
            "" => Self::Plain,
            ".gz" => Self::Gzip,
            ".xz" => Self::Xz,
            ".zst" => Self::Zstd,
            _ => return None,
        })
    }
}

/// Gives the bytes from a place on, and whether it could.
pub type From<'a> = &'a mut dyn FnMut(u64, &mut [u8]) -> bool;

/// What is packed, read from the front.
struct Packed<'a, 'b> {
    from: &'a mut (dyn FnMut(u64, &mut [u8]) -> bool + 'b),
    /// The next byte of the file that is not in `room`, and the end.
    at: u64,
    end: u64,
    room: Vec<u8>,
    used: usize,
}
impl Packed<'_, '_> {
    fn is_over(&self) -> bool {
        self.used == self.room.len() && self.at == self.end
    }
    fn some(&mut self, to: &mut [u8]) -> Option<usize> {
        if self.used == self.room.len() {
            let now = (self.end - self.at).min(PIECE as u64);
            self.room.resize(now as usize, 0);
            self.used = 0;
            if now > 0 && !(self.from)(self.at, &mut self.room) {
                self.used = self.room.len();
                return None;
            }
            self.at += now;
        }
        let count = to.len().min(self.room.len() - self.used);
        to[..count].copy_from_slice(&self.room[self.used..self.used + count]);
        self.used += count;
        Some(count)
    }
    fn all(&mut self, mut to: &mut [u8]) -> Option<()> {
        while !to.is_empty() {
            let count = self.some(to).filter(|&count| count > 0)?;
            to = &mut to[count..];
        }
        Some(())
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut to = [0; N];
        self.all(&mut to).map(|()| to)
    }
}
/// The same, and how long what was read of it is.
struct Counted<'a, 'b, 'c>(&'a mut Packed<'b, 'c>, u64);
impl lzma_rust2::Read for Counted<'_, '_, '_> {
    fn read(&mut self, to: &mut [u8]) -> lzma_rust2::Result<usize> {
        let count = self.0.some(to).ok_or(lzma_rust2::Error::Eof)?;
        self.1 += count as u64;
        Ok(count)
    }
}
impl ruzstd::io::Read for Counted<'_, '_, '_> {
    fn read(&mut self, to: &mut [u8]) -> Result<usize, ruzstd::io::Error> {
        self.0.some(to).ok_or(ruzstd::io::Error::from(ruzstd::io::ErrorKind::UnexpectedEof))
    }
}

/// Sums as gzip and xz keep them, by the polynomial from its other end.
const fn table(polynomial: u64) -> [u64; 256] {
    let (mut all, mut n) = ([0; 256], 0);
    while n < 256 {
        let (mut sum, mut bit) = (n as u64, 0);
        while bit < 8 {
            sum = if sum & 1 == 1 { sum >> 1 ^ polynomial } else { sum >> 1 };
            bit += 1;
        }
        all[n] = sum;
        n += 1;
    }
    all
}
static CRC32: [u64; 256] = table(0xedb8_8320);
static CRC64: [u64; 256] = table(0xc96c_5795_d787_0f42);
fn add(table: &[u64; 256], sum: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(sum, |sum, &byte| table[(sum as u8 ^ byte) as usize] ^ sum >> 8)
}
fn crc32(bytes: &[u8]) -> u32 {
    !add(&CRC32, 0xffff_ffff, bytes) as u32
}

/// Give all of what is packed there to `out`, which says whether it wants more. None if it
/// is not whole or not right, or if `out` wanted no more.
pub fn unpack(from: From<'_>, at: u64, long: u64, how: How, out: &mut dyn FnMut(&[u8]) -> bool) -> Option<()> {
    let mut packed = Packed { from, at, end: at.checked_add(long)?, room: Vec::new(), used: 0 };
    // One may come after another.
    loop {
        match how {
            How::Plain => {
                let mut piece = vec![0; PIECE];
                loop {
                    match packed.some(&mut piece)? {
                        0 => break,
                        count if !out(&piece[..count]) => return None,
                        _ => {}
                    }
                }
            }
            How::Gzip => gzip(&mut packed, out)?,
            How::Xz => xz(&mut packed, out)?,
            How::Zstd => zstd(&mut packed, out)?,
        }
        if packed.is_over() {
            return Some(());
        }
    }
}

fn gzip(packed: &mut Packed<'_, '_>, out: &mut dyn FnMut(&[u8]) -> bool) -> Option<()> {
    let [0x1f, 0x8b, 8, flags, ..] = packed.array::<10>()? else { return None };
    if flags & 4 != 0 {
        for _ in 0..u16::from_le_bytes(packed.array()?) {
            packed.array::<1>()?;
        }
    }
    // Its name, and what was said of it.
    for flag in [8, 16] {
        while flags & flag != 0 && packed.array::<1>()? != [0] {}
    }
    if flags & 2 != 0 {
        packed.array::<2>()?;
    }
    let (mut sum, mut size) = (0xffff_ffff, 0u32);
    let mut window: alloc::boxed::Box<[u8; deflate::WINDOW]> = vec![0; deflate::WINDOW].try_into().ok()?;
    deflate::inflate(&mut || packed.array::<1>().map(|[byte]| byte), &mut window, &mut |bytes| {
        sum = add(&CRC32, sum, bytes);
        size = size.wrapping_add(bytes.len() as u32);
        out(bytes)
    })
    .ok()?;
    (u32::from_le_bytes(packed.array()?) == !sum as u32 && u32::from_le_bytes(packed.array()?) == size).then_some(())
}

fn zstd(packed: &mut Packed<'_, '_>, out: &mut dyn FnMut(&[u8]) -> bool) -> Option<()> {
    let mut decoder = FrameDecoder::new();
    decoder.set_max_window_size(WINDOW);
    let mut source = Counted(packed, 0);
    decoder.init(&mut source).ok()?;
    let mut piece = vec![0; PIECE];
    loop {
        if !decoder.is_finished() {
            decoder.decode_blocks(&mut source, BlockDecodingStrategy::UptoBlocks(1)).ok()?;
        }
        while decoder.can_collect() > 0 {
            let count = ruzstd::io::Read::read(&mut decoder, &mut piece).ok()?;
            if count == 0 || !out(&piece[..count]) {
                return None;
            }
        }
        if decoder.is_finished() {
            break;
        }
    }
    (decoder.get_checksum_from_data().is_none() || decoder.get_checksum_from_data() == decoder.get_calculated_checksum()).then_some(())
}

/// A number of xz's, seven bits in a byte.
fn number(next: &mut dyn FnMut() -> Option<u8>) -> Option<u64> {
    let mut all = 0;
    for n in 0..9 {
        let byte = next()?;
        all |= u64::from(byte & 0x7f) << (7 * n);
        if byte & 0x80 == 0 {
            // A last byte of nothing is a longer way to say the same.
            return (byte != 0 || n == 0).then_some(all);
        }
    }
    None
}
/// One stream, by the .xz file format 1.2.
fn xz(packed: &mut Packed<'_, '_>, out: &mut dyn FnMut(&[u8]) -> bool) -> Option<()> {
    let head = packed.array::<12>()?;
    if &head[..7] != b"\xfd7zXZ\0\0" || crc32(&head[6..8]).to_le_bytes() != head[8..] {
        return None;
    }
    let (sums, start, long) = match head[7] {
        0 => (None, 0, 0),
        1 => (Some(&CRC32), 0xffff_ffff, 4),
        4 => (Some(&CRC64), u64::MAX, 8),
        _ => return None,
    };
    let mut blocks = Vec::new();
    let mut piece = vec![0; PIECE];
    loop {
        let [size] = packed.array()?;
        if size == 0 {
            break;
        }
        let mut block = vec![0; (usize::from(size) + 1) * 4];
        block[0] = size;
        packed.all(&mut block[1..])?;
        let (told, sum) = block.split_at(block.len() - 4);
        if crc32(told).to_le_bytes() != sum {
            return None;
        }
        let mut rest = told[2..].iter().copied();
        let mut next = || rest.next();
        // One filter, LZMA2, which has one byte to say how far back it looks.
        let flags = told[1];
        let packed_size = if flags & 0x40 != 0 { Some(number(&mut next)?) } else { None };
        let whole_size = if flags & 0x80 != 0 { Some(number(&mut next)?) } else { None };
        if flags & 0x3f != 0 || number(&mut next)? != 0x21 || number(&mut next)? != 1 {
            return None;
        }
        let back = match next()? {
            40 => u64::from(u32::MAX),
            bits @ 0..40 => (2 | u64::from(bits & 1)) << (bits / 2 + 11),
            _ => return None,
        };
        if back > WINDOW || rest.any(|byte| byte != 0) {
            return None;
        }
        let mut reader = Lzma2Reader::new(Counted(packed, 0), back as u32, None);
        let (mut sum, mut count) = (start, 0u64);
        loop {
            let now = reader.read(&mut piece).ok()?;
            if now == 0 {
                break;
            }
            if let Some(table) = sums {
                sum = add(table, sum, &piece[..now]);
            }
            count += now as u64;
            if !out(&piece[..now]) {
                return None;
            }
        }
        let own = reader.into_inner().1;
        if packed_size.is_some_and(|told| told != own) || whole_size.is_some_and(|told| told != count) {
            return None;
        }
        for _ in 0..own.wrapping_neg() % 4 {
            if packed.array()? != [0] {
                return None;
            }
        }
        let mut kept = [0; 8];
        packed.all(&mut kept[..long])?;
        if kept[..long] != (sum ^ start).to_le_bytes()[..long] {
            return None;
        }
        blocks.push((block.len() as u64 + own + long as u64, count));
    }
    // The index: how many, and how long each is, packed and not.
    let mut index = vec![0];
    let mut next = || packed.array::<1>().map(|[byte]| byte).inspect(|&byte| index.push(byte));
    if number(&mut next)? != blocks.len() as u64 {
        return None;
    }
    for (own, count) in blocks {
        if number(&mut next)? != own || number(&mut next)? != count {
            return None;
        }
    }
    while index.len() % 4 != 0 {
        if packed.array()? != [0] {
            return None;
        }
        index.push(0);
    }
    if packed.array()? != crc32(&index).to_le_bytes() {
        return None;
    }
    let tail = packed.array::<12>()?;
    let size = u32::from_le_bytes([tail[4], tail[5], tail[6], tail[7]]);
    let is_right = crc32(&tail[4..10]).to_le_bytes() == tail[..4] && tail[8..10] == head[6..8] && &tail[10..] == b"YZ";
    (is_right && (u64::from(size) + 1) * 4 == index.len() as u64 + 4).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, process::{Command, Stdio}};

    fn read(bytes: &[u8], how: How) -> Option<Vec<u8>> {
        let mut all = Vec::new();
        let mut from = |at: u64, to: &mut [u8]| bytes.get(at as usize..at as usize + to.len()).map(|from| to.copy_from_slice(from)).is_some();
        unpack(&mut from, 0, bytes.len() as u64, how, &mut |bytes| {
            all.extend(bytes);
            true
        })?;
        Some(all)
    }
    /// As Linux' own program packs it.
    fn packed(words: &[&str], bytes: &[u8]) -> Vec<u8> {
        let mut child = Command::new(words[0]).args(&words[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut to = child.stdin.take().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || to.write_all(bytes).unwrap());
            child.wait_with_output().unwrap().stdout
        })
    }

    #[test]
    fn what_other_programs_pack_is_read_and_damage_is_seen() {
        let mut seed = 7u32;
        let mut plain: Vec<u8> = (0..700_000u32).flat_map(|n| alloc::format!("{} ", n % 977).into_bytes()).collect();
        plain.extend((0..300_000).map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as u8
        }));
        let small = b"wolf\n".to_vec();
        for (how, words) in [
            (How::Gzip, &["gzip", "-9c"][..]), (How::Xz, &["xz", "-c", "-T1"]), (How::Xz, &["xz", "-c", "-T2", "--block-size=1MiB", "-1"]),
            (How::Xz, &["xz", "-c", "--check=crc32"]), (How::Xz, &["xz", "-c", "--check=none"]), (How::Zstd, &["zstd", "-19", "-c"]), (How::Zstd, &["zstd", "-1", "-c", "--no-check"]), (How::Plain, &["cat"]),
        ] {
            for bytes in [&plain, &small, &Vec::new()] {
                let one = packed(words, bytes);
                assert!(read(&one, how).as_ref() == Some(bytes), "{words:?} {}", bytes.len());
                if how == How::Plain {
                    continue;
                }
                // Two of them are one after the other.
                assert!(read(&[one.clone(), one.clone()].concat(), how) == Some([&bytes[..], bytes].concat()), "{words:?}");
                assert_eq!(read(&one[..one.len() - 1], how), None, "{words:?}");
                assert_eq!(read(&[&one[..], b"xx"].concat(), how), None, "{words:?}");
            }
            if how != How::Plain && !words.contains(&"--check=none") && !words.contains(&"--no-check") {
                let one = packed(words, &plain);
                for at in [one.len() / 3, one.len() / 2, one.len() - 9] {
                    let mut wrong = one.clone();
                    wrong[at] ^= 4;
                    assert_eq!(read(&wrong, how), None, "{words:?} {at}");
                }
            }
        }
        // What is not packed so, and what wants too much remembered.
        for how in [How::Gzip, How::Xz, How::Zstd] {
            assert_eq!((read(&plain, how), read(b"", how)), (None, None));
        }
        assert_eq!(read(&packed(&["xz", "-c", "--lzma2=dict=256MiB"], &small), How::Xz), None);
        assert_eq!(read(&packed(&["xz", "-c", "--check=sha256"], &small), How::Xz), None);
    }

    #[test]
    fn who_wants_no_more_gets_no_more() {
        let one = packed(&["zstd", "-c"], &vec![b'a'; 1 << 20]);
        let mut count = 0;
        let done = unpack(&mut |at, to| one.get(at as usize..at as usize + to.len()).map(|from| to.copy_from_slice(from)).is_some(), 0, one.len() as u64, How::Zstd, &mut |_| {
            count += 1;
            false
        });
        assert_eq!((done, count), (None, 1));
        assert_eq!(["control.tar", "data.tar.gz", "data.tar.xz", "data.tar.zst", "data.tar.lzma", "data"].map(How::of), [Some(How::Plain), Some(How::Gzip), Some(How::Xz), Some(How::Zstd), None, None]);
    }
}
