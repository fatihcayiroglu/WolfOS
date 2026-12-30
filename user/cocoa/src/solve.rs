//! Where views go by what is said about them: sums that have to be, or should
//! be, equal, at least or at most something. What matters more is never given up
//! for what matters less.
//!
//! It is the simplex method in the form of Badros, Borning and Stuckey
//! ("Cassowary"), only without taking anything away again: a layout is solved
//! anew when something changes.

use alloc::{collections::BTreeMap, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Is {
    Less,
    Equal,
    More,
}
/// What has to be, no matter what.
pub const MUST: u16 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Name {
    /// One of those that are asked for: it may be anything.
    Asked(u32),
    /// These are never below 0.
    Slack(u32),
    Error(u32),
    /// Always 0.
    Nothing(u32),
}
impl Name {
    const fn may_move(self) -> bool {
        matches!(self, Self::Slack(_) | Self::Error(_))
    }
}

#[derive(Clone, Debug, Default)]
struct Row {
    sum: f64,
    /// In the order of their names.
    parts: Vec<(Name, f64)>,
}
fn is_none(n: f64) -> bool {
    n.abs() < 1e-8
}
impl Row {
    fn part(&self, name: Name) -> Option<f64> {
        self.parts.binary_search_by_key(&name, |part| part.0).ok().map(|at| self.parts[at].1)
    }
    fn take(&mut self, name: Name) -> Option<f64> {
        self.parts.binary_search_by_key(&name, |part| part.0).ok().map(|at| self.parts.remove(at).1)
    }
    fn add(&mut self, name: Name, by: f64) {
        match self.parts.binary_search_by_key(&name, |part| part.0) {
            Ok(at) => {
                self.parts[at].1 += by;
                if is_none(self.parts[at].1) {
                    self.parts.remove(at);
                }
            }
            Err(at) if !is_none(by) => self.parts.insert(at, (name, by)),
            Err(_) => {}
        }
    }
    fn add_row(&mut self, other: &Self, by: f64) {
        self.sum += other.sum * by;
        if other.parts.len() * 8 < self.parts.len() {
            other.parts.iter().for_each(|&(name, part)| self.add(name, part * by));
            return;
        }
        let mut all = Vec::with_capacity(self.parts.len() + other.parts.len());
        let (mut own, mut new) = (self.parts.iter().copied().peekable(), other.parts.iter().map(|&(name, part)| (name, part * by)).peekable());
        loop {
            let next = match (own.peek(), new.peek()) {
                (Some(a), Some(b)) if a.0 == b.0 => {
                    let both = (a.0, a.1 + b.1);
                    (own.next(), new.next());
                    both
                }
                (Some(a), Some(b)) if b.0 < a.0 => {
                    let one = *b;
                    new.next();
                    one
                }
                (Some(a), _) => {
                    let one = *a;
                    own.next();
                    one
                }
                (None, Some(b)) => {
                    let one = *b;
                    new.next();
                    one
                }
                (None, None) => break,
            };
            if !is_none(next.1) {
                all.push(next);
            }
        }
        self.parts = all;
    }
    /// From "0 = this" to "`name` = the rest", in which it is no more.
    fn solve_for(&mut self, name: Name) {
        let Some(part) = self.take(name) else { return };
        let by = -1. / part;
        self.sum *= by;
        self.parts.iter_mut().for_each(|part| part.1 *= by);
    }
    fn put_in(&mut self, name: Name, what: &Self) {
        if let Some(part) = self.take(name) {
            self.add_row(what, part);
        }
    }
}

/// How many asked for, each with its factor, and a sum with them.
pub type Sum<'a> = &'a [(u32, f64)];

#[derive(Debug, Default)]
pub struct Solver {
    rows: BTreeMap<Name, Row>,
    /// How much is missing of what is wanted, for each that matters another
    /// amount, the most first.
    missing: BTreeMap<core::cmp::Reverse<u16>, Row>,
    count: u32,
}

impl Solver {
    pub fn new() -> Self {
        Self::default()
    }
    fn next(&mut self) -> u32 {
        self.count += 1;
        self.count
    }
    /// The parts and `plus` together have to be less than, equal to or more than
    /// nothing. False if that can not be with what already has to be, and then
    /// nothing changes.
    pub fn add(&mut self, parts: Sum, plus: f64, is: Is, matters: u16) -> bool {
        if !plus.is_finite() || parts.iter().any(|part| !part.1.is_finite()) {
            return false;
        }
        let mut row = Row { sum: plus, ..Row::default() };
        for &(asked, by) in parts {
            let name = Name::Asked(asked);
            match self.rows.get(&name) {
                Some(known) => row.add_row(known, by),
                None => row.add(name, by),
            }
        }
        let must = matters >= MUST;
        let mut ways = Vec::new();
        let mut errors = Vec::new();
        if is == Is::Equal {
            if must {
                ways.push((Name::Nothing(self.next()), 1.));
            } else {
                for by in [-1., 1.] {
                    errors.push((Name::Error(self.next()), by));
                }
            }
        } else {
            let by = if is == Is::Less { 1. } else { -1. };
            ways.push((Name::Slack(self.next()), by));
            if !must {
                errors.push((Name::Error(self.next()), -by));
            }
        }
        for &(name, by) in ways.iter().chain(&errors) {
            row.add(name, by);
        }
        for &(name, _) in &errors {
            self.missing.entry(core::cmp::Reverse(matters)).or_default().add(name, 1.);
        }
        if row.sum < 0. {
            row.sum = -row.sum;
            row.parts.iter_mut().for_each(|part| part.1 = -part.1);
        }
        // Whose row it can be: one that may be anything, or a new one of its own
        // that is not below 0 then.
        let whose = row.parts.iter().map(|part| part.0).find(|name| matches!(name, Name::Asked(_)));
        let whose = whose.or_else(|| ways.iter().chain(&errors).map(|way| way.0).find(|name| name.may_move() && row.part(*name).is_some_and(|part| part < 0.)));
        let fits = match whose {
            Some(name) => {
                self.put(name, row);
                true
            }
            None if row.parts.iter().all(|(name, _)| matches!(name, Name::Nothing(_))) => {
                // Nothing new is said, or something that can not be.
                return is_none(row.sum);
            }
            None => self.add_by_force(row),
        };
        self.least();
        fits
    }
    fn put(&mut self, name: Name, mut row: Row) {
        row.solve_for(name);
        for known in self.rows.values_mut().chain(self.missing.values_mut()) {
            known.put_in(name, &row);
        }
        self.rows.insert(name, row);
    }
    /// With one more that says how much is missing, which has to become 0. If it
    /// can't, only its own row has anything of what was to be added: the others are
    /// solved for other names then, but say what they did.
    fn add_by_force(&mut self, row: Row) -> bool {
        let more = Name::Slack(self.next());
        let mut missing = [row.clone()];
        self.rows.insert(more, row);
        while let Some(name) = enters(&missing) {
            if !self.turn(name, &mut missing) {
                break;
            }
        }
        let fits = is_none(missing[0].sum);
        if !fits {
            self.rows.remove(&more);
        } else if let Some(row) = self.rows.remove(&more)
            && let Some(name) = row.parts.iter().map(|part| part.0).find(|name| name.may_move())
        {
            let mut row = row;
            row.add(more, -1.);
            self.put(name, row);
        }
        for row in self.rows.values_mut().chain(self.missing.values_mut()) {
            row.take(more);
        }
        fits
    }
    /// Make as little missing as can be.
    fn least(&mut self) {
        let mut missing: Vec<Row> = core::mem::take(&mut self.missing).into_iter().map(|(matters, row)| {
            self.missing.insert(matters, Row::default());
            row
        }).collect();
        while let Some(name) = enters(&missing) {
            if !self.turn(name, &mut missing) {
                break;
            }
        }
        for (place, row) in self.missing.values_mut().zip(missing) {
            *place = row;
        }
    }
    /// `name` gets a row, in place of the one that would first be below 0.
    fn turn(&mut self, name: Name, missing: &mut [Row]) -> bool {
        let mut first: Option<(f64, Name)> = None;
        for (&own, row) in &self.rows {
            if own.may_move()
                && let Some(part) = row.part(name).filter(|&part| part < 0.)
            {
                let far = -row.sum / part;
                if first.is_none_or(|known| far < known.0) {
                    first = Some((far, own));
                }
            }
        }
        let Some((mut row, leaves)) = first.and_then(|(_, own)| self.rows.remove(&own).zip(Some(own))) else { return false };
        row.add(leaves, -1.);
        row.solve_for(name);
        for known in self.rows.values_mut().chain(self.missing.values_mut()).chain(missing) {
            known.put_in(name, &row);
        }
        self.rows.insert(name, row);
        true
    }
    pub fn value(&self, asked: u32) -> f64 {
        self.rows.get(&Name::Asked(asked)).map_or(0., |row| row.sum)
    }
}

/// One thing that is said: what `Solver::add` takes.
#[derive(Clone, Debug)]
pub struct Said {
    pub parts: Vec<(u32, f64)>,
    pub plus: f64,
    pub is: Is,
    pub matters: u16,
}
/// The numbers from 0 to `count` for which all of this is so, as far as it can be.
///
/// Those that have nothing to do with each other are solved apart: what goes across
/// has nothing to do with what goes up. What matters most is said first; then
/// little of what was found has to be found again.
pub fn solve(count: usize, all: &[Said]) -> Vec<f64> {
    let mut group: Vec<usize> = (0..count).collect();
    fn first(group: &mut [usize], mut n: usize) -> usize {
        while group[n] != n {
            group[n] = group[group[n]];
            n = group[n];
        }
        n
    }
    for one in all {
        for pair in one.parts.windows(2) {
            let (a, b) = (first(&mut group, pair[0].0 as usize), first(&mut group, pair[1].0 as usize));
            group[a.max(b)] = a.min(b);
        }
    }
    let mut parts: BTreeMap<usize, Vec<&Said>> = BTreeMap::new();
    for one in all.iter().filter(|one| !one.parts.is_empty()) {
        parts.entry(first(&mut group, one.parts[0].0 as usize)).or_default().push(one);
    }
    let mut values = alloc::vec![0.; count];
    for (of, mut said) in parts {
        said.sort_by_key(|one| (core::cmp::Reverse(one.matters), one.is != Is::Equal));
        let mut solver = Solver::new();
        for one in said {
            solver.add(&one.parts, one.plus, one.is, one.matters);
        }
        for (n, value) in values.iter_mut().enumerate() {
            if first(&mut group, n) == of {
                *value = solver.value(n as u32);
            }
        }
    }
    values
}

/// The first that makes less missing if it grows: less of what matters most,
/// where that is the same for it, of the next. Always the first by its name, so
/// that it does not go around in circles.
fn enters(missing: &[Row]) -> Option<Name> {
    let mut found: Option<Name> = None;
    for (n, row) in missing.iter().enumerate() {
        for &(name, part) in &row.parts {
            if part < -1e-8 && name.may_move() && found.is_none_or(|known| name < known) && !missing[..n].iter().any(|before| before.part(name).is_some()) {
                found = Some(name);
            }
        }
        // Those further down matter less, whatever they say.
        if found.is_some() {
            return found;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} is not {b}");
    }

    #[test]
    fn a_row_of_views() {
        // Three beside each other in 300, 10 between, all as wide as the first,
        // at least 50.
        let (mut s, x, w) = (Solver::new(), [0, 1, 2], [3, 4, 5]);
        assert!(s.add(&[(x[0], 1.)], -10., Is::Equal, MUST));
        for n in 0..2 {
            assert!(s.add(&[(x[n + 1], 1.), (x[n], -1.), (w[n], -1.)], -10., Is::Equal, MUST));
            assert!(s.add(&[(w[n + 1], 1.), (w[0], -1.)], 0., Is::Equal, MUST));
        }
        assert!(s.add(&[(w[0], 1.)], -50., Is::More, MUST));
        assert!(s.add(&[(x[2], 1.), (w[2], 1.)], -290., Is::Equal, MUST));
        near(s.value(w[1]), 260. / 3.);
        near(s.value(x[2]), 10. + 2. * (260. / 3. + 10.));
        // It can not be narrower, and says so without changing anything.
        assert!(!s.add(&[(w[2], 1.)], -20., Is::Less, MUST));
        near(s.value(w[2]), 260. / 3.);
        assert!(s.add(&[(w[2], 1.)], -20., Is::Less, 999));
        near(s.value(w[2]), 260. / 3.);
    }

    #[test]
    fn what_matters_more_wins() {
        let mut s = Solver::new();
        assert!(s.add(&[(0, 1.)], -100., Is::Equal, 250));
        near(s.value(0), 100.);
        assert!(s.add(&[(0, 1.)], -70., Is::Less, 750));
        near(s.value(0), 70.);
        assert!(s.add(&[(0, 1.)], -90., Is::More, 751));
        near(s.value(0), 90.);
        // Many that matter less do not win together.
        for _ in 0..50 {
            assert!(s.add(&[(0, 1.)], 0., Is::Equal, 249));
        }
        near(s.value(0), 90.);
        assert!(s.add(&[(0, 1.)], -80., Is::Equal, MUST));
        near(s.value(0), 80.);
        assert!(s.add(&[(0, 1.)], -80., Is::Equal, MUST));
        assert!(!s.add(&[(0, 1.)], -81., Is::Equal, MUST));
        assert!(!s.add(&[(0, f64::NAN)], 0., Is::Equal, MUST));
        near(s.value(0), 80.);
        near(s.value(7), 0.);
    }

    #[test]
    fn between_two_that_pull() {
        // A window as small as its content lets it be, with a label that hugs
        // its text and a field that takes the rest.
        let mut s = Solver::new();
        let (label, field, window) = (0, 1, 2);
        assert!(s.add(&[(label, 1.), (field, 1.), (window, -1.)], 30., Is::Equal, MUST));
        for (one, own, hugs) in [(label, 40., 251), (field, 100., 250)] {
            assert!(s.add(&[(one, 1.)], -own, Is::Less, hugs));
            assert!(s.add(&[(one, 1.)], -own, Is::More, 750));
        }
        assert!(s.add(&[(window, 1.)], 0., Is::Equal, 50));
        near(s.value(window), 170.);
        assert!(s.add(&[(window, 1.)], -400., Is::Equal, 500));
        near(s.value(label), 40.);
        near(s.value(field), 330.);
        assert!(s.add(&[(window, 1.)], -100., Is::Equal, 751));
        near(s.value(window), 100.);
        near(s.value(label) + s.value(field), 70.);
    }

    /// A form of many rows: each a label and a field that takes what is left, all
    /// labels as wide as the widest.
    #[test]
    fn a_large_window() {
        const ROWS: u32 = 60;
        let mut all = Vec::new();
        let mut say = |parts: &[(u32, f64)], plus: f64, is, matters| all.push(Said { parts: parts.to_vec(), plus, is, matters });
        // Of all: how wide, how high. Then for each row two of left, top, width, height.
        let of = |row: u32, side: u32, what: u32| 2 + (row * 2 + side) * 4 + what;
        for row in 0..ROWS {
            for side in 0..2 {
                let (own, long) = (|what| of(row, side, what), f64::from(20 + row * 3 % 50));
                for what in [2, 3] {
                    say(&[(own(what), 1.)], 0., Is::More, MUST);
                }
                say(&[(own(2), 1.)], -long, Is::More, 750);
                say(&[(own(2), 1.)], -long, Is::Less, 250);
                say(&[(own(3), 1.)], -20., Is::Equal, 750);
                match row {
                    0 => say(&[(own(1), 1.)], -8., Is::Equal, MUST),
                    _ => say(&[(own(1), 1.), (of(row - 1, side, 1), -1.), (of(row - 1, side, 3), -1.)], -8., Is::Equal, MUST),
                }
            }
            say(&[(of(row, 0, 0), 1.)], -8., Is::Equal, MUST);
            say(&[(of(row, 1, 0), 1.), (of(row, 0, 0), -1.), (of(row, 0, 2), -1.)], -8., Is::Equal, MUST);
            say(&[(0, 1.), (of(row, 1, 0), -1.), (of(row, 1, 2), -1.)], -8., Is::Equal, MUST);
            say(&[(of(row, 0, 2), 1.), (of(0, 0, 2), -1.)], 0., Is::Equal, MUST);
        }
        say(&[(1, 1.), (of(ROWS - 1, 0, 1), -1.), (of(ROWS - 1, 0, 3), -1.)], -8., Is::Equal, MUST);
        say(&[(0, 1.)], -400., Is::Equal, 500);
        say(&[(1, 1.)], 0., Is::Equal, 50);
        let values = solve(of(ROWS, 0, 0) as usize, &all);
        near(values[0], 400.);
        near(values[1], f64::from(ROWS) * 28. + 8.);
        for row in 0..ROWS {
            near(values[of(row, 0, 2) as usize], 69.);
            near(values[of(row, 1, 2) as usize], 400. - 69. - 24.);
            near(values[of(row, 1, 1) as usize], 8. + f64::from(row) * 28.);
        }
    }

    /// Whatever is asked, all that was taken holds.
    #[test]
    fn what_has_to_be_is() {
        let mut seed = 7u64;
        let mut random = |most: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % most
        };
        for _ in 0..300 {
            let mut s = Solver::new();
            let mut taken = Vec::new();
            for _ in 0..30 {
                let parts: Vec<(u32, f64)> = (0..=random(2)).map(|_| (random(8) as u32, [1., -1., 2., 0.5][random(4) as usize])).collect();
                let plus = random(200) as f64 - 100.;
                let is = [Is::Less, Is::Equal, Is::More][random(3) as usize];
                let matters = [MUST, MUST, 750, 250, 1][random(5) as usize];
                let fits = s.add(&parts, plus, is, matters);
                assert!(fits || matters == MUST, "what only should be is always taken");
                if fits && matters == MUST {
                    taken.push((parts, plus, is));
                }
                for (parts, plus, is) in &taken {
                    let sum = plus + parts.iter().map(|&(n, by)| s.value(n) * by).sum::<f64>();
                    let holds = match is {
                        Is::Less => sum < 1e-5,
                        Is::Equal => sum.abs() < 1e-5,
                        Is::More => sum > -1e-5,
                    };
                    assert!(holds, "{parts:?} {plus} {is:?}: {sum}");
                }
            }
        }
    }
}
