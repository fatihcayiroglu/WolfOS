//! What is used of the machine over time, and the list of programs that can
//! be put in order, looked through and ended (ADR-0624): two of WolfMonitor's
//! pages. Everything here was counted by the kernel; what nothing counts is
//! not drawn. Pure: the desk gives the numbers and draws the text.

use wolfos_model::paint::Painter;
use wolfos_model::theme::Style;
use wolfos_model::unicode_text;

/// Seconds that are kept.
pub const KEPT: usize = 60;
/// Clock ticks from one point of a graph to the next.
const STEP: u64 = 100;
pub const CORES: usize = 16;

/// What was counted by now. Each only grows, but memory.
#[derive(Clone, Copy, Default)]
pub struct Counts {
    pub clock: u64,
    /// Ticks each processor ran programs.
    pub busy: [Option<u64>; CORES],
    /// Memory in use and there is, in MiB.
    pub memory: (u64, u64),
    /// Bytes from the network and to it, with a device.
    pub network: Option<(u64, u64)>,
    /// Bytes read from the disk and written, with one.
    pub disk: Option<(u64, u64)>,
}

/// The last minute.
pub struct Usage {
    before: Option<Counts>,
    pub now: Counts,
    /// A share of 100 for each processor, and of all memory.
    cores: [[u8; KEPT]; CORES],
    memory: [u8; KEPT],
    /// KiB a second, both ways together.
    network: [u32; KEPT],
    disk: [u32; KEPT],
    count: usize,
    /// Bytes in the last second.
    pub network_rate: (u64, u64),
    pub disk_rate: (u64, u64),
}

impl Usage {
    pub const fn new() -> Self {
        const NONE: Counts = Counts { clock: 0, busy: [None; CORES], memory: (0, 0), network: None, disk: None };
        Self {
            before: None, now: NONE, cores: [[0; KEPT]; CORES], memory: [0; KEPT], network: [0; KEPT], disk: [0; KEPT],
            count: 0, network_rate: (0, 0), disk_rate: (0, 0),
        }
    }

    /// Whether a second has passed since the last counts.
    pub fn due(&self, clock: u64) -> bool {
        self.before.is_none_or(|before| clock.saturating_sub(before.clock) >= STEP)
    }

    /// What was counted by now; nothing but the first of a second counts.
    pub fn take(&mut self, now: Counts) {
        if !self.due(now.clock) {
            return;
        }
        self.now = now;
        let Some(before) = self.before.replace(now) else { return };
        let window = now.clock - before.clock;
        // Gone over, not kept in a ring: it is once a second.
        self.cores.iter_mut().for_each(|core| core.copy_within(1.., 0));
        self.memory.copy_within(1.., 0);
        self.network.copy_within(1.., 0);
        self.disk.copy_within(1.., 0);
        const LAST: usize = KEPT - 1;
        for (core, (now, before)) in self.cores.iter_mut().zip(now.busy.into_iter().zip(before.busy)) {
            // One that only now runs programs did not before.
            core[LAST] = now.map_or(0, |now| (now.saturating_sub(before.unwrap_or(now)) * 100 / window).min(100) as u8);
        }
        self.memory[LAST] = (now.memory.0 * 100).checked_div(now.memory.1).unwrap_or(0).min(100) as u8;
        let rate = |now: Option<(u64, u64)>, before: Option<(u64, u64)>| match (now, before) {
            (Some(now), Some(before)) => (now.0.saturating_sub(before.0) * STEP / window, now.1.saturating_sub(before.1) * STEP / window),
            _ => (0, 0),
        };
        (self.network_rate, self.disk_rate) = (rate(now.network, before.network), rate(now.disk, before.disk));
        let kib = |(one, other): (u64, u64)| u32::try_from((one + other).div_ceil(1024)).unwrap_or(u32::MAX);
        (self.network[LAST], self.disk[LAST]) = (kib(self.network_rate), kib(self.disk_rate));
        self.count = (self.count + 1).min(KEPT);
    }

    /// How many processors run programs, and the mean of their shares.
    pub fn processors(&self) -> (usize, u8) {
        let running = self.now.busy.iter().zip(&self.cores).filter(|(busy, _)| busy.is_some());
        let (count, sum) = running.fold((0, 0), |(count, sum), (_, core)| (count + 1, sum + usize::from(core[KEPT - 1])));
        (count, (sum / count.max(1)) as u8)
    }

    /// Draw the last minute of every processor beside and below each other.
    pub fn paint_cores(&self, (x, y, width, height): (i32, i32, u32, u32), style: Style, painter: &mut Painter<'_, '_>) {
        let count = self.processors().0;
        let across = match count { 0 => return, 1..=4 => count, 5..=8 => 4, _ => 8 };
        let down = count.div_ceil(across) as u32;
        let (wide, high) = ((width + GAP) / across as u32 - GAP, (height + GAP) / down - GAP);
        for (n, (_, core)) in self.now.busy.iter().zip(&self.cores).filter(|(busy, _)| busy.is_some()).enumerate() {
            let (col, row) = ((n % across) as u32, (n / across) as u32);
            let at = (x + (col * (wide + GAP)) as i32, y + (row * (high + GAP)) as i32, wide, high);
            graph(&|n| u32::from(core[n]), self.count, 100, at, style, painter);
        }
    }

    pub fn paint_memory(&self, at: (i32, i32, u32, u32), style: Style, painter: &mut Painter<'_, '_>) {
        graph(&|n| u32::from(self.memory[n]), self.count, 100, at, style, painter);
    }

    pub fn paint_network(&self, at: (i32, i32, u32, u32), style: Style, painter: &mut Painter<'_, '_>) {
        if self.now.network.is_some() {
            graph(&|n| self.network[n], self.count, most(&self.network), at, style, painter);
        }
    }

    pub fn paint_disk(&self, at: (i32, i32, u32, u32), style: Style, painter: &mut Painter<'_, '_>) {
        if self.now.disk.is_some() {
            graph(&|n| self.disk[n], self.count, most(&self.disk), at, style, painter);
        }
    }
}

/// Units between two graphs.
const GAP: u32 = 4;

/// What the top of a graph without an end stands for.
fn most(values: &[u32]) -> u32 {
    values.iter().copied().max().unwrap_or(0).max(16)
}

/// The last `count` of `KEPT` values, the newest at the right.
fn graph(value: &dyn Fn(usize) -> u32, count: usize, top: u32, (x, y, width, height): (i32, i32, u32, u32), style: Style, painter: &mut Painter<'_, '_>) {
    let t = style.tokens();
    let corner = style.inner().min(4);
    painter.round(x, y, width, height, corner, t.sunk);
    let (wide, high) = (width.saturating_sub(2), height.saturating_sub(4));
    let under = style.tinted(t.sunk, 70);
    let column = |n: usize| x + 1 + (n as u32 * wide / KEPT as u32) as i32;
    for n in KEPT - count..KEPT {
        let share = (u64::from(value(n).min(top)) * u64::from(high) / u64::from(top.max(1))) as u32;
        let (from, to) = (column(n), column(n + 1));
        let line = y + (height - 2 - share) as i32;
        painter.fill(from, line, (to - from) as u32, share + 1, under);
        painter.fill(from, line - 1, (to - from) as u32, 2, style.accent());
    }
    painter.round_edge(x, y, width, height, corner, t.line);
}

/// How the programs are in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// In the order they were started in.
    Pid,
    Name,
    /// The one that uses the most first.
    Cpu,
    Memory,
}

/// A program in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub pid: u64,
    pub name: [u8; NAME],
    pub len: u8,
    pub percent: u8,
    pub kib: u64,
    pub ended: bool,
    /// More of the processors than usual, or less: above or below 0.
    pub share: i8,
}

/// The most bytes of a name, and the most programs.
pub const NAME: usize = 24;
pub const MOST: usize = 32;
const QUERY: usize = 16;

impl Row {
    pub const NONE: Self = Self { pid: 0, name: [0; NAME], len: 0, percent: 0, kib: 0, ended: false, share: 0 };

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.len)]).unwrap_or("")
    }

    pub fn set_name(&mut self, name: &str) {
        let len = (0..=name.len().min(NAME)).rev().find(|&len| name.is_char_boundary(len)).unwrap_or(0);
        self.name[..len].copy_from_slice(&name.as_bytes()[..len]);
        self.len = len as u8;
    }
}

/// What a key asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    None,
    Changed,
    End(u64),
    /// Give the program one step more of the processors, or less.
    Share(u64, bool),
}

/// The programs, as the page shows them.
pub struct List {
    rows: [Row; MOST],
    count: usize,
    pub sort: Sort,
    query: [u8; QUERY],
    typed: usize,
    /// The program that is chosen, which stays so wherever it goes.
    chosen: u64,
    /// The one that is ended when that is asked for once more.
    pub ending: Option<u64>,
}

const UP: u16 = 0x52;
const DOWN: u16 = 0x51;
const DELETE: u16 = 0x4c;
const ESCAPE: u16 = 0x29;
const BACKSPACE: u16 = 0x2a;

impl List {
    pub const fn new() -> Self {
        Self { rows: [Row::NONE; MOST], count: 0, sort: Sort::Cpu, query: [0; QUERY], typed: 0, chosen: 0, ending: None }
    }

    pub fn query(&self) -> &str {
        core::str::from_utf8(&self.query[..self.typed]).unwrap_or("")
    }

    /// Those there are now, as `each` gives them.
    pub fn set(&mut self, each: &mut dyn FnMut(&mut dyn FnMut(Row))) {
        let mut count = 0;
        let (rows, query) = (&mut self.rows, core::str::from_utf8(&self.query[..self.typed]).unwrap_or(""));
        each(&mut |row| {
            if let Some(place) = rows.get_mut(count).filter(|_| unicode_text::contains(row.name(), query)) {
                *place = row;
                count += 1;
            }
        });
        self.count = count;
        let sort = self.sort;
        self.rows[..count].sort_unstable_by(|a, b| {
            let first = match sort {
                Sort::Pid => core::cmp::Ordering::Equal,
                Sort::Name => a.name().cmp(b.name()),
                Sort::Cpu => b.percent.cmp(&a.percent),
                Sort::Memory => b.kib.cmp(&a.kib),
            };
            first.then(a.pid.cmp(&b.pid))
        });
        if self.at().is_none() {
            self.chosen = self.rows().first().map_or(0, |row| row.pid);
        }
        self.ending = self.ending.filter(|&pid| self.rows().iter().any(|row| row.pid == pid && !row.ended));
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows[..self.count]
    }

    /// Where the chosen one is.
    pub fn at(&self) -> Option<usize> {
        self.rows().iter().position(|row| row.pid == self.chosen)
    }

    /// Choose the one at `at`; what was asked about another is dropped.
    pub fn choose(&mut self, at: usize) {
        if let Some(row) = self.rows().get(at) {
            (self.chosen, self.ending) = (row.pid, None);
        }
    }

    /// The first row of `room` that shows, so that the chosen one does.
    pub fn first(&self, room: usize) -> usize {
        (self.at().unwrap_or(0) + 1).saturating_sub(room)
    }

    /// A key, and what it writes.
    pub fn key(&mut self, usage: u16, typed: &[u8]) -> Ask {
        match usage {
            UP => self.choose(self.at().unwrap_or(0).saturating_sub(1)),
            DOWN => self.choose((self.at().unwrap_or(0) + 1).min(self.count.saturating_sub(1))),
            DELETE => {
                let Some(row) = self.at().map(|at| self.rows[at]).filter(|row| !row.ended) else { return Ask::None };
                if self.ending.take() == Some(row.pid) {
                    return Ask::End(row.pid);
                }
                self.ending = Some(row.pid);
            }
            ESCAPE if self.ending.is_some() => self.ending = None,
            ESCAPE if self.typed > 0 => self.typed = 0,
            BACKSPACE if self.typed > 0 => self.typed = self.query().char_indices().last().map_or(0, |(at, _)| at),
            _ => match core::str::from_utf8(typed) {
                Ok(step @ ("+" | "-")) if self.typed == 0 => {
                    let Some(row) = self.at().map(|at| self.rows[at]).filter(|row| !row.ended) else { return Ask::None };
                    return Ask::Share(row.pid, step == "+");
                }
                Ok(" ") if self.typed == 0 => {
                    self.sort = match self.sort {
                        Sort::Cpu => Sort::Memory,
                        Sort::Memory => Sort::Name,
                        Sort::Name => Sort::Pid,
                        Sort::Pid => Sort::Cpu,
                    }
                }
                Ok(text) if !text.is_empty() && !text.chars().any(char::is_control) && self.typed + text.len() <= QUERY => {
                    self.query[self.typed..self.typed + text.len()].copy_from_slice(text.as_bytes());
                    (self.typed, self.ending) = (self.typed + text.len(), None);
                }
                _ => return Ask::None,
            },
        }
        Ask::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(clock: u64, busy: &[u64], bytes: u64) -> Counts {
        let mut now = Counts { clock, memory: (clock, 1000), network: Some((bytes, bytes / 2)), disk: None, ..Counts::default() };
        now.busy.iter_mut().zip(busy).for_each(|(to, from)| *to = Some(*from));
        now
    }

    #[test]
    fn shares_and_rates_are_what_was_counted() {
        let mut usage = Usage::new();
        usage.take(counts(500, &[50, 0], 1 << 20));
        assert_eq!((usage.count, usage.processors()), (0, (2, 0)), "one count says nothing yet");
        // Less than a second later is not a new one.
        usage.take(counts(550, &[100, 50], 2 << 20));
        assert_eq!(usage.count, 0);
        usage.take(counts(600, &[100, 100], (1 << 20) + 4096));
        assert_eq!((usage.cores[0][KEPT - 1], usage.cores[1][KEPT - 1], usage.processors()), (50, 100, (2, 75)));
        assert_eq!((usage.memory[KEPT - 1], usage.network_rate, usage.disk_rate), (60, (4096, 2048), (0, 0)));
        assert_eq!(usage.network[KEPT - 1], 6);
        // Two seconds late: still bytes a second. A processor that begins
        // now has no share of before.
        usage.take(counts(800, &[100, 100, 900], (1 << 20) + 4096 + 8192));
        assert_eq!((usage.network_rate, usage.processors()), ((4096, 2048), (3, 0)));
        assert_eq!((usage.cores[1][KEPT - 2], usage.count), (100, 2));
        for n in 0..200 {
            usage.take(counts(900 + n * 100, &[n], 0));
        }
        assert_eq!((usage.count, usage.processors()), (KEPT, (1, 1)));
        // A counter that began again is not a flood.
        assert_eq!(usage.network_rate, (0, 0));
    }

    fn row(pid: u64, name: &str, percent: u8, kib: u64) -> Row {
        let mut row = Row { pid, percent, kib, ..Row::NONE };
        row.set_name(name);
        row
    }

    #[test]
    fn programs_are_sorted_found_and_ended_when_asked_twice() {
        let mut list = List::new();
        let all = [row(3, "view", 5, 900), row(4, "calc", 80, 100), row(7, "media", 5, 4000), row(9, "ended", 0, 1)];
        let set = |list: &mut List| list.set(&mut |each| all.iter().for_each(|&row| each(row)));
        let pids = |list: &List| list.rows().iter().map(|row| row.pid).collect::<Vec<_>>();
        set(&mut list);
        assert_eq!((pids(&list), list.at()), (vec![4, 3, 7, 9], Some(0)));
        for (sort, want) in [(Sort::Memory, vec![7, 3, 4, 9]), (Sort::Name, vec![4, 9, 7, 3]), (Sort::Pid, vec![3, 4, 7, 9])] {
            assert_eq!(list.key(0x2c, b" "), Ask::Changed);
            set(&mut list);
            assert_eq!((list.sort, pids(&list)), (sort, want));
            assert_eq!(list.rows()[list.at().unwrap()].pid, 4, "the same one is chosen");
        }
        // More or less of the processors, unless a name is being looked for.
        assert_eq!((list.key(0x2e, b"+"), list.key(0x2d, b"-")), (Ask::Share(4, true), Ask::Share(4, false)));
        // Not without a second time, nor another one than was asked about.
        assert_eq!((list.key(DELETE, b""), list.ending), (Ask::Changed, Some(4)));
        list.key(DOWN, b"");
        assert_eq!((list.ending, list.key(DELETE, b""), list.key(DELETE, b"")), (None, Ask::Changed, Ask::End(7)));
        list.key(DELETE, b"");
        assert_eq!((list.key(ESCAPE, b""), list.ending), (Ask::Changed, None));
        // One that is gone by then is not asked about any more.
        list.key(DELETE, b"");
        list.set(&mut |each| each(all[0]));
        assert_eq!((list.ending, list.at()), (None, Some(0)));
        for b in b"me" { assert_eq!(list.key(4, &[*b]), Ask::Changed); }
        set(&mut list);
        assert_eq!((pids(&list), list.query()), (vec![7], "me"));
        list.key(BACKSPACE, b"\x7f");
        assert_eq!((list.query().len(), list.key(ESCAPE, b""), list.query().len(), list.key(ESCAPE, b"")), (1, Ask::Changed, 0, Ask::None));
        for _ in 0..40 { list.key(4, b"a"); }
        set(&mut list);
        assert!(list.rows().is_empty() && list.key(DELETE, b"") == Ask::None && list.query().len() == QUERY);
        // More than there is room for.
        list.typed = 0;
        list.set(&mut |each| (1..100).for_each(|pid| each(row(pid, "many", 0, 0))));
        assert_eq!(list.rows().len(), MOST);
        for _ in 0..99 { list.key(DOWN, b""); }
        assert_eq!((list.at(), list.first(14)), (Some(MOST - 1), MOST - 14));
    }
}
