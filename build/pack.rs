//! Packs programs for the kernel (ADR-0562); `model/src/packed.rs` says how, and
//! unpacks them. Of all ways to say the same bytes this looks for the one that takes
//! the fewest bits, a part at a time, by what the bits said so far would cost.

use super::packed::{ALIGNED, Lengths, Models, NEAR, after, begins, letters_of, slot_begin};

/// The longest repeat one piece says.
const LONG: usize = 273;
/// A repeat so long is taken without looking for anything better.
const ENOUGH: usize = 200;
/// How many places that begin the same are looked at.
const TRIES: usize = 192;
/// How many bytes a way is looked for at once.
const PART: usize = 4096;
const NOWHERE: u32 = u32::MAX;

/// Says bits, each by how likely it was.
struct Bits {
    to: Vec<u8>,
    low: u64,
    range: u32,
    held: u8,
    more: usize,
}
impl Bits {
    fn out(&mut self) {
        if self.low < 0xff00_0000 || self.low > 0xffff_ffff {
            let carry = (self.low >> 32) as u8;
            self.to.push(self.held.wrapping_add(carry));
            self.to.extend(std::iter::repeat_n(0xffu8.wrapping_add(carry), self.more));
            (self.more, self.held) = (0, (self.low >> 24) as u8);
        } else {
            self.more += 1;
        }
        self.low = (self.low & 0x00ff_ffff) << 8;
    }
    fn even(&mut self) {
        while self.range < 1 << 24 {
            self.range <<= 8;
            self.out();
        }
    }
    fn say(&mut self, model: &mut u16, bit: bool) {
        let part = (self.range >> 11) * u32::from(*model);
        if bit {
            self.low += u64::from(part);
            self.range -= part;
            *model -= *model >> 5;
        } else {
            self.range = part;
            *model += (2048 - *model) >> 5;
        }
        self.even();
    }
    fn say_tree(&mut self, models: &mut [u16], bits: u32, value: usize) {
        let mut at = 1;
        for n in (0..bits).rev() {
            let bit = value >> n & 1;
            self.say(&mut models[at], bit != 0);
            at = at << 1 | bit;
        }
    }
    fn say_back(&mut self, models: &mut [u16], bits: u32, value: usize) {
        let mut at = 1;
        for n in 0..bits {
            let bit = value >> n & 1;
            self.say(&mut models[at], bit != 0);
            at = at << 1 | bit;
        }
    }
    fn say_plain(&mut self, bits: u32, value: usize) {
        for n in (0..bits).rev() {
            self.range >>= 1;
            if value >> n & 1 != 0 {
                self.low += u64::from(self.range);
            }
            self.even();
        }
    }
    fn say_length(&mut self, models: &mut Lengths, length: usize) {
        let length = length - 2;
        self.say(&mut models.is_long, length >= 8);
        if length < 8 {
            return self.say_tree(&mut models.short, 3, length);
        }
        self.say(&mut models.is_longer, length >= 16);
        if length < 16 { self.say_tree(&mut models.long, 3, length - 8) } else { self.say_tree(&mut models.longer, 8, length - 16) }
    }
}

/// What bits cost, in sixteenths of one.
struct Costs([u32; 128]);
impl Costs {
    fn new() -> Self {
        Self(std::array::from_fn(|n| (-16. * ((n as f64 + 0.5) / 128.).log2()).round() as u32))
    }
    fn bit(&self, model: u16, bit: bool) -> u32 {
        self.0[usize::from(if bit { 2048 - model } else { model }) >> 4]
    }
    fn tree(&self, models: &[u16], bits: u32, value: usize) -> u32 {
        let whole = 1 << bits | value;
        (1..=bits).map(|n| self.bit(models[whole >> n], whole >> (n - 1) & 1 != 0)).sum()
    }
    fn back(&self, models: &[u16], bits: u32, value: usize) -> u32 {
        let (mut at, mut all) = (1, 0);
        for n in 0..bits {
            let bit = value >> n & 1;
            all += self.bit(models[at], bit != 0);
            at = at << 1 | bit;
        }
        all
    }
    fn length(&self, models: &Lengths, length: usize) -> u32 {
        let length = length - 2;
        match length {
            0..8 => self.bit(models.is_long, false) + self.tree(&models.short, 3, length),
            8..16 => self.bit(models.is_long, true) + self.bit(models.is_longer, false) + self.tree(&models.long, 3, length - 8),
            _ => self.bit(models.is_long, true) + self.bit(models.is_longer, true) + self.tree(&models.longer, 8, length - 16),
        }
    }
    fn letter(&self, models: &[u16], letter: u8, instead: Option<u8>) -> u32 {
        let (mut at, mut all, mut differs) = (1usize, 0, instead.is_none());
        for n in (0..8).rev() {
            let bit = usize::from(letter >> n & 1);
            let of = match instead {
                Some(other) if !differs => {
                    let expected = usize::from(other >> n & 1);
                    differs = expected != bit;
                    at + (1 + expected) * 256
                }
                _ => at,
            };
            all += self.bit(models[of], bit != 0);
            at = at << 1 | bit;
        }
        all
    }
}

/// How far back is said by its two highest bits and how many there are.
fn slot_of(far: usize) -> usize {
    if far < 4 {
        return far;
    }
    let bits = far.ilog2();
    (bits as usize) << 1 | far >> (bits - 1) & 1
}

/// What repeats cost while a part is looked at.
struct Table {
    lengths: [Vec<u32>; 2],
    slots: [[u32; 64]; 4],
    near: [[u32; NEAR]; 4],
    aligned: [u32; ALIGNED],
}
impl Table {
    fn new(costs: &Costs, models: &Models) -> Self {
        let lengths = [&models.new_lengths, &models.old_lengths].map(|of| (0..=LONG).map(|n| if n < 2 { 0 } else { costs.length(of, n) }).collect());
        let mut slots = [[0; 64]; 4];
        for (of, slots) in slots.iter_mut().enumerate() {
            for (n, slot) in slots.iter_mut().enumerate() {
                *slot = costs.tree(&models.slots[of], 6, n) + if n >= 14 { (n as u32 / 2 - 5) * 16 } else { 0 };
            }
        }
        let mut near = [[0; NEAR]; 4];
        for (of, near) in near.iter_mut().enumerate() {
            for (far, cost) in near.iter_mut().enumerate() {
                let slot = slot_of(far);
                *cost = slots[of][slot] + if slot < 4 { 0 } else { costs.back(&models.near[slot], slot as u32 / 2 - 1, far - slot_begin(slot)) };
            }
        }
        Self { lengths, slots, near, aligned: std::array::from_fn(|n| costs.back(&models.aligned, 4, n)) }
    }
    fn place(&self, length: usize, far: usize) -> u32 {
        let of = (length - 2).min(3);
        if far < NEAR { self.near[of][far] } else { self.slots[of][slot_of(far)] + self.aligned[far % ALIGNED] }
    }
}

/// Where places that begin the same were last: by four bytes all of them, by two
/// and three the last one.
struct Seen {
    two: Vec<u32>,
    three: Vec<u32>,
    four: Vec<u32>,
    before: Vec<u32>,
}
fn same(bytes: &[u8], from: usize, at: usize) -> usize {
    bytes[from..].iter().zip(&bytes[at..]).take(LONG).take_while(|(a, b)| a == b).count()
}
impl Seen {
    fn new(count: usize) -> Self {
        Self { two: vec![NOWHERE; 1 << 16], three: vec![NOWHERE; 1 << 16], four: vec![NOWHERE; 1 << 18], before: vec![NOWHERE; count] }
    }
    /// Repeats at `at`, each longer than the one before and farther back: how long,
    /// and how far less one. `at` itself is seen from then on.
    fn repeats(&mut self, bytes: &[u8], at: usize, all: &mut Vec<(usize, usize)>) {
        all.clear();
        let left = bytes.len() - at;
        if left < 4 {
            return;
        }
        let four = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let places = [
            &mut self.two[four as usize & 0xffff],
            &mut self.three[((four << 8).wrapping_mul(0x9e37_79b1) >> 16) as usize],
            &mut self.four[(four.wrapping_mul(0x9e37_79b1) >> 14) as usize],
        ];
        let [two, three, mut place] = places.map(|place| std::mem::replace(place, at as u32));
        self.before[at] = place;
        let mut best = 1;
        let mut look = |place: u32, best: &mut usize| {
            let long = same(bytes, place as usize, at);
            if long > *best {
                *best = long;
                all.push((long, at - place as usize - 1));
            }
        };
        for place in [two, three] {
            if place != NOWHERE {
                look(place, &mut best);
            }
        }
        for _ in 0..TRIES {
            if place == NOWHERE || best >= LONG.min(left) {
                break;
            }
            // Only one that is longer than the best has the byte behind that.
            if bytes[place as usize + best] == bytes[at + best] {
                look(place, &mut best);
            }
            place = self.before[place as usize];
        }
        all.sort_unstable_by_key(|&(long, far)| (far, long));
        let mut most = 1;
        all.retain(|&(long, _)| {
            let is_longer = long > most;
            most = most.max(long);
            is_longer
        });
    }
}

/// A piece: how long, and where from. Up to three it is one of the last four places,
/// and behind that how far back less one, plus four.
#[derive(Clone, Copy)]
struct Piece {
    long: usize,
    from: usize,
}
const LETTER: usize = usize::MAX;

/// The cheapest way so far to a place.
#[derive(Clone, Copy)]
struct Step {
    cost: u32,
    piece: Piece,
    state: usize,
    last: [usize; 4],
}
const FAR: Step = Step { cost: u32::MAX, piece: Piece { long: 0, from: 0 }, state: 0, last: [0; 4] };

/// The last four places once a piece was said.
fn moved(mut last: [usize; 4], from: usize) -> [usize; 4] {
    match from {
        LETTER => {}
        0..4 => last[..=from].rotate_right(1),
        _ => {
            last.rotate_right(1);
            last[0] = from - 4;
        }
    }
    last
}
fn kind(piece: Piece) -> usize {
    match piece {
        Piece { from: LETTER, .. } => after::LETTER,
        Piece { long: 1, .. } => after::ONE,
        Piece { from: 0..4, .. } => after::OLD,
        _ => after::NEW,
    }
}

struct Packer<'a> {
    bytes: &'a [u8],
    bits: Bits,
    models: Box<Models>,
    state: usize,
    last: [usize; 4],
}
impl Packer<'_> {
    fn say(&mut self, at: usize, piece: Piece) {
        let (m, bits, state) = (&mut *self.models, &mut self.bits, self.state);
        bits.say(&mut m.is_repeat[state], piece.from != LETTER);
        match piece.from {
            LETTER => {
                let models = &mut m.letters[letters_of(if at == 0 { 0 } else { self.bytes[at - 1] })];
                let instead = (state >= begins::REPEATED).then(|| self.bytes[at - self.last[0] - 1]);
                let (letter, mut n, mut differs) = (self.bytes[at], 1usize, instead.is_none());
                for shift in (0..8).rev() {
                    let bit = usize::from(letter >> shift & 1);
                    let of = match instead {
                        Some(other) if !differs => {
                            let expected = usize::from(other >> shift & 1);
                            differs = expected != bit;
                            n + (1 + expected) * 256
                        }
                        _ => n,
                    };
                    bits.say(&mut models[of], bit != 0);
                    n = n << 1 | bit;
                }
            }
            old @ 0..4 => {
                bits.say(&mut m.is_old[state], true);
                bits.say(&mut m.is_older[0][state], old > 0);
                if old == 0 {
                    bits.say(&mut m.is_more[state], piece.long > 1);
                } else {
                    bits.say(&mut m.is_older[1][state], old > 1);
                    if old > 1 {
                        bits.say(&mut m.is_older[2][state], old > 2);
                    }
                }
                if piece.long > 1 {
                    bits.say_length(&mut m.old_lengths, piece.long);
                }
            }
            new => {
                bits.say(&mut m.is_old[state], false);
                bits.say_length(&mut m.new_lengths, piece.long);
                let (far, slot) = (new - 4, slot_of(new - 4));
                bits.say_tree(&mut m.slots[(piece.long - 2).min(3)], 6, slot);
                let (count, rest) = (slot as u32 / 2, far - slot_begin(slot));
                if slot >= 14 {
                    bits.say_plain(count - 5, rest >> 4);
                    bits.say_back(&mut m.aligned, 4, rest & 15);
                } else if slot >= 4 {
                    bits.say_back(&mut m.near[slot], count - 1, rest);
                }
            }
        }
        self.last = moved(self.last, piece.from);
        self.state = after::next(state, kind(piece));
    }
}

pub fn pack(whole: &[u8]) -> Vec<u8> {
    let mut to = u32::try_from(whole.len()).expect("a program under 4 GiB").to_le_bytes().to_vec();
    let mut bytes = whole.to_vec();
    super::packed::calls(&mut bytes, true);
    let bytes = &bytes[..];
    let (costs, mut seen, mut found) = (Costs::new(), Seen::new(bytes.len()), Vec::new());
    let bits = Bits { to: Vec::new(), low: 0, range: u32::MAX, held: 0, more: 0 };
    let mut packer = Packer { bytes, bits, models: Box::new(Models::new()), state: 0, last: [0; 4] };
    let mut steps = vec![FAR; PART + 1];
    let mut begin = 0;
    while begin < bytes.len() {
        let end = (bytes.len() - begin).min(PART);
        steps.fill(FAR);
        steps[0] = Step { cost: 0, state: packer.state, last: packer.last, ..FAR };
        let table = Table::new(&costs, &packer.models);
        let m = &*packer.models;
        // One that is long enough ends the part, and is said as it is.
        let (mut stop, mut long) = (end, None);
        for n in 0..end {
            let at = begin + n;
            if n > 0 {
                // It is known by now where the cheapest way here comes from.
                let piece = steps[n].piece;
                let from = steps[n - piece.long];
                (steps[n].state, steps[n].last) = (after::next(from.state, kind(piece)), moved(from.last, piece.from));
            }
            let Step { cost, state, last, .. } = steps[n];
            seen.repeats(bytes, at, &mut found);
            let old = last.map(|far| if far < at { same(bytes, at - far - 1, at) } else { 0 });
            let best = (0..4).max_by_key(|&n| (old[n], 3 - n)).unwrap();
            if old[best] >= ENOUGH {
                (stop, long) = (n, Some(Piece { long: old[best], from: best }));
                break;
            }
            if let Some(&(count, far)) = found.last()
                && count >= ENOUGH
            {
                (stop, long) = (n, Some(Piece { long: count, from: far + 4 }));
                break;
            }
            let mut offer = |to: usize, cost: u32, piece: Piece| {
                if let Some(step) = steps[..=end].get_mut(to)
                    && cost < step.cost
                {
                    (step.cost, step.piece) = (cost, piece);
                }
            };
            let models = &m.letters[letters_of(if at == 0 { 0 } else { bytes[at - 1] })];
            let instead = (state >= begins::REPEATED).then(|| bytes[at - last[0] - 1]);
            offer(n + 1, cost + costs.bit(m.is_repeat[state], false) + costs.letter(models, bytes[at], instead), Piece { long: 1, from: LETTER });
            let repeat = cost + costs.bit(m.is_repeat[state], true);
            let again = repeat + costs.bit(m.is_old[state], true);
            let first = again + costs.bit(m.is_older[0][state], false);
            if old[0] > 0 {
                offer(n + 1, first + costs.bit(m.is_more[state], false), Piece { long: 1, from: 0 });
            }
            for (from, &count) in old.iter().enumerate() {
                let cost = match from {
                    0 => first + costs.bit(m.is_more[state], true),
                    _ => again + costs.bit(m.is_older[0][state], true) + costs.bit(m.is_older[1][state], from > 1) + if from > 1 { costs.bit(m.is_older[2][state], from > 2) } else { 0 },
                };
                for long in 2..=count {
                    offer(n + long, cost + table.lengths[1][long], Piece { long, from });
                }
            }
            let new = repeat + costs.bit(m.is_old[state], false);
            let mut from = 2;
            for &(count, far) in &found {
                for long in from..=count {
                    offer(n + long, new + table.lengths[0][long] + table.place(long, far), Piece { long, from: far + 4 });
                }
                from = count + 1;
            }
        }
        let (mut way, mut n) = (Vec::new(), stop);
        while n > 0 {
            way.push(steps[n].piece);
            n -= steps[n].piece.long;
        }
        way.reverse();
        way.extend(long);
        let mut at = begin;
        for piece in way {
            packer.say(at, piece);
            at += piece.long;
        }
        // What a long one goes over is seen too.
        for passed in begin + stop + 1..at.max(begin + stop + 1) {
            if passed < bytes.len() {
                seen.repeats(bytes, passed, &mut found);
            }
        }
        begin = at;
    }
    (0..5).for_each(|_| packer.bits.out());
    // The first byte is always 0.
    to.extend(&packer.bits.to[1..]);
    to
}
