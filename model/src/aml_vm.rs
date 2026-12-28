//! An interpreter for the firmware's own programs, ACPI Machine Language
//! (ADR-0478). A machine tells of its battery, its lid and its temperatures
//! only through them.
//!
//! The tables are read into a tree of names, then methods are run by name.
//! Nothing here touches hardware: what a method reads and writes goes to a
//! [`Host`], which decides whether it may. Every run is bounded in steps,
//! depth, memory and time, and whatever a table says, the worst that comes
//! of it is an [`Error`].
//!
//! Memory is three fixed arrays: names, bytes, and cells of packages. What a
//! name holds for good grows from the front of the last two, what a run needs
//! on its way from the back, and all of that is free again with the next run.
//!
//! Not here: loading further tables from a method, SMBus and other serial
//! regions, and the lock shared with the firmware.

use core::cmp::Ordering;

/// Why a table or a method went no further.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The code ends in the middle of something.
    Truncated,
    /// An opcode nobody knows, or one not supported.
    Opcode(u16),
    NotFound,
    /// A value of a kind the operation has no use for.
    Kind,
    /// An index or a field outside of what it is in.
    Range,
    DivideByZero,
    Exists,
    /// No room for more names, bytes or cells.
    Memory,
    /// Too many steps, or waited for too long.
    Endless,
    /// Too deep.
    Depth,
    /// The host does not let the firmware there.
    Denied,
    /// The firmware asked for the machine to be stopped.
    Fatal,
}

pub type Done<T> = Result<T, Error>;

/// Where a region of the firmware's is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Space {
    Memory,
    Io,
    Pci { bus: u8, device: u8, function: u8 },
    /// The embedded controller.
    Controller,
}

/// What the firmware's programs may reach of the machine.
pub trait Host {
    /// 1, 2, 4 or 8 bytes at `at`.
    fn read(&mut self, space: Space, at: u64, bytes: u8) -> Done<u64>;
    fn write(&mut self, space: Space, at: u64, bytes: u8, value: u64) -> Done<()>;
    fn wait(&mut self, microseconds: u64);
    /// Time in units of 100 ns.
    fn clock(&mut self) -> u64;
}

/// A name's place in the tree. The root is 0.
pub type Id = u16;
pub const ROOT: Id = 0;
type Seg = [u8; 4];

/// Bytes, or cells of a package.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Blob {
    at: u32,
    len: u32,
    cap: u32,
}

impl Blob {
    fn range(self) -> core::ops::Range<usize> {
        self.at as usize..(self.at + self.len) as usize
    }
    pub const fn len(self) -> usize {
        self.len as usize
    }
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// What a reference leads to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ref {
    /// A local (0 to 7) or an argument (8 to 14) of a call.
    Slot(u8, u8),
    Node(Id),
    Cell(u32),
    Byte(u32),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Value {
    #[default]
    None,
    Int(u64),
    Str(Blob),
    Buf(Blob),
    Pkg(Blob),
    Ref(Ref),
    /// A name in a package, looked up when it is asked for: it may be one
    /// that a later table brings.
    Path { table: u8, at: u32, scope: Id },
}

#[derive(Clone, Copy, Debug, Default)]
enum Kind {
    #[default]
    Scope,
    Device,
    Processor,
    Thermal,
    Power,
    Event,
    Mutex,
    /// The one method that is the interpreter's own: `_OSI`.
    Osi,
    Name(Value),
    Alias(Id),
    Method { table: u8, args: u8, at: u32, end: u32 },
    Region { space: u8, base: u64, len: u64 },
    /// A region of a table: where it is, is found out when it is first used.
    Later { space: u8, table: u8, at: u32 },
    Field(Field),
    /// Of a buffer: its first byte, then bits from there.
    Part { at: u32, bit: u32, bits: u32, whole: bool },
}

/// A field of a region.
#[derive(Clone, Copy, Debug, Default)]
struct Field {
    /// The region; or the field that holds the index.
    from: Id,
    /// The field to read once the index is set, or 0.
    data: Id,
    /// The field to set first and to what, or 0.
    bank: Id,
    value: u32,
    bit: u32,
    bits: u32,
    /// The access type and the update rule of its field list.
    flags: u8,
}

#[derive(Clone, Copy, Debug, Default)]
struct Node {
    name: Seg,
    parent: Id,
    /// The newest child, and the child that was there before this one.
    child: Id,
    next: Id,
    /// Made by a method, and gone with it.
    passing: bool,
    kind: Kind,
}

const TABLES: usize = 48;
const CALLS: usize = 16;
const SLOTS: usize = 15;
const ARG: usize = 8;
/// Terms inside terms, over all calls.
const DEPTH: u16 = 120;
/// Terms a run may take, reading a table, and microseconds it may wait.
const STEPS: u32 = 400_000;
const TABLE_STEPS: u32 = 4_000_000;
const PATIENCE: u64 = 2_000_000;
const NESTED: u8 = 6;

/// Where the interpreter is.
#[derive(Clone, Copy)]
struct At {
    table: u8,
    /// Which call's locals; 0 is none's.
    call: u8,
    scope: Id,
    at: usize,
    end: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Flow {
    Next,
    Break,
    Continue,
    Return,
}

/// Where a result goes.
#[derive(Clone, Copy)]
enum Target {
    Nowhere,
    To(Ref),
}

/// What reading the tables came to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Loaded {
    pub names: usize,
    /// Definitions left out because of an error in them.
    pub left_out: u32,
    pub first: Option<Error>,
}

/// The names of `'t` tables, up to `NODES` of them, with `BYTES` and `CELLS`
/// for what they hold.
pub struct Vm<'t, const NODES: usize, const BYTES: usize, const CELLS: usize> {
    tables: [Option<&'t [u8]>; TABLES],
    table_count: usize,
    nodes: [Node; NODES],
    node_count: usize,
    bytes: [u8; BYTES],
    /// What is taken for good at the front, and from where it is free no more.
    bytes_low: usize,
    bytes_used: usize,
    cells: [Value; CELLS],
    cells_low: usize,
    cells_used: usize,
    calls: [[Value; SLOTS]; CALLS],
    result: Value,
    /// Integers have 64 bits: the DSDT is of revision 2 or later.
    wide: bool,
    ready: bool,
    depth: u16,
    steps: u32,
    waited: u64,
    /// Names the tables gave, definitions left out, and why the first was;
    /// that means nothing before there is one.
    named: usize,
    left_out: u32,
    first: Error,
    notified: Option<(Id, u8)>,
}

const LOCAL0: u8 = 0x60;
const EXT: u8 = 0x5b;

fn is_name_start(byte: u8) -> bool {
    matches!(byte, b'\\' | b'^' | b'_' | b'A'..=b'Z' | 0x2e | 0x2f)
}

fn hex(byte: u8) -> Option<u64> {
    (byte as char).to_digit(16).map(u64::from)
}

impl<'t, const NODES: usize, const BYTES: usize, const CELLS: usize> Vm<'t, NODES, BYTES, CELLS> {
    /// All zeros, so that it takes no room in a program. `start` comes next.
    pub const EMPTY: Self = Self {
        tables: [None; TABLES],
        table_count: 0,
        nodes: [Node {
            name: [0; 4], parent: 0, child: 0, next: 0, passing: false, kind: Kind::Scope,
        }; NODES],
        node_count: 0,
        bytes: [0; BYTES],
        bytes_low: 0,
        bytes_used: 0,
        cells: [Value::None; CELLS],
        cells_low: 0,
        cells_used: 0,
        calls: [[Value::None; SLOTS]; CALLS],
        result: Value::None,
        wide: false,
        ready: false,
        depth: 0,
        steps: 0,
        waited: 0,
        named: 0,
        left_out: 0,
        first: Error::Truncated,
        notified: None,
    };

    /// A table that was loaded; none of its bytes otherwise.
    fn table(&self, table: u8) -> &'t [u8] {
        self.tables[usize::from(table)].unwrap_or_default()
    }

    // ---- The names every system has -----------------------------------------

    /// Begin with the DSDT, its header left out. `revision` is that header's.
    pub fn start(&mut self, revision: u8) -> Done<()> {
        const { assert!(NODES <= Id::MAX as usize && BYTES < 1 << 30 && CELLS < 1 << 30) };
        self.wide = revision >= 2;
        self.node_count = 1;
        for name in [b"_GPE", b"_PR_", b"_SB_", b"_SI_", b"_TZ_"] {
            self.add(ROOT, *name, Kind::Scope, false)?;
        }
        self.add(ROOT, *b"_GL_", Kind::Mutex, false)?;
        self.add(ROOT, *b"_OSI", Kind::Osi, false)?;
        self.add(ROOT, *b"_REV", Kind::Name(Value::Int(2)), false)?;
        let system = self.new_bytes(b"Microsoft Windows NT", false)?;
        self.add(ROOT, *b"_OS_", Kind::Name(Value::Str(system)), false)?;
        Ok(())
    }

    /// Take in a table's definitions, those of the DSDT first. One with an
    /// error is left out and counted; the others stay.
    pub fn load(&mut self, host: &mut dyn Host, code: &'t [u8]) -> Done<()> {
        if self.table_count == TABLES || code.len() > u32::MAX as usize {
            return Err(Error::Memory);
        }
        let table = self.table_count;
        self.tables[table] = Some(code);
        self.table_count += 1;
        self.begin();
        self.ready = false;
        let done = self.block(host, At { table: table as u8, call: 0, scope: ROOT, at: 0, end: code.len() });
        self.ready = true;
        self.named = self.node_count;
        if let Err(why) = done {
            self.skipped(why);
        }
        Ok(())
    }

    pub const fn loaded(&self) -> Loaded {
        Loaded { names: self.named, left_out: self.left_out, first: if self.left_out == 0 { None } else { Some(self.first) } }
    }

    fn skipped(&mut self, why: Error) {
        if self.left_out == 0 {
            self.first = why;
        }
        self.left_out = self.left_out.saturating_add(1);
    }

    fn begin(&mut self) {
        (self.bytes_used, self.cells_used) = (0, 0);
        (self.depth, self.steps, self.waited) = (0, 0, 0);
        self.result = Value::None;
    }

    // ---- For whoever asks ---------------------------------------------------

    /// Every name there is, in the order they came.
    pub fn ids(&self) -> impl Iterator<Item = Id> + use<NODES, BYTES, CELLS> {
        1..self.node_count as Id
    }

    pub fn name(&self, id: Id) -> [u8; 4] {
        self.nodes[id as usize].name
    }

    pub fn parent(&self, id: Id) -> Id {
        self.nodes[id as usize].parent
    }

    pub fn is_device(&self, id: Id) -> bool {
        matches!(self.nodes[id as usize].kind, Kind::Device)
    }

    pub fn is_thermal_zone(&self, id: Id) -> bool {
        matches!(self.nodes[id as usize].kind, Kind::Thermal)
    }

    /// The child `name` of `of`.
    pub fn child(&self, of: Id, name: &[u8; 4]) -> Option<Id> {
        let mut at = self.nodes[of as usize].child;
        while at != 0 {
            let node = &self.nodes[at as usize];
            if node.name == *name {
                return Some(at);
            }
            at = node.next;
        }
        None
    }

    /// Who was told of something by `Notify` since this was last asked: the
    /// last one of a run.
    pub fn take_notified(&mut self) -> Option<(Id, u8)> {
        self.notified.take()
    }

    /// What `name` of `of` says: a value, or what the method returns. The
    /// answer can be read until the next one is asked for.
    pub fn evaluate(&mut self, host: &mut dyn Host, of: Id, name: &[u8; 4], args: &[u64]) -> Done<Value> {
        let id = self.child(of, name).ok_or(Error::NotFound)?;
        self.begin();
        let mut given = [Value::None; SLOTS - ARG];
        for (slot, &arg) in given.iter_mut().zip(args) {
            *slot = Value::Int(arg);
        }
        let id = self.real(id);
        if let Kind::Method { args: wanted, .. } = self.nodes[id as usize].kind {
            // More or fewer than the method takes would be read as others.
            if usize::from(wanted) != args.len() {
                return Err(Error::Kind);
            }
        }
        let value = self.get(host, id, given);
        value
    }

    /// The same as a number.
    pub fn number(&mut self, host: &mut dyn Host, of: Id, name: &[u8; 4], args: &[u64]) -> Done<u64> {
        let value = self.evaluate(host, of, name, args)?;
        self.integer(host, value)
    }

    /// The bytes of a string or a buffer.
    pub fn text(&self, value: Value) -> Option<&[u8]> {
        match value {
            Value::Str(blob) | Value::Buf(blob) => Some(&self.bytes[blob.range()]),
            _ => None,
        }
    }

    pub fn elements(&self, value: Value) -> Option<usize> {
        if let Value::Pkg(blob) = value { Some(blob.len()) } else { None }
    }

    /// Element `index` of a package, names in it followed to their values.
    pub fn element(&mut self, host: &mut dyn Host, package: Value, index: usize) -> Done<Value> {
        let Value::Pkg(blob) = package else { return Err(Error::Kind) };
        if index >= blob.len() {
            return Err(Error::Range);
        }
        let cell = self.cells[blob.at as usize + index];
        self.follow(host, cell)
    }

    /// The name an element of a package stands for.
    pub fn element_id(&self, package: Value, index: usize) -> Option<Id> {
        let Value::Pkg(blob) = package else { return None };
        match self.cells[blob.range()].get(index)? {
            Value::Ref(Ref::Node(id)) => Some(*id),
            &Value::Path { table, at, scope } => self.find_path(table, at, scope).ok(),
            _ => None,
        }
    }

    /// Whether `_HID` or `_CID` of a device is `id`, such as `PNP0C0A`.
    pub fn is(&mut self, host: &mut dyn Host, device: Id, id: &[u8; 7]) -> bool {
        [b"_HID", b"_CID"].into_iter().any(|name| {
            let Ok(value) = self.evaluate(host, device, name, &[]) else { return false };
            let count = self.elements(value).unwrap_or(0);
            self.says(value, id) || (0..count).any(|index| self.element(host, value, index).is_ok_and(|value| self.says(value, id)))
        })
    }

    fn says(&self, value: Value, id: &[u8; 7]) -> bool {
        match value {
            Value::Int(number) => number == u64::from(eisa_id(id)),
            _ => self.text(value) == Some(id),
        }
    }

    // ---- Memory ---------------------------------------------------------------

    fn room_for_bytes(&mut self, len: usize, passing: bool) -> Done<Blob> {
        // What stays gets room to grow, so that it need not move often.
        let cap = if passing { len } else { len.checked_next_power_of_two().ok_or(Error::Memory)?.max(8) };
        if cap > BYTES - self.bytes_low - self.bytes_used {
            return Err(Error::Memory);
        }
        let at = if passing {
            self.bytes_used += cap;
            BYTES - self.bytes_used
        } else {
            self.bytes_low += cap;
            self.bytes_low - cap
        };
        self.bytes[at..at + cap].fill(0);
        Ok(Blob { at: at as u32, len: len as u32, cap: cap as u32 })
    }

    fn new_bytes(&mut self, from: &[u8], passing: bool) -> Done<Blob> {
        let blob = self.room_for_bytes(from.len(), passing)?;
        self.bytes[blob.range()].copy_from_slice(from);
        Ok(blob)
    }

    fn new_cells(&mut self, len: usize, passing: bool) -> Done<Blob> {
        if len > CELLS - self.cells_low - self.cells_used {
            return Err(Error::Memory);
        }
        let at = if passing {
            self.cells_used += len;
            CELLS - self.cells_used
        } else {
            self.cells_low += len;
            self.cells_low - len
        };
        self.cells[at..at + len].fill(Value::None);
        Ok(Blob { at: at as u32, len: len as u32, cap: len as u32 })
    }

    /// `new` in the place of `old`, which is reused where it is large enough.
    #[inline(never)]
    fn replace(&mut self, old: Value, new: Value, passing: bool, nested: u8) -> Done<Value> {
        if nested > NESTED {
            return Err(Error::Depth);
        }
        let blob = |own: &mut Self, from: Blob| -> Done<Blob> {
            let to = match old {
                Value::Str(old) | Value::Buf(old) if old.cap >= from.len => Blob { len: from.len, ..old },
                _ => own.room_for_bytes(from.len(), passing)?,
            };
            own.bytes.copy_within(from.range(), to.at as usize);
            Ok(to)
        };
        match new {
            Value::Str(from) => Ok(Value::Str(blob(self, from)?)),
            Value::Buf(from) => Ok(Value::Buf(blob(self, from)?)),
            Value::Pkg(from) => {
                let to = match old {
                    Value::Pkg(old) if old.at == from.at => return Ok(new),
                    Value::Pkg(old) if old.cap >= from.len => Blob { len: from.len, ..old },
                    _ => self.new_cells(from.len(), passing)?,
                };
                for index in 0..from.len() {
                    let (old, new) = (self.cells[to.at as usize + index], self.cells[from.at as usize + index]);
                    self.cells[to.at as usize + index] = self.replace(old, new, passing, nested + 1)?;
                }
                Ok(Value::Pkg(to))
            }
            other => Ok(other),
        }
    }

    // ---- Names ------------------------------------------------------------------

    fn add(&mut self, parent: Id, name: Seg, kind: Kind, passing: bool) -> Done<Id> {
        if self.child(parent, &name).is_some() {
            return Err(Error::Exists);
        }
        if self.node_count == NODES {
            return Err(Error::Memory);
        }
        let id = self.node_count;
        let next = self.nodes[parent as usize].child;
        self.nodes[id] = Node { name, parent, child: 0, next, passing, kind };
        self.nodes[parent as usize].child = id as Id;
        self.node_count += 1;
        Ok(id as Id)
    }

    /// Forget the newest names until `count` are left. The newest is always
    /// the first of its parent's children.
    fn drop_names(&mut self, count: usize) {
        while self.node_count > count {
            self.node_count -= 1;
            let node = self.nodes[self.node_count];
            self.nodes[node.parent as usize].child = node.next;
        }
    }

    /// An alias stands for another name.
    fn real(&self, id: Id) -> Id {
        if let Kind::Alias(of) = self.nodes[id as usize].kind { of } else { id }
    }

    /// Read a path at `at`: how far up it starts, its names, and its end.
    fn path(&self, at: &mut At) -> Done<Path> {
        let mut path = Path { root: false, up: 0, count: 0, at: 0 };
        loop {
            match self.peek(at)? {
                b'\\' => path.root = true,
                b'^' => path.up += 1,
                _ => break,
            }
            at.at += 1;
        }
        path.count = match self.peek(at)? {
            0 => 0,
            0x2e => 2,
            0x2f => {
                at.at += 1;
                self.peek(at)?
            }
            _ => 1,
        };
        if path.count != 1 || self.peek(at)? == 1 {
            at.at += 1;
        }
        path.at = at.at;
        for _ in 0..path.count {
            let seg = self.take(at, 4)?;
            if !seg.iter().all(|&byte| matches!(byte, b'_' | b'A'..=b'Z' | b'0'..=b'9')) {
                return Err(Error::Opcode(seg[0].into()));
            }
        }
        Ok(path)
    }

    fn seg(&self, table: u8, path: &Path, index: usize) -> Seg {
        let at = path.at + 4 * index;
        let mut seg = [0; 4];
        seg.copy_from_slice(&self.table(table)[at..at + 4]);
        seg
    }

    /// Where the path's first name is looked for.
    fn base(&self, path: &Path, scope: Id) -> Done<Id> {
        let mut base = if path.root { ROOT } else { scope };
        for _ in 0..path.up {
            if base == ROOT {
                return Err(Error::NotFound);
            }
            base = self.nodes[base as usize].parent;
        }
        Ok(base)
    }

    fn resolve(&self, table: u8, path: &Path, scope: Id) -> Done<Id> {
        let mut at = self.base(path, scope)?;
        if path.count == 1 && !path.root && path.up == 0 {
            // One name alone is looked for further and further up.
            let name = self.seg(table, path, 0);
            loop {
                if let Some(id) = self.child(at, &name) {
                    return Ok(self.real(id));
                }
                if at == ROOT {
                    return Err(Error::NotFound);
                }
                at = self.nodes[at as usize].parent;
            }
        }
        for index in 0..path.count.into() {
            at = self.real(self.child(at, &self.seg(table, path, index)).ok_or(Error::NotFound)?);
        }
        Ok(at)
    }

    fn find_path(&self, table: u8, at: u32, scope: Id) -> Done<Id> {
        let code = self.tables.get(usize::from(table)).copied().flatten().ok_or(Error::NotFound)?;
        let mut at = At { table, call: 0, scope, at: at as usize, end: code.len() };
        let path = self.path(&mut at)?;
        self.resolve(table, &path, scope)
    }

    fn lookup(&self, at: &mut At) -> Done<Id> {
        let path = self.path(at)?;
        self.resolve(at.table, &path, at.scope)
    }

    /// Read the name of something new and add it.
    fn define(&mut self, at: &mut At, kind: Kind) -> Done<Id> {
        let path = self.path(at)?;
        self.define_at(at, &path, kind)
    }

    fn define_at(&mut self, at: &At, path: &Path, kind: Kind) -> Done<Id> {
        let mut parent = self.base(path, at.scope)?;
        let last = usize::from(path.count).checked_sub(1).ok_or(Error::Exists)?;
        for index in 0..last {
            parent = self.real(self.child(parent, &self.seg(at.table, path, index)).ok_or(Error::NotFound)?);
        }
        self.add(parent, self.seg(at.table, path, last), kind, at.call > 0)
    }

    // ---- Reading code -------------------------------------------------------------

    fn code(&self, at: &At) -> &'t [u8] {
        self.table(at.table)
    }

    fn peek(&self, at: &At) -> Done<u8> {
        if at.at >= at.end { Err(Error::Truncated) } else { Ok(self.code(at)[at.at]) }
    }

    fn take(&self, at: &mut At, count: usize) -> Done<&'t [u8]> {
        if count > at.end - at.at {
            return Err(Error::Truncated);
        }
        at.at += count;
        Ok(&self.code(at)[at.at - count..at.at])
    }

    fn byte(&self, at: &mut At) -> Done<u8> {
        Ok(self.take(at, 1)?[0])
    }

    fn little(&self, at: &mut At, count: usize) -> Done<u64> {
        Ok(little(self.take(at, count)?))
    }

    /// A package length as it is written.
    fn length(&self, at: &mut At) -> Done<usize> {
        let first = self.byte(at)?;
        let more = usize::from(first >> 6);
        if more == 0 {
            return Ok(usize::from(first & 0x3f));
        }
        let rest = self.little(at, more)? as usize;
        Ok(rest << 4 | usize::from(first & 0xf))
    }

    /// What is inside a package length: `at` goes on behind it.
    fn inside(&self, at: &mut At) -> Done<At> {
        let start = at.at;
        let length = self.length(at)?;
        let end = start.checked_add(length).filter(|&end| end <= at.end && end >= at.at).ok_or(Error::Truncated)?;
        let inside = At { end, ..*at };
        at.at = end;
        Ok(inside)
    }

    // ---- Running ------------------------------------------------------------------

    fn step(&mut self) -> Done<()> {
        self.steps += 1;
        if self.steps > if self.ready { STEPS } else { TABLE_STEPS } { Err(Error::Endless) } else { Ok(()) }
    }

    /// Statements up to the end of `at`.
    #[inline(never)]
    fn block(&mut self, host: &mut dyn Host, mut at: At) -> Done<Flow> {
        self.depth += 1;
        let depth = self.depth;
        if depth > DEPTH {
            return Err(Error::Depth);
        }
        let loading = at.call == 0 && !self.ready;
        while at.at < at.end {
            if loading {
                // Nothing of the last statement is needed any more.
                (self.bytes_used, self.cells_used) = (0, 0);
            }
            let from = at;
            // Where the next statement is if this one has an error.
            let mut next = None;
            match self.statement(host, &mut at, &mut next) {
                Ok(Flow::Next) => {}
                Ok(flow) => {
                    self.depth = depth - 1;
                    return Ok(flow);
                }
                Err(why) if loading => {
                    if next.is_none() {
                        let mut over = from;
                        self.pass(&mut over, 0)?;
                        next = Some(over.at);
                    }
                    self.skipped(why);
                    self.depth = depth;
                    at.at = next.unwrap_or(at.end);
                }
                Err(why) => return Err(why),
            }
        }
        self.depth = depth - 1;
        Ok(Flow::Next)
    }

    /// Go past one term or definition without running it.
    #[inline(never)]
    fn pass(&self, at: &mut At, nested: u16) -> Done<()> {
        if nested > DEPTH {
            return Err(Error::Depth);
        }
        if is_name_start(self.peek(at)?) {
            let count = match self.lookup(at).map(|id| self.nodes[id as usize].kind) {
                Ok(Kind::Method { args, .. }) => args,
                Ok(Kind::Osi) => 1,
                Ok(_) => 0,
                // How many arguments it takes nobody knows.
                Err(why) => return Err(why),
            };
            return (0..count).try_for_each(|_| self.pass(at, nested + 1));
        }
        let code = match self.byte(at)? {
            EXT => 0x5b00 | u16::from(self.byte(at)?),
            code => code.into(),
        };
        // Names, bytes and terms, in the order they come.
        let shape: &[u8] = match code {
            0x00 | 0x01 | 0xff | 0x60..=0x6e | 0x9f | 0xa3 | 0xa5 | 0xcc | 0x5b30 | 0x5b31 | 0x5b33 => b"",
            0x0a => b"b",
            0x0b => b"bb",
            0x0c => b"bbbb",
            0x0e => b"bbbbbbbb",
            0x0d => b"s",
            0x06 => b"nn",
            0x08 => b"nd",
            0x15 => b"nbb",
            0x10..=0x14 | 0xa0..=0xa2 | 0x5b81..=0x5b87 => b"p",
            0x71 | 0x75 | 0x76 | 0x83 | 0x87 | 0x8e | 0x92 | 0xa4 | 0x5b21 | 0x5b22 | 0x5b24 | 0x5b26 | 0x5b27 | 0x5b2a => b"t",
            0x70 | 0x80..=0x82 | 0x86 | 0x90 | 0x91 | 0x93..=0x99 | 0x9d | 0x5b12 | 0x5b20 | 0x5b25 | 0x5b28 | 0x5b29 => b"tt",
            0x72..=0x74 | 0x77 | 0x79..=0x7f | 0x84 | 0x85 | 0x88 | 0x9c => b"ttt",
            0x78 | 0x9e => b"tttt",
            0x89 => b"tbtbtt",
            0x8a..=0x8d | 0x8f => b"ttn",
            0x5b01 => b"nb",
            0x5b02 => b"n",
            0x5b13 => b"tttn",
            0x5b1f => b"tttttt",
            0x5b23 => b"tbb",
            0x5b32 => b"bbbbbt",
            0x5b80 => b"nbtt",
            0x5b88 => b"nttt",
            code => return Err(Error::Opcode(code)),
        };
        for part in shape {
            match part {
                b'b' => drop(self.byte(at)?),
                b'n' => drop(self.path(at)?),
                b'p' => drop(self.inside(at)?),
                // What a name is given: another name there takes nothing.
                b'd' if is_name_start(self.peek(at)?) => drop(self.path(at)?),
                b's' => while self.byte(at)? != 0 {},
                _ => self.pass(at, nested + 1)?,
            }
        }
        Ok(())
    }

    fn statement(&mut self, host: &mut dyn Host, at: &mut At, next: &mut Option<usize>) -> Done<Flow> {
        self.step()?;
        let code = self.peek(at)?;
        match code {
            0xa3 | 0xcc => at.at += 1,
            0x9f => return Ok(Flow::Continue),
            0xa5 => return Ok(Flow::Break),
            0xa0 => return self.condition(host, at, next),
            0xa2 => return self.repeat(host, at, next),
            0xa4 => {
                at.at += 1;
                self.result = self.term(host, at)?;
                return Ok(Flow::Return);
            }
            0x06 | 0x08 | 0x10 | 0x14 | 0x15 | 0x8a..=0x8d | 0x8f => self.definition(host, at, next)?,
            EXT => match self.code(at).get(at.at + 1) {
                Some(0x01 | 0x02 | 0x13 | 0x80..=0x88) => self.definition(host, at, next)?,
                _ => {
                    self.term(host, at)?;
                }
            },
            _ => {
                self.term(host, at)?;
            }
        }
        Ok(Flow::Next)
    }

    #[inline(never)]
    fn condition(&mut self, host: &mut dyn Host, at: &mut At, next: &mut Option<usize>) -> Done<Flow> {
        at.at += 1;
        let mut inside = self.inside(at)?;
        *next = Some(at.at);
        let otherwise = if at.at < at.end && self.peek(at)? == 0xa1 {
            at.at += 1;
            let otherwise = self.inside(at)?;
            *next = Some(at.at);
            Some(otherwise)
        } else {
            None
        };
        if self.term_integer(host, &mut inside)? != 0 {
            return self.block(host, inside);
        }
        otherwise.map_or(Ok(Flow::Next), |inside| self.block(host, inside))
    }

    #[inline(never)]
    fn repeat(&mut self, host: &mut dyn Host, at: &mut At, next: &mut Option<usize>) -> Done<Flow> {
        at.at += 1;
        let inside = self.inside(at)?;
        *next = Some(at.at);
        loop {
            self.step()?;
            let mut inside = inside;
            if self.term_integer(host, &mut inside)? == 0 {
                return Ok(Flow::Next);
            }
            match self.block(host, inside)? {
                Flow::Next | Flow::Continue => {}
                Flow::Break => return Ok(Flow::Next),
                Flow::Return => return Ok(Flow::Return),
            }
        }
    }

    #[inline(never)]
    fn definition(&mut self, host: &mut dyn Host, at: &mut At, next: &mut Option<usize>) -> Done<()> {
        match self.byte(at)? {
            0x06 => {
                let of = self.lookup(at)?;
                self.define(at, Kind::Alias(of))?;
            }
            0x08 => {
                let path = self.path(at)?;
                let value = self.term(host, at)?;
                *next = Some(at.at);
                let value = self.replace(Value::None, value, at.call > 0, 0)?;
                self.define_at(at, &path, Kind::Name(value))?;
            }
            0x10 => {
                let mut inside = self.inside(at)?;
                *next = Some(at.at);
                inside.scope = self.lookup(&mut inside)?;
                self.block(host, inside)?;
            }
            0x14 => {
                let mut inside = self.inside(at)?;
                *next = Some(at.at);
                let path = self.path(&mut inside)?;
                let args = self.byte(&mut inside)? & 7;
                self.define_at(at, &path, Kind::Method { table: at.table, args, at: inside.at as u32, end: inside.end as u32 })?;
            }
            0x15 => {
                self.path(at)?;
                self.take(at, 2)?;
            }
            code @ (0x8a..=0x8d | 0x8f) => {
                let bits = match code { 0x8a => 32, 0x8b => 16, 0x8c => 8, 0x8d => 1, _ => 64 };
                let buffer = self.term(host, at)?;
                let index = self.term_integer(host, at)?;
                let bit = if code == 0x8d { Some(index) } else { index.checked_mul(8) };
                self.define_part(host, at, buffer, bit.ok_or(Error::Range)?, bits, false)?;
            }
            // The second byte of an extended opcode.
            _ => match self.byte(at)? {
                0x01 => {
                    self.define(at, Kind::Mutex)?;
                    self.byte(at)?;
                }
                0x02 => {
                    self.define(at, Kind::Event)?;
                }
                0x13 => {
                    let buffer = self.term(host, at)?;
                    let (bit, bits) = (self.term_integer(host, at)?, self.term_integer(host, at)?);
                    let bits = u32::try_from(bits).ok().filter(|&bits| bits > 0).ok_or(Error::Range)?;
                    self.define_part(host, at, buffer, bit, bits, true)?;
                }
                0x80 => {
                    let path = self.path(at)?;
                    let space = self.byte(at)?;
                    if at.call == 0 {
                        let start = at.at as u32;
                        (self.pass(at, 0)?, self.pass(at, 0)?);
                        self.define_at(at, &path, Kind::Later { space, table: at.table, at: start })?;
                        return Ok(());
                    }
                    let (base, len) = (self.term_integer(host, at)?, self.term_integer(host, at)?);
                    self.define_at(at, &path, Kind::Region { space, base, len })?;
                }
                code @ (0x81 | 0x86 | 0x87) => {
                    let inside = self.inside(at)?;
                    *next = Some(at.at);
                    self.fields(host, inside, code)?;
                }
                code @ 0x82..=0x85 => {
                    let mut inside = self.inside(at)?;
                    *next = Some(at.at);
                    let (kind, more) = match code {
                        0x82 => (Kind::Device, 0),
                        0x83 => (Kind::Processor, 6),
                        0x84 => (Kind::Power, 3),
                        _ => (Kind::Thermal, 0),
                    };
                    let id = self.define(&mut inside, kind)?;
                    self.take(&mut inside, more)?;
                    inside.scope = id;
                    self.block(host, inside)?;
                }
                code => return Err(Error::Opcode(0x5b00 | u16::from(code))),
            },
        }
        Ok(())
    }

    /// A field of a buffer, from its bit `bit` on.
    fn define_part(&mut self, host: &mut dyn Host, at: &mut At, buffer: Value, bit: u64, bits: u32, whole: bool) -> Done<()> {
        let path = self.path(at)?;
        let Value::Buf(blob) = self.follow(host, buffer)? else { return Err(Error::Kind) };
        let end = bit.checked_add(bits.into()).ok_or(Error::Range)?;
        if end > 8 * u64::from(blob.len) {
            return Err(Error::Range);
        }
        self.define_at(at, &path, Kind::Part { at: blob.at + (bit / 8) as u32, bit: (bit % 8) as u32, bits, whole })?;
        Ok(())
    }

    /// The list of a field, an index field or a bank field.
    #[inline(never)]
    fn fields(&mut self, host: &mut dyn Host, mut at: At, code: u8) -> Done<()> {
        let mut field = Field { from: self.lookup(&mut at)?, ..Field::default() };
        match code {
            0x86 => field.data = self.lookup(&mut at)?,
            0x87 => {
                field.bank = self.lookup(&mut at)?;
                field.value = self.term_integer(host, &mut at)? as u32;
            }
            _ => {}
        }
        let region = matches!(self.nodes[field.from as usize].kind, Kind::Region { .. } | Kind::Later { .. });
        if region != (code != 0x86) {
            return Err(Error::Kind);
        }
        field.flags = self.byte(&mut at)?;
        while at.at < at.end {
            match self.peek(&at)? {
                0x00 => {
                    at.at += 1;
                    let bits = self.length(&mut at)? as u32;
                    field.bit = field.bit.checked_add(bits).ok_or(Error::Range)?;
                }
                0x01 => {
                    at.at += 1;
                    let access = self.take(&mut at, 2)?[0];
                    field.flags = field.flags & 0xf0 | access & 0x0f;
                }
                0x02 => {
                    // A connection to a pin or a bus: only regions not
                    // supported here have one.
                    at.at += 1;
                    if is_name_start(self.peek(&at)?) {
                        self.path(&mut at)?;
                    } else {
                        self.term(host, &mut at)?;
                    }
                }
                0x03 => {
                    at.at += 1;
                    let access = self.take(&mut at, 3)?[0];
                    field.flags = field.flags & 0xf0 | access & 0x0f;
                }
                _ => {
                    let mut name = [0; 4];
                    name.copy_from_slice(self.take(&mut at, 4)?);
                    field.bits = self.length(&mut at)? as u32;
                    if field.bits > 0 {
                        self.add(at.scope, name, Kind::Field(field), at.call > 0)?;
                    }
                    field.bit = field.bit.checked_add(field.bits).ok_or(Error::Range)?;
                }
            }
        }
        Ok(())
    }

    fn call(&mut self, host: &mut dyn Host, id: Id, args: [Value; SLOTS - ARG], from: u8) -> Done<Value> {
        let Kind::Method { table, at, end, .. } = self.nodes[id as usize].kind else { return Err(Error::Kind) };
        let call = from + 1;
        if usize::from(call) >= CALLS {
            return Err(Error::Depth);
        }
        let slots = &mut self.calls[usize::from(call)];
        slots.fill(Value::None);
        slots[ARG..].copy_from_slice(&args);
        let (names, depth) = (self.node_count, self.depth);
        self.result = Value::None;
        let flow = self.block(host, At { table, call, scope: id, at: at as usize, end: end as usize });
        self.drop_names(names);
        self.depth = depth;
        flow?;
        // A local's own value: its place is another's after this.
        match core::mem::take(&mut self.result) {
            Value::Ref(Ref::Slot(of, slot)) if of == call => Ok(self.calls[usize::from(of)][usize::from(slot)]),
            value => Ok(value),
        }
    }

    // ---- Terms ----------------------------------------------------------------------

    /// One term and what it says.
    #[inline(never)]
    fn term(&mut self, host: &mut dyn Host, at: &mut At) -> Done<Value> {
        self.step()?;
        self.depth += 1;
        if self.depth > DEPTH {
            return Err(Error::Depth);
        }
        let code = self.peek(at)?;
        let value = if is_name_start(code) {
            self.named(host, at)
        } else {
            at.at += 1;
            match code {
                0x00 => Ok(Value::Int(0)),
                0x01 => Ok(Value::Int(1)),
                0xff => Ok(Value::Int(self.mask())),
                0x0a => self.little(at, 1).map(Value::Int),
                0x0b => self.little(at, 2).map(Value::Int),
                0x0c => self.little(at, 4).map(Value::Int),
                0x0e => self.little(at, 8).map(Value::Int),
                0x0d => self.string(at),
                0x11 => self.buffer(host, at),
                0x12 | 0x13 => self.package(host, at, code == 0x13),
                LOCAL0..=0x6e => Ok(self.calls[usize::from(at.call)][usize::from(code - LOCAL0)]),
                EXT => self.extended(host, at),
                0x72 | 0x74 | 0x77 | 0x79..=0x7f | 0x85 => self.arithmetic(host, at, code),
                0x90..=0x95 => self.logic(host, at, code),
                0x73 | 0x84 | 0x87 | 0x89 | 0x8e | 0x96..=0x9c | 0x9e => self.convert(host, at, code),
                _ => self.other(host, at, code),
            }
        }?;
        self.depth -= 1;
        Ok(value)
    }

    fn mask(&self) -> u64 {
        if self.wide { u64::MAX } else { u32::MAX.into() }
    }

    fn term_integer(&mut self, host: &mut dyn Host, at: &mut At) -> Done<u64> {
        let value = self.term(host, at)?;
        self.integer(host, value)
    }

    fn string(&mut self, at: &mut At) -> Done<Value> {
        let rest = &self.code(at)[at.at..at.end];
        let len = rest.iter().position(|&byte| byte == 0).ok_or(Error::Truncated)?;
        at.at += len + 1;
        Ok(Value::Str(self.new_bytes(&rest[..len], true)?))
    }

    #[inline(never)]
    fn buffer(&mut self, host: &mut dyn Host, at: &mut At) -> Done<Value> {
        let mut inside = self.inside(at)?;
        let len = self.term_integer(host, &mut inside)?;
        let given = &self.code(&inside)[inside.at..inside.end];
        let len = usize::try_from(len).map_err(|_| Error::Memory)?.max(given.len());
        let blob = self.room_for_bytes(len, true)?;
        self.bytes[blob.at as usize..][..given.len()].copy_from_slice(given);
        Ok(Value::Buf(blob))
    }

    #[inline(never)]
    fn package(&mut self, host: &mut dyn Host, at: &mut At, counted: bool) -> Done<Value> {
        let mut inside = self.inside(at)?;
        let count = if counted { self.term_integer(host, &mut inside)? } else { self.byte(&mut inside)?.into() };
        let cells = self.new_cells(usize::try_from(count).map_err(|_| Error::Memory)?, true)?;
        let mut index = 0;
        while inside.at < inside.end {
            if index == cells.len() {
                return Err(Error::Range);
            }
            let value = if is_name_start(self.peek(&inside)?) {
                let start = inside.at as u32;
                self.path(&mut inside)?;
                Value::Path { table: at.table, at: start, scope: at.scope }
            } else {
                self.term(host, &mut inside)?
            };
            self.cells[cells.at as usize + index] = value;
            index += 1;
        }
        Ok(Value::Pkg(cells))
    }

    /// A name: its value, or the method called with what follows.
    #[inline(never)]
    fn named(&mut self, host: &mut dyn Host, at: &mut At) -> Done<Value> {
        let id = self.lookup(at)?;
        let count = match self.nodes[id as usize].kind {
            Kind::Method { args, .. } => args,
            Kind::Osi => 1,
            _ => return self.read_node(host, id),
        };
        let mut args = [Value::None; SLOTS - ARG];
        for arg in &mut args[..count.into()] {
            *arg = self.term(host, at)?;
        }
        match self.nodes[id as usize].kind {
            Kind::Osi => self.osi(host, args[0]),
            _ => self.call(host, id, args, at.call),
        }
    }

    /// Firmware asks which Windows it has before it. As every other system it
    /// is told the ones whose interfaces are meant, or it would leave
    /// batteries and controllers out.
    fn osi(&mut self, host: &mut dyn Host, asked: Value) -> Done<Value> {
        const KNOWN: [&[u8]; 12] = [
            b"Windows 2000", b"Windows 2001", b"Windows 2001 SP1", b"Windows 2001 SP2", b"Windows 2001.1", b"Windows 2006",
            b"Windows 2006 SP1", b"Windows 2006.1", b"Windows 2009", b"Windows 2012", b"Windows 2013", b"Windows 2015",
        ];
        let asked = self.follow(host, asked)?;
        let known = self.text(asked).is_some_and(|asked| KNOWN.contains(&asked));
        Ok(Value::Int(if known { self.mask() } else { 0 }))
    }

    /// What a name says, a method called with `args`.
    fn get(&mut self, host: &mut dyn Host, id: Id, args: [Value; SLOTS - ARG]) -> Done<Value> {
        match self.nodes[id as usize].kind {
            Kind::Method { .. } => {
                let value = self.call(host, id, args, 0)?;
                self.follow(host, value)
            }
            _ => self.read_node(host, id),
        }
    }

    fn read_node(&mut self, host: &mut dyn Host, id: Id) -> Done<Value> {
        match self.nodes[id as usize].kind {
            Kind::Name(value) => Ok(value),
            Kind::Field(field) => self.read_field(host, field, id),
            Kind::Part { at, bit, bits, whole } => {
                let bytes = (bit + bits).div_ceil(8) as usize;
                if !whole && bits <= self.int_bits() {
                    let mut raw = [0; 9];
                    raw[..bytes].copy_from_slice(&self.bytes[at as usize..][..bytes]);
                    return Ok(Value::Int(take_bits(&raw, bit, bits)));
                }
                let blob = self.room_for_bytes(bits.div_ceil(8) as usize, true)?;
                for index in 0..bits {
                    let from = bit + index;
                    let set = self.bytes[(at + from / 8) as usize] >> (from % 8) & 1;
                    self.bytes[blob.at as usize + index as usize / 8] |= set << (index % 8);
                }
                Ok(Value::Buf(blob))
            }
            _ => Ok(Value::Ref(Ref::Node(id))),
        }
    }

    /// The value behind references and names of packages.
    fn follow(&mut self, host: &mut dyn Host, mut value: Value) -> Done<Value> {
        for _ in 0..NESTED {
            value = match value {
                Value::Ref(Ref::Node(id)) => match self.read_node(host, id)? {
                    // A device, say: it is what it is.
                    same @ Value::Ref(Ref::Node(of)) if of == id => return Ok(same),
                    value => value,
                },
                Value::Ref(to) => self.read_ref(host, to)?,
                Value::Path { table, at, scope } => Value::Ref(Ref::Node(self.find_path(table, at, scope)?)),
                value => return Ok(value),
            };
        }
        Err(Error::Depth)
    }

    fn read_ref(&mut self, host: &mut dyn Host, to: Ref) -> Done<Value> {
        match to {
            Ref::Slot(call, slot) => Ok(self.calls[usize::from(call)][usize::from(slot)]),
            Ref::Node(id) => self.read_node(host, id),
            Ref::Cell(at) => Ok(self.cells[at as usize]),
            Ref::Byte(at) => Ok(Value::Int(self.bytes[at as usize].into())),
        }
    }

    fn integer(&mut self, host: &mut dyn Host, value: Value) -> Done<u64> {
        let number = match self.follow(host, value)? {
            Value::Int(number) => number,
            Value::Buf(blob) if !blob.is_empty() => {
                let bytes = &self.bytes[blob.range()];
                little(&bytes[..bytes.len().min(self.int_bits() as usize / 8)])
            }
            // A string is read as hexadecimal digits up to the first other.
            Value::Str(blob) => {
                let digits = self.bytes[blob.range()].iter().map_while(|&byte| hex(byte));
                digits.take(self.int_bits() as usize / 4).fold(0, |number, digit| number << 4 | digit)
            }
            _ => return Err(Error::Kind),
        };
        Ok(number & self.mask())
    }

    const fn int_bits(&self) -> u32 {
        if self.wide { 64 } else { 32 }
    }

    /// A target, which may be none.
    #[inline(never)]
    fn target(&mut self, host: &mut dyn Host, at: &mut At) -> Done<Target> {
        let code = self.peek(at)?;
        if is_name_start(code) {
            return Ok(Target::To(Ref::Node(self.lookup(at)?)));
        }
        Ok(match code {
            0x00 => {
                at.at += 1;
                Target::Nowhere
            }
            LOCAL0..=0x6e => {
                at.at += 1;
                Target::To(Ref::Slot(at.call, code - LOCAL0))
            }
            // The debug object: nobody listens.
            EXT if self.code(at).get(at.at + 1) == Some(&0x31) => {
                at.at += 2;
                Target::Nowhere
            }
            _ => match self.term(host, at)? {
                Value::Ref(to) => Target::To(to),
                _ => return Err(Error::Kind),
            },
        })
    }

    fn put(&mut self, host: &mut dyn Host, target: Target, value: Value) -> Done<()> {
        match target {
            Target::Nowhere => Ok(()),
            Target::To(to) => self.store(host, to, value, false),
        }
    }

    /// Store `value` where `to` leads. A name keeps the kind it has, unless
    /// the object as a whole is copied.
    #[inline(never)]
    fn store(&mut self, host: &mut dyn Host, to: Ref, value: Value, copied: bool) -> Done<()> {
        let value = match value {
            Value::Path { .. } => self.follow(host, value)?,
            Value::None => return Err(Error::Kind),
            value => value,
        };
        match to {
            Ref::Slot(call, slot) => {
                let old = self.calls[usize::from(call)][usize::from(slot)];
                // What an argument refers to, not the argument.
                if usize::from(slot) >= ARG && !copied && let Value::Ref(through) = old && through != to {
                    return self.store(host, through, value, false);
                }
                let value = self.replace(Value::None, value, true, 0)?;
                self.calls[usize::from(call)][usize::from(slot)] = value;
            }
            Ref::Cell(at) => {
                let passing = at as usize >= self.cells_low;
                let old = self.cells[at as usize];
                self.cells[at as usize] = self.replace(old, value, passing, 0)?;
            }
            Ref::Byte(at) => self.bytes[at as usize] = self.integer(host, value)? as u8,
            Ref::Node(id) => {
                let Node { kind, passing, .. } = self.nodes[id as usize];
                match kind {
                    Kind::Name(old) => {
                        let new = match old {
                            _ if copied => value,
                            Value::Int(_) => Value::Int(self.integer(host, value)?),
                            Value::Str(_) => self.to_string(host, value, Form::Implicit)?,
                            Value::Buf(keeps) if !keeps.is_empty() => {
                                let value = self.to_buffer(host, value)?;
                                self.of_length(value, keeps.len())?
                            }
                            Value::Buf(_) => self.to_buffer(host, value)?,
                            _ => value,
                        };
                        let new = self.replace(old, new, passing, 0)?;
                        self.nodes[id as usize].kind = Kind::Name(new);
                    }
                    Kind::Field(field) => self.write_field(host, field, id, value)?,
                    Kind::Part { at, bit, bits, .. } => {
                        let value = self.to_buffer(host, value)?;
                        let Value::Buf(from) = value else { return Err(Error::Kind) };
                        for index in 0..bits {
                            let set = index / 8 < from.len && self.bytes[(from.at + index / 8) as usize] >> (index % 8) & 1 != 0;
                            let to = bit + index;
                            let byte = &mut self.bytes[(at + to / 8) as usize];
                            *byte = *byte & !(1 << (to % 8)) | u8::from(set) << (to % 8);
                        }
                    }
                    _ => return Err(Error::Kind),
                }
            }
        }
        Ok(())
    }

    /// A buffer cut or filled up to `len`.
    fn of_length(&mut self, value: Value, len: usize) -> Done<Value> {
        let Value::Buf(blob) = value else { return Err(Error::Kind) };
        if blob.len() == len {
            return Ok(value);
        }
        let new = self.room_for_bytes(len, true)?;
        let count = len.min(blob.len());
        self.bytes.copy_within(blob.at as usize..blob.at as usize + count, new.at as usize);
        Ok(Value::Buf(new))
    }

    // ---- Operators ---------------------------------------------------------------------

    #[inline(never)]
    fn arithmetic(&mut self, host: &mut dyn Host, at: &mut At, code: u8) -> Done<Value> {
        let (a, b) = (self.term_integer(host, at)?, self.term_integer(host, at)?);
        let by = |shift: fn(u64, u32) -> Option<u64>| u32::try_from(b).ok().and_then(|b| shift(a, b)).unwrap_or(0);
        let result = match code {
            0x72 => a.wrapping_add(b),
            0x74 => a.wrapping_sub(b),
            0x77 => a.wrapping_mul(b),
            0x79 => by(u64::checked_shl),
            0x7a => by(u64::checked_shr),
            0x7b => a & b,
            0x7c => !(a & b),
            0x7d => a | b,
            0x7e => !(a | b),
            0x7f => a ^ b,
            _ => a.checked_rem(b).ok_or(Error::DivideByZero)?,
        } & self.mask();
        let target = self.target(host, at)?;
        self.put(host, target, Value::Int(result))?;
        Ok(Value::Int(result))
    }

    #[inline(never)]
    fn logic(&mut self, host: &mut dyn Host, at: &mut At, code: u8) -> Done<Value> {
        let truth = match code {
            0x92 => self.term_integer(host, at)? == 0,
            0x90 | 0x91 => {
                let (a, b) = (self.term_integer(host, at)? != 0, self.term_integer(host, at)? != 0);
                if code == 0x90 { a && b } else { a || b }
            }
            _ => {
                let (a, b) = (self.term(host, at)?, self.term(host, at)?);
                self.compare(host, a, b)? == match code {
                    0x93 => Ordering::Equal,
                    0x94 => Ordering::Greater,
                    _ => Ordering::Less,
                }
            }
        };
        Ok(Value::Int(if truth { self.mask() } else { 0 }))
    }

    /// `b` is made what `a` is.
    fn compare(&mut self, host: &mut dyn Host, a: Value, b: Value) -> Done<Ordering> {
        let a = self.follow(host, a)?;
        let b = match a {
            Value::Int(a) => return Ok((a & self.mask()).cmp(&self.integer(host, b)?)),
            Value::Str(_) => self.to_string(host, b, Form::Implicit)?,
            Value::Buf(_) => self.to_buffer(host, b)?,
            _ => return Err(Error::Kind),
        };
        Ok(self.text(a).cmp(&self.text(b)))
    }

    #[inline(never)]
    fn to_buffer(&mut self, host: &mut dyn Host, value: Value) -> Done<Value> {
        match self.follow(host, value)? {
            Value::Int(number) => {
                let len = self.int_bits() as usize / 8;
                Ok(Value::Buf(self.new_bytes(&number.to_le_bytes()[..len], true)?))
            }
            // The zero at its end belongs to it.
            Value::Str(blob) => {
                let new = self.room_for_bytes(blob.len() + 1, true)?;
                self.bytes.copy_within(blob.range(), new.at as usize);
                Ok(Value::Buf(new))
            }
            value @ Value::Buf(_) => Ok(value),
            _ => Err(Error::Kind),
        }
    }

    #[inline(never)]
    fn to_string(&mut self, host: &mut dyn Host, value: Value, form: Form) -> Done<Value> {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        let value = self.follow(host, value)?;
        match value {
            Value::Str(_) => Ok(value),
            Value::Int(number) => {
                let mut text = [0; 24];
                let (len, base) = match form {
                    Form::Implicit | Form::Hex => (self.int_bits() as usize / 4, 16),
                    Form::Decimal => (number.checked_ilog10().unwrap_or(0) as usize + 1, 10),
                };
                let mut left = number;
                for digit in text[..len].iter_mut().rev() {
                    *digit = DIGITS[(left % base) as usize];
                    left /= base;
                }
                Ok(Value::Str(self.new_bytes(&text[..len], true)?))
            }
            Value::Buf(blob) => {
                // At most "255," or "0xFF," a byte.
                let new = self.room_for_bytes(5 * blob.len(), true)?;
                let mut len = 0;
                for index in 0..blob.len() {
                    let byte = self.bytes[blob.at as usize + index];
                    let mut text = [b'0', b'x', DIGITS[usize::from(byte >> 4)], DIGITS[usize::from(byte & 15)], b','];
                    let one = match form {
                        Form::Hex => &text[..],
                        Form::Implicit => {
                            text[4] = b' ';
                            &text[2..]
                        }
                        Form::Decimal => {
                            text = [b'0', DIGITS[usize::from(byte / 100)], DIGITS[usize::from(byte / 10 % 10)], DIGITS[usize::from(byte % 10)], b','];
                            &text[if byte >= 100 { 1 } else if byte >= 10 { 2 } else { 3 }..]
                        }
                    };
                    self.bytes[new.at as usize + len..][..one.len()].copy_from_slice(one);
                    len += one.len();
                }
                Ok(Value::Str(Blob { len: len.saturating_sub(1) as u32, ..new }))
            }
            _ => Err(Error::Kind),
        }
    }

    /// Operators that make one kind of value of another, or look into one.
    #[inline(never)]
    fn convert(&mut self, host: &mut dyn Host, at: &mut At, code: u8) -> Done<Value> {
        if code == 0x8e {
            return self.object_type(host, at);
        }
        let first = if code == 0x87 { self.sized(host, at)? } else { self.term(host, at)? };
        let first = self.follow(host, first)?;
        let value = match code {
            0x73 => {
                let second = self.term(host, at)?;
                self.concatenate(host, first, second)?
            }
            0x84 => {
                let second = self.term(host, at)?;
                self.join_resources(host, first, second)?
            }
            0x87 => {
                return match first {
                    Value::Str(blob) | Value::Buf(blob) | Value::Pkg(blob) => Ok(Value::Int(blob.len.into())),
                    _ => Err(Error::Kind),
                };
            }
            0x89 => return self.matches(host, at, first),
            0x96 => self.to_buffer(host, first)?,
            0x97 => self.to_string(host, first, Form::Decimal)?,
            0x98 => self.to_string(host, first, Form::Hex)?,
            0x99 => Value::Int(self.to_integer(host, first)?),
            0x9c => {
                let most = self.term_integer(host, at)?;
                let Value::Buf(blob) = self.to_buffer(host, first)? else { return Err(Error::Kind) };
                let bytes = &self.bytes[blob.range()];
                let len = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
                Value::Str(Blob { len: (len as u64).min(most) as u32, ..blob })
            }
            0x9e => {
                let (from, len) = (self.term_integer(host, at)?, self.term_integer(host, at)?);
                let (Value::Str(blob) | Value::Buf(blob)) = first else { return Err(Error::Kind) };
                let from = from.min(blob.len.into());
                let part = Blob { at: blob.at + from as u32, len: len.min(u64::from(blob.len) - from) as u32, cap: 0 };
                if matches!(first, Value::Str(_)) { Value::Str(part) } else { Value::Buf(part) }
            }
            code => return Err(Error::Opcode(code.into())),
        };
        let target = self.target(host, at)?;
        self.put(host, target, value)?;
        Ok(value)
    }

    /// A name is not called for its size and its type.
    fn sized(&mut self, host: &mut dyn Host, at: &mut At) -> Done<Value> {
        match self.target(host, at)? {
            Target::To(to) => Ok(Value::Ref(to)),
            Target::Nowhere => Err(Error::Kind),
        }
    }

    #[inline(never)]
    fn object_type(&mut self, host: &mut dyn Host, at: &mut At) -> Done<Value> {
        let mut value = self.sized(host, at)?;
        for _ in 0..NESTED {
            if let Value::Ref(Ref::Node(id)) = value {
                let kind = match self.nodes[id as usize].kind {
                    Kind::Name(inner) => {
                        value = inner;
                        continue;
                    }
                    Kind::Scope => 0,
                    Kind::Field(_) => 5,
                    Kind::Device => 6,
                    Kind::Event => 7,
                    Kind::Method { .. } | Kind::Osi => 8,
                    Kind::Mutex => 9,
                    Kind::Region { .. } | Kind::Later { .. } => 10,
                    Kind::Power => 11,
                    Kind::Processor => 12,
                    Kind::Thermal => 13,
                    Kind::Part { .. } => 14,
                    Kind::Alias(of) => {
                        value = Value::Ref(Ref::Node(of));
                        continue;
                    }
                };
                return Ok(Value::Int(kind));
            }
            value = match value {
                Value::Ref(to) => self.read_ref(host, to)?,
                Value::Path { table, at, scope } => Value::Ref(Ref::Node(self.find_path(table, at, scope)?)),
                Value::None => return Ok(Value::Int(0)),
                Value::Int(_) => return Ok(Value::Int(1)),
                Value::Str(_) => return Ok(Value::Int(2)),
                Value::Buf(_) => return Ok(Value::Int(3)),
                Value::Pkg(_) => return Ok(Value::Int(4)),
            };
        }
        Err(Error::Depth)
    }

    /// Decimal, or hexadecimal behind `0x`.
    fn to_integer(&mut self, host: &mut dyn Host, value: Value) -> Done<u64> {
        let Value::Str(blob) = value else { return self.integer(host, value) };
        let text = self.bytes[blob.range()].trim_ascii_start();
        let (digits, base) = match text {
            [b'0', b'x' | b'X', rest @ ..] => (rest, 16),
            _ => (text, 10),
        };
        let digits = digits.iter().map_while(|&byte| (byte as char).to_digit(base as u32));
        Ok(digits.fold(0u64, |number, digit| number.wrapping_mul(base).wrapping_add(digit.into())) & self.mask())
    }

    #[inline(never)]
    fn concatenate(&mut self, host: &mut dyn Host, a: Value, b: Value) -> Done<Value> {
        let (a, b, text) = match a {
            Value::Int(_) => {
                let b = Value::Int(self.integer(host, b)?);
                (self.to_buffer(host, a)?, self.to_buffer(host, b)?, false)
            }
            Value::Str(_) => (a, self.to_string(host, b, Form::Implicit)?, true),
            Value::Buf(_) => (a, self.to_buffer(host, b)?, false),
            _ => return Err(Error::Kind),
        };
        let (Value::Str(a) | Value::Buf(a), Value::Str(b) | Value::Buf(b)) = (a, b) else { return Err(Error::Kind) };
        let new = self.room_for_bytes(a.len() + b.len(), true)?;
        self.bytes.copy_within(a.range(), new.at as usize);
        self.bytes.copy_within(b.range(), new.at as usize + a.len());
        Ok(if text { Value::Str(new) } else { Value::Buf(new) })
    }

    /// Two resource templates as one, with one end tag.
    fn join_resources(&mut self, host: &mut dyn Host, a: Value, b: Value) -> Done<Value> {
        let (Value::Buf(a), Value::Buf(b)) = (a, self.follow(host, b)?) else { return Err(Error::Kind) };
        let (a_len, b_len) = (resources(&self.bytes[a.range()])?, resources(&self.bytes[b.range()])?);
        let new = self.room_for_bytes(a_len + b_len + 2, true)?;
        let to = new.at as usize;
        self.bytes.copy_within(a.at as usize..a.at as usize + a_len, to);
        self.bytes.copy_within(b.at as usize..b.at as usize + b_len, to + a_len);
        self.bytes[to + a_len + b_len] = 0x79;
        let sum = self.bytes[new.range()].iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
        self.bytes[to + a_len + b_len + 1] = sum.wrapping_neg();
        Ok(Value::Buf(new))
    }

    #[inline(never)]
    fn matches(&mut self, host: &mut dyn Host, at: &mut At, package: Value) -> Done<Value> {
        let Value::Pkg(cells) = package else { return Err(Error::Kind) };
        let mut wanted = [(0, 0); 2];
        for one in &mut wanted {
            *one = (self.byte(at)?, self.term_integer(host, at)?);
        }
        let start = self.term_integer(host, at)?;
        for index in start..cells.len.into() {
            let cell = self.cells[cells.at as usize + index as usize];
            let Ok(number) = self.integer(host, cell) else { continue };
            if wanted.iter().all(|&(how, other)| match how {
                0 => true,
                1 => number == other,
                2 => number <= other,
                3 => number < other,
                4 => number >= other,
                5 => number > other,
                _ => false,
            }) {
                return Ok(Value::Int(index));
            }
        }
        Ok(Value::Int(self.mask()))
    }

    /// The rest of the one-byte opcodes.
    #[inline(never)]
    fn other(&mut self, host: &mut dyn Host, at: &mut At, code: u8) -> Done<Value> {
        match code {
            0x70 => {
                let value = self.term(host, at)?;
                let target = self.target(host, at)?;
                self.put(host, target, value)?;
                Ok(value)
            }
            0x9d => {
                let value = self.term(host, at)?;
                let Target::To(to) = self.target(host, at)? else { return Err(Error::Kind) };
                self.store(host, to, value, true)?;
                Ok(value)
            }
            0x71 => self.sized(host, at),
            0x75 | 0x76 => {
                let Target::To(to) = self.target(host, at)? else { return Err(Error::Kind) };
                let number = self.integer(host, Value::Ref(to))?;
                let new = if code == 0x75 { number.wrapping_add(1) } else { number.wrapping_sub(1) } & self.mask();
                self.store(host, to, Value::Int(new), false)?;
                Ok(Value::Int(new))
            }
            0x78 => {
                let (a, b) = (self.term_integer(host, at)?, self.term_integer(host, at)?);
                let (rest, whole) = (self.target(host, at)?, self.target(host, at)?);
                let quotient = a.checked_div(b).ok_or(Error::DivideByZero)?;
                self.put(host, rest, Value::Int(a % b))?;
                self.put(host, whole, Value::Int(quotient))?;
                Ok(Value::Int(quotient))
            }
            0x80..=0x82 => {
                let number = self.term_integer(host, at)?;
                let result = match code {
                    0x80 => !number & self.mask(),
                    0x81 => (64 - number.leading_zeros()).into(),
                    _ => if number == 0 { 0 } else { u64::from(number.trailing_zeros()) + 1 },
                };
                let target = self.target(host, at)?;
                self.put(host, target, Value::Int(result))?;
                Ok(Value::Int(result))
            }
            0x83 => self.dereference(host, at),
            0x86 => {
                let to = self.target(host, at)?;
                let what = self.term_integer(host, at)?;
                if let Target::To(Ref::Node(id)) = to && !self.nodes[id as usize].passing {
                    self.notified = Some((id, what as u8));
                }
                Ok(Value::None)
            }
            0x88 => {
                let whole = self.term(host, at)?;
                let whole = self.follow(host, whole)?;
                let index = self.term_integer(host, at)?;
                let target = self.target(host, at)?;
                let (Value::Str(blob) | Value::Buf(blob) | Value::Pkg(blob)) = whole else { return Err(Error::Kind) };
                if index >= blob.len.into() {
                    return Err(Error::Range);
                }
                let place = blob.at + index as u32;
                let value = Value::Ref(if matches!(whole, Value::Pkg(_)) { Ref::Cell(place) } else { Ref::Byte(place) });
                self.put(host, target, value)?;
                Ok(value)
            }
            code => Err(Error::Opcode(code.into())),
        }
    }

    /// One reference further. A string is the path of a name.
    #[inline(never)]
    fn dereference(&mut self, host: &mut dyn Host, at: &mut At) -> Done<Value> {
        match self.term(host, at)? {
            Value::Ref(to) => match self.read_ref(host, to)? {
                path @ Value::Path { .. } => self.follow(host, path),
                Value::None => Err(Error::Kind),
                value => Ok(value),
            },
            Value::Str(blob) => {
                let mut scope = at.scope;
                let mut from = blob.at as usize;
                let end = from + blob.len();
                while from < end && matches!(self.bytes[from], b'\\' | b'^') {
                    scope = if self.bytes[from] == b'\\' { ROOT } else { self.nodes[scope as usize].parent };
                    from += 1;
                }
                for part in 0.. {
                    let mut name = *b"____";
                    let len = self.bytes[from..end].iter().position(|&byte| byte == b'.').unwrap_or(end - from);
                    if len > 4 || len == 0 {
                        return Err(Error::NotFound);
                    }
                    name[..len].copy_from_slice(&self.bytes[from..from + len]);
                    // The first is looked for further up too.
                    let mut found = self.child(scope, &name);
                    while part == 0 && found.is_none() && scope != ROOT {
                        scope = self.nodes[scope as usize].parent;
                        found = self.child(scope, &name);
                    }
                    scope = self.real(found.ok_or(Error::NotFound)?);
                    from += len + 1;
                    if from >= end {
                        break;
                    }
                }
                self.read_node(host, scope)
            }
            value => Ok(value),
        }
    }

    #[inline(never)]
    fn extended(&mut self, host: &mut dyn Host, at: &mut At) -> Done<Value> {
        match self.byte(at)? {
            0x12 => {
                // Whether there is such a name, and a reference to it.
                let mut ahead = *at;
                let found = if is_name_start(self.peek(at)?) {
                    let path = self.path(&mut ahead)?;
                    match self.resolve(at.table, &path, at.scope) {
                        Ok(id) => Some(Value::Ref(Ref::Node(id))),
                        Err(_) => None,
                    }
                } else {
                    Some(self.sized(host, &mut ahead)?).filter(|&value| {
                        !matches!(value, Value::Ref(Ref::Slot(call, slot)) if self.calls[usize::from(call)][usize::from(slot)] == Value::None)
                    })
                };
                at.at = ahead.at;
                let target = self.target(host, at)?;
                if let Some(value) = found {
                    self.put(host, target, value)?;
                }
                Ok(Value::Int(if found.is_some() { self.mask() } else { 0 }))
            }
            code @ (0x21 | 0x22) => {
                let time = self.term_integer(host, at)?.saturating_mul(if code == 0x22 { 1000 } else { 1 });
                self.waited = self.waited.saturating_add(time);
                if self.waited > PATIENCE {
                    return Err(Error::Endless);
                }
                host.wait(time);
                Ok(Value::None)
            }
            // Only one method runs at a time, so a mutex is always free.
            0x23 => {
                self.sized(host, at)?;
                self.take(at, 2)?;
                Ok(Value::Int(0))
            }
            0x24 | 0x26 | 0x27 => {
                self.sized(host, at)?;
                Ok(Value::None)
            }
            // Nobody else is there to signal an event: the wait is over at once.
            0x25 => {
                self.sized(host, at)?;
                self.term_integer(host, at)?;
                Ok(Value::Int(0))
            }
            code @ (0x28 | 0x29) => {
                let number = self.term_integer(host, at)?;
                let (from, to) = if code == 0x28 { (16, 10) } else { (10, 16) };
                let (mut left, mut unit, mut result) = (number, 1u64, 0u64);
                while left > 0 {
                    if left % from > 9 {
                        return Err(Error::Range);
                    }
                    result = result.wrapping_add((left % from).wrapping_mul(unit));
                    (left, unit) = (left / from, unit.wrapping_mul(to));
                }
                let result = Value::Int(result & self.mask());
                let target = self.target(host, at)?;
                self.put(host, target, result)?;
                Ok(result)
            }
            0x30 => Ok(Value::Int(2)),
            0x31 => Ok(Value::Int(0)),
            0x32 => Err(Error::Fatal),
            0x33 => Ok(Value::Int(host.clock() & self.mask())),
            code => Err(Error::Opcode(0x5b00 | u16::from(code))),
        }
    }

    // ---- Fields of regions ------------------------------------------------------------------

    /// The space of a region, that of PCI with its function.
    #[inline(never)]
    fn space(&mut self, host: &mut dyn Host, region: Id) -> Done<(Space, u64, u64)> {
        if let Kind::Later { space, table, at } = self.nodes[region as usize].kind {
            let (scope, end) = (self.parent(region), self.table(table).len());
            let mut at = At { table, call: CALLS as u8 - 2, scope, at: at as usize, end };
            let (base, len) = (self.term_integer(host, &mut at)?, self.term_integer(host, &mut at)?);
            self.nodes[region as usize].kind = Kind::Region { space, base, len };
        }
        let Kind::Region { space, base, len } = self.nodes[region as usize].kind else { return Err(Error::Kind) };
        let space = match space {
            0 => Space::Memory,
            1 => Space::Io,
            2 => {
                let mut device = self.nodes[region as usize].parent;
                while !self.is_device(device) {
                    if device == ROOT {
                        return Err(Error::NotFound);
                    }
                    device = self.nodes[device as usize].parent;
                }
                let (bus, slot, function) = self.pci_function(host, device)?;
                Space::Pci { bus, device: slot, function }
            }
            3 => Space::Controller,
            _ => return Err(Error::Denied),
        };
        Ok((space, base, len))
    }

    /// Where a device of the tree is on the PCI buses: its `_ADR` on the bus
    /// behind its parent, which begins with a host bridge's `_BBN`.
    fn pci_function(&mut self, host: &mut dyn Host, device: Id) -> Done<(u8, u8, u8)> {
        let mut way = [ROOT; 8];
        let mut count = 0;
        let mut at = device;
        let mut bus = loop {
            if at == ROOT || count == way.len() {
                return Err(Error::NotFound);
            }
            if self.child(at, b"_BBN").is_some() || self.nodes[self.parent(at) as usize].name == *b"_SB_" {
                break match self.child(at, b"_BBN") {
                    Some(id) => {
                        let value = self.inner(host, id)?;
                        self.integer(host, value)? as u8
                    }
                    None => 0,
                };
            }
            way[count] = at;
            count += 1;
            at = self.parent(at);
        };
        let mut found = None;
        for index in (0..count).rev() {
            if let Some((bridge, function)) = found {
                // The bus behind the bridge before.
                bus = host.read(Space::Pci { bus, device: bridge, function }, 0x19, 1)? as u8;
                if bus == 0 {
                    return Err(Error::NotFound);
                }
            }
            let id = self.child(way[index], b"_ADR").ok_or(Error::NotFound)?;
            let value = self.inner(host, id)?;
            let address = self.integer(host, value)?;
            if address >> 16 > 31 || address & 0xffff > 7 {
                return Err(Error::Range);
            }
            found = Some(((address >> 16) as u8, address as u8));
        }
        // The host bridge itself.
        let (slot, function) = found.unwrap_or((0, 0));
        Ok((bus, slot, function))
    }

    /// A name's value in the middle of a run: a method is called one deeper
    /// than any that waits for it.
    fn inner(&mut self, host: &mut dyn Host, id: Id) -> Done<Value> {
        let id = self.real(id);
        match self.nodes[id as usize].kind {
            Kind::Method { args: 0, .. } => {
                let saved = self.result;
                let value = self.call(host, id, [Value::None; SLOTS - ARG], CALLS as u8 - 2)?;
                self.result = saved;
                Ok(value)
            }
            _ => self.read_node(host, id),
        }
    }

    /// The width of one access, in bits.
    fn access(field: &Field) -> Done<u32> {
        match field.flags & 0xf {
            0 | 1 | 5 => Ok(8),
            2 => Ok(16),
            3 => Ok(32),
            4 => Ok(64),
            _ => Err(Error::Kind),
        }
    }

    #[inline(never)]
    fn read_field(&mut self, host: &mut dyn Host, field: Field, id: Id) -> Done<Value> {
        self.enter()?;
        let whole = field.bits <= self.int_bits();
        let bytes = field.bits.div_ceil(8) as usize;
        let blob = self.room_for_bytes(bytes.max(8), true)?;
        let width = Self::access(&field)?;
        let (mut done, mut at) = (0, field.bit / width * width);
        while done < field.bits {
            self.step()?;
            let value = self.unit(host, &field, id, at, width, None)?;
            let skip = (field.bit + done) - at;
            let count = (width - skip).min(field.bits - done);
            for index in 0..count {
                let bit = done + index;
                self.bytes[(blob.at + bit / 8) as usize] |= ((value >> (skip + index) & 1) as u8) << (bit % 8);
            }
            done += count;
            at += width;
        }
        self.depth -= 1;
        if whole {
            return Ok(Value::Int(little(&self.bytes[blob.at as usize..][..8])));
        }
        Ok(Value::Buf(Blob { len: bytes as u32, ..blob }))
    }

    #[inline(never)]
    fn write_field(&mut self, host: &mut dyn Host, field: Field, id: Id, value: Value) -> Done<()> {
        self.enter()?;
        let value = match self.follow(host, value)? {
            value @ (Value::Str(_) | Value::Buf(_)) => value,
            value => {
                let number = self.integer(host, value)?;
                Value::Buf(self.new_bytes(&number.to_le_bytes(), true)?)
            }
        };
        let (Value::Str(from) | Value::Buf(from)) = value else { return Err(Error::Kind) };
        let width = Self::access(&field)?;
        let (mut done, mut at) = (0, field.bit / width * width);
        while done < field.bits {
            self.step()?;
            let skip = (field.bit + done) - at;
            let count = (width - skip).min(field.bits - done);
            let mut word = match field.flags >> 5 & 3 {
                _ if count == width => 0,
                0 => self.unit(host, &field, id, at, width, None)?,
                1 => u64::MAX,
                _ => 0,
            };
            for index in 0..count {
                let bit = done + index;
                let set = bit / 8 < from.len && self.bytes[(from.at + bit / 8) as usize] >> (bit % 8) & 1 != 0;
                word = word & !(1 << (skip + index)) | u64::from(set) << (skip + index);
            }
            self.unit(host, &field, id, at, width, Some(word))?;
            done += count;
            at += width;
        }
        self.depth -= 1;
        Ok(())
    }

    /// Fields reached through fields count as terms inside terms.
    fn enter(&mut self) -> Done<()> {
        self.depth += 1;
        if self.depth > DEPTH { Err(Error::Depth) } else { Ok(()) }
    }

    /// Read, or write, the `width` bits of a field's region at bit `at`.
    #[inline(never)]
    fn unit(&mut self, host: &mut dyn Host, field: &Field, id: Id, at: u32, width: u32, value: Option<u64>) -> Done<u64> {
        let bytes = u64::from(width / 8);
        let offset = u64::from(at / 8);
        if field.data != 0 {
            // The index, and then whatever is there.
            if field.data == id || field.from == id {
                return Err(Error::Depth);
            }
            self.store(host, Ref::Node(field.from), Value::Int(offset), false)?;
            return match value {
                Some(value) => self.store(host, Ref::Node(field.data), Value::Int(value), false).map(|()| 0),
                None => self.integer(host, Value::Ref(Ref::Node(field.data))),
            };
        }
        if field.bank != 0 {
            if field.bank == id {
                return Err(Error::Depth);
            }
            self.store(host, Ref::Node(field.bank), Value::Int(field.value.into()), false)?;
        }
        let (space, base, len) = self.space(host, field.from)?;
        if offset.checked_add(bytes).is_none_or(|end| end > len) {
            return Err(Error::Range);
        }
        let address = base.checked_add(offset).ok_or(Error::Range)?;
        match value {
            Some(value) => {
                let value = if width == 64 { value } else { value & ((1 << width) - 1) };
                host.write(space, address, bytes as u8, value).map(|()| 0)
            }
            None => host.read(space, address, bytes as u8),
        }
    }
}

/// A path as it is written: where its names are.
struct Path {
    root: bool,
    up: u16,
    count: u8,
    at: usize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Form {
    /// Where a string is wanted and something else is there.
    Implicit,
    Hex,
    Decimal,
}

/// Up to eight bytes, the lowest first.
fn little(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |value, &byte| value << 8 | u64::from(byte))
}

/// `bits` (1 to 64) from bit `bit` (0 to 7) on.
fn take_bits(raw: &[u8; 9], bit: u32, bits: u32) -> u64 {
    let mut wide = [0; 16];
    wide[..9].copy_from_slice(raw);
    let value = (u128::from_le_bytes(wide) >> bit) as u64;
    if bits == 64 { value } else { value & ((1 << bits) - 1) }
}

/// The length of a resource template without its end tag.
fn resources(bytes: &[u8]) -> Done<usize> {
    let mut at = 0;
    while let Some(&tag) = bytes.get(at) {
        if tag >> 3 == 0x0f {
            return Ok(at);
        }
        at += if tag & 0x80 == 0 {
            1 + usize::from(tag & 7)
        } else {
            let [low, high] = *bytes.get(at + 1..at + 3).ok_or(Error::Truncated)? else { return Err(Error::Truncated) };
            3 + usize::from(u16::from_le_bytes([low, high]))
        };
    }
    if bytes.is_empty() { Ok(0) } else { Err(Error::Truncated) }
}

/// The number a compressed id such as `PNP0C0A` stands for.
pub const fn eisa_id(id: &[u8; 7]) -> u32 {
    const fn digit(byte: u8) -> u32 {
        match byte {
            b'0'..=b'9' => (byte - b'0') as u32,
            _ => (byte - b'A') as u32 + 10,
        }
    }
    let letters = ((id[0] - 0x40) as u32) << 10 | ((id[1] - 0x40) as u32) << 5 | (id[2] - 0x40) as u32;
    let number = digit(id[3]) << 12 | digit(id[4]) << 8 | digit(id[5]) << 4 | digit(id[6]);
    (letters << 16 | number).swap_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{boxed::Box, format, string::String, vec, vec::Vec};

    type Small = Vm<'static, 512, 16384, 512>;

    fn leak(bytes: Vec<u8>) -> &'static [u8] {
        Box::leak(bytes.into_boxed_slice())
    }

    fn from_hex(text: &str) -> &'static [u8] {
        let digits: Vec<u8> = text.chars().filter_map(|c| c.to_digit(16)).map(|digit| digit as u8).collect();
        leak(digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect())
    }

    /// A page of memory, and a clock that goes on by itself.
    struct Machine {
        memory: [u8; 0x1000],
        time: u64,
        waited: u64,
    }

    impl Machine {
        fn new() -> Self {
            Self { memory: [0; 0x1000], time: 0, waited: 0 }
        }
    }

    impl Host for Machine {
        fn read(&mut self, space: Space, at: u64, bytes: u8) -> Done<u64> {
            let Space::Memory = space else { return Err(Error::Denied) };
            let at = usize::try_from(at).ok().and_then(|at| at.checked_sub(0x1_0000)).ok_or(Error::Denied)?;
            let mut value = [0; 8];
            value[..bytes.into()].copy_from_slice(self.memory.get(at..at + usize::from(bytes)).ok_or(Error::Denied)?);
            Ok(u64::from_le_bytes(value))
        }
        fn write(&mut self, space: Space, at: u64, bytes: u8, value: u64) -> Done<()> {
            self.read(space, at, bytes)?;
            let at = at as usize - 0x1_0000;
            self.memory[at..at + usize::from(bytes)].copy_from_slice(&value.to_le_bytes()[..bytes.into()]);
            Ok(())
        }
        fn wait(&mut self, microseconds: u64) {
            self.waited += microseconds;
        }
        fn clock(&mut self) -> u64 {
            self.time += 10;
            self.time
        }
    }

    fn started(code: &'static [u8], host: &mut Machine) -> Box<Small> {
        let mut vm: Box<Small> = Box::new(Small::EMPTY);
        vm.start(2).unwrap();
        vm.load(host, code).unwrap();
        vm
    }

    /// A value as `operators.expected` has it.
    fn shown(vm: &mut Small, host: &mut Machine, value: Value) -> String {
        match value {
            Value::Int(number) => format!("{number:016X}"),
            Value::Str(_) => format!("\"{}\"", String::from_utf8_lossy(vm.text(value).unwrap())),
            Value::Buf(_) => vm.text(value).unwrap().iter().fold(String::from("BUF"), |all, byte| format!("{all} {byte:02X}")),
            Value::Pkg(_) => {
                let count = vm.elements(value).unwrap();
                (0..count).fold(format!("pkg {count}"), |all, n| {
                    let element = vm.element(host, value, n).unwrap();
                    format!("{all} {}", shown(vm, host, element))
                })
            }
            other => format!("{other:?}"),
        }
    }

    fn operators() -> (Box<Small>, Machine) {
        let mut host = Machine::new();
        let vm = started(&from_hex(include_str!("../../scripts/acpi/operators.aml.hex"))[36..], &mut host);
        assert_eq!((vm.loaded().left_out, vm.loaded().first), (0, None));
        (vm, host)
    }

    /// Each method on a machine that ran no other, as ACPICA was asked.
    #[test]
    fn it_computes_what_acpicas_own_interpreter_does() {
        let mut count = 0;
        for line in include_str!("../../scripts/acpi/operators.expected").lines() {
            let (name, expected) = line.split_once(' ').unwrap();
            let (mut vm, mut host) = operators();
            let value = vm.evaluate(&mut host, ROOT, name.as_bytes().try_into().unwrap(), &[]).unwrap_or_else(|why| panic!("{name}: {why:?}"));
            assert_eq!(shown(&mut vm, &mut host, value), expected, "{name}");
            count += 1;
        }
        assert_eq!(count, 63);
    }

    /// Where the two differ, and why.
    #[test]
    fn where_acpica_does_otherwise() {
        for (name, expected) in [
            // It puts the reference itself into the package, which then
            // holds itself.
            (b"TA48", "pkg 3 0000000000000001 0000000000000002 0000000000000001"),
            // It leaves the end tag's checksum out; both forms are valid.
            (b"TA54", "BUF 22 20 00 47 01 62 00 62 00 00 01 79 38"),
            // It writes 0x before each byte since 2021.
            (b"TA63", "\"n01 AB\""),
            // It takes no expressions in a package.
            (b"TA66", "pkg 3 000000000000002A 0000000000000000 \"0\""),
        ] {
            let (mut vm, mut host) = operators();
            let value = vm.evaluate(&mut host, ROOT, name, &[]).unwrap();
            assert_eq!(shown(&mut vm, &mut host, value), expected);
        }
    }

    /// Nothing is left behind however often something is asked.
    #[test]
    fn asking_again_and_again_takes_no_room() {
        let (mut vm, mut host) = operators();
        for name in [b"TA07", b"TA09", b"TA35", b"TA48", b"TA45"] {
            let mut before = None;
            for round in 0..200 {
                vm.evaluate(&mut host, ROOT, name, &[]).unwrap();
                if round == 10 {
                    before = Some((vm.bytes_low, vm.cells_low, vm.node_count));
                }
            }
            assert_eq!(before, Some((vm.bytes_low, vm.cells_low, vm.node_count)), "{}", String::from_utf8_lossy(name));
        }
    }

    /// `Method (NAME) { body }`
    fn method(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut code = vec![0x14, 0x40 | (body.len() + 7) as u8 & 0xf, ((body.len() + 7) >> 4) as u8];
        code.extend(name);
        code.push(0);
        code.extend(body);
        code
    }

    #[test]
    fn a_program_that_never_ends_is_stopped() {
        // While (One) {}, and one that calls itself, and one that sleeps.
        let mut code = method(b"LOOP", &[0xa2, 0x03, 0x01, 0xa3]);
        code.extend(method(b"SELF", b"SELF"));
        code.extend(method(b"SLOW", &[0xa2, 0x07, 0x01, 0x5b, 0x22, 0x0b, 0x00, 0x04]));
        code.extend(method(b"FINE", &[0xa4, 0x0a, 0x2a]));
        let mut host = Machine::new();
        let mut vm = started(leak(code), &mut host);
        assert_eq!(vm.evaluate(&mut host, ROOT, b"LOOP", &[]), Err(Error::Endless));
        assert_eq!(vm.evaluate(&mut host, ROOT, b"SELF", &[]), Err(Error::Depth));
        host.waited = 0;
        assert!(vm.evaluate(&mut host, ROOT, b"SLOW", &[]).is_err());
        assert!(host.waited <= PATIENCE, "{}", host.waited);
        assert_eq!(vm.number(&mut host, ROOT, b"FINE", &[]), Ok(42));
    }

    #[test]
    fn what_the_host_refuses_ends_the_program_only() {
        // OperationRegion (OUTS, SystemMemory, 0x100, 4), Field { FLD, 8 }.
        let mut code = b"\x5b\x80OUTS\x00\x0b\x00\x01\x0a\x04\x5b\x81\x0bOUTS\x01FLD_\x08".to_vec();
        code.extend(method(b"READ", b"\xa4FLD_"));
        code.extend(method(b"FINE", &[0xa4, 0x0a, 0x2a]));
        let mut host = Machine::new();
        let mut vm = started(leak(code), &mut host);
        assert_eq!(vm.loaded().left_out, 0);
        assert_eq!(vm.evaluate(&mut host, ROOT, b"READ", &[]), Err(Error::Denied));
        assert_eq!(vm.number(&mut host, ROOT, b"FINE", &[]), Ok(42));
    }

    /// A definition with an error costs itself, not those after it.
    #[test]
    fn a_table_is_read_past_an_error() {
        let mut code = b"\x08GOOD\x01\x08BAD_NONE\x08MORE\x0a\x07".to_vec();
        code.extend(method(b"FINE", b"\xa4MORE"));
        let mut host = Machine::new();
        let mut vm = started(leak(code), &mut host);
        assert_eq!(vm.loaded().left_out, 1);
        assert_eq!(vm.number(&mut host, ROOT, b"FINE", &[]), Ok(7));
    }

    /// Whatever stands in a table, and whoever asks for whatever name in it:
    /// it ends, and the interpreter can be asked again.
    #[test]
    fn damaged_tables_do_no_harm() {
        let whole = &from_hex(include_str!("../../scripts/acpi/operators.aml.hex"))[36..];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        for round in 0..400 {
            let mut code = whole.to_vec();
            for _ in 0..1 + round % 5 {
                let at = random() % code.len();
                code[at] = random() as u8;
            }
            if round % 7 == 0 {
                code.truncate(random() % code.len());
            }
            let mut host = Machine::new();
            let mut vm = started(leak(code), &mut host);
            let ids: Vec<Id> = vm.ids().collect();
            for id in ids {
                let (name, of) = (vm.name(id), vm.parent(id));
                if vm.evaluate(&mut host, of, &name, &[1, 2]).is_ok_and(|value| vm.elements(value).is_some()) {
                    let _ = vm.element(&mut host, vm.result, 0);
                }
            }
        }
    }
}
