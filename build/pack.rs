//! Packs programs for the kernel (ADR-0546); `model/src/packed.rs` says how, and
//! unpacks them.

/// How far back a piece may look.
const FAR: usize = 0xffff;
/// How many places that begin the same are looked at.
const TRIES: usize = 256;
const NOWHERE: u32 = u32::MAX;

fn begins(bytes: &[u8], at: usize) -> usize {
    let four = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    (four.wrapping_mul(0x9e37_79b1) >> 16) as usize
}

/// The rest of a count over fifteen.
fn count(all: usize, to: &mut Vec<u8>) {
    if let Some(mut rest) = all.checked_sub(15) {
        while rest >= 255 {
            to.push(255);
            rest -= 255;
        }
        to.push(rest as u8);
    }
}

/// Where places that begin the same were last.
struct Seen {
    last: Vec<u32>,
    before: Vec<u32>,
    next: usize,
}
impl Seen {
    /// The longest repeat at `at`, and how far back it is.
    fn longest(&mut self, bytes: &[u8], at: usize) -> (usize, usize) {
        if at + 4 > bytes.len() {
            return (0, 0);
        }
        while self.next < at {
            let kind = begins(bytes, self.next);
            self.before[self.next] = std::mem::replace(&mut self.last[kind], self.next as u32);
            self.next += 1;
        }
        let (mut best, mut place) = ((0, 0), self.last[begins(bytes, at)]);
        for _ in 0..TRIES {
            if place == NOWHERE || at - place as usize > FAR {
                break;
            }
            let from = place as usize;
            let same = bytes[from..].iter().zip(&bytes[at..]).take_while(|(a, b)| a == b).count();
            if same > best.0 {
                best = (same, at - from);
            }
            place = self.before[from];
        }
        if best.0 < 4 { (0, 0) } else { best }
    }
}

pub fn pack(bytes: &[u8]) -> Vec<u8> {
    let mut to = u32::try_from(bytes.len()).expect("a program under 4 GiB").to_le_bytes().to_vec();
    let mut seen = Seen { last: vec![NOWHERE; 1 << 16], before: vec![NOWHERE; bytes.len()], next: 0 };
    // Up to where it is written, and where a repeat is looked for.
    let (mut done, mut at) = (0, 0);
    while at < bytes.len() {
        let (mut same, mut back) = seen.longest(bytes, at);
        if same == 0 {
            at += 1;
            continue;
        }
        // One that begins a byte later may be longer.
        loop {
            let (more, other) = seen.longest(bytes, at + 1);
            if more <= same + 1 {
                break;
            }
            (at, same, back) = (at + 1, more, other);
        }
        let letters = at - done;
        to.push((letters.min(15) << 4 | (same - 4).min(15)) as u8);
        count(letters, &mut to);
        to.extend(&bytes[done..at]);
        to.extend((back as u16).to_le_bytes());
        count(same - 4, &mut to);
        at += same;
        done = at;
    }
    let letters = bytes.len() - done;
    to.push((letters.min(15) << 4) as u8);
    count(letters, &mut to);
    to.extend(&bytes[done..]);
    to
}
