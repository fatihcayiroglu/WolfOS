//! A bounded, read-only reader for ACPI Machine Language and a small,
//! fail-closed method evaluator (ADR-0300).
//!
//! Two parts, neither of which touches hardware:
//!
//! - [`for_each_object`] walks a DSDT or SSDT's definition blocks and
//!   reports every device, named data object and method with its full
//!   path. It understands the namespace-level opcodes a firmware table
//!   holds; anything else stops the walk with an error, so a caller never
//!   acts on a namespace it could not read whole.
//! - [`evaluate`] runs one method over integers, buffers and buffer fields
//!   only: no operation region, field unit, method call, mutex, notify or
//!   global store. A method that needs anything else returns
//!   [`AmlError::Unsupported`] and its result is not used. Execution is
//!   bounded in steps, depth and buffer size.
//!
//! Opcode values are from ACPICA's `amlcode.h` and resource descriptor
//! layouts from `amlresrc.h`, `aclocal.h` and `acrestyp.h` (Linux 6.12,
//! saved under `refs/linux-v6.12/`). No code is copied.

/// Why AML could not be read or a method could not be evaluated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AmlError {
    /// The bytes end inside an object, or a length runs past them.
    Truncated,
    /// An opcode or form this reader does not handle.
    Unsupported,
    /// A name path deeper than [`MAX_PATH`], or more parent prefixes than
    /// the scope has.
    BadName,
    /// Nesting, steps or storage past their bounds.
    Limit,
    /// The method did something AML forbids (an index past a buffer, a
    /// field on a non-buffer, a type mismatch).
    Fatal,
}

const ZERO_OP: u8 = 0x00;
const ONE_OP: u8 = 0x01;
const ALIAS_OP: u8 = 0x06;
const NAME_OP: u8 = 0x08;
const BYTE_PREFIX: u8 = 0x0a;
const WORD_PREFIX: u8 = 0x0b;
const DWORD_PREFIX: u8 = 0x0c;
const STRING_PREFIX: u8 = 0x0d;
const QWORD_PREFIX: u8 = 0x0e;
const SCOPE_OP: u8 = 0x10;
const BUFFER_OP: u8 = 0x11;
const PACKAGE_OP: u8 = 0x12;
const VAR_PACKAGE_OP: u8 = 0x13;
const METHOD_OP: u8 = 0x14;
const EXTERNAL_OP: u8 = 0x15;
const DUAL_NAME_PREFIX: u8 = 0x2e;
const MULTI_NAME_PREFIX: u8 = 0x2f;
const EXT_PREFIX: u8 = 0x5b;
const ROOT_PREFIX: u8 = 0x5c;
const PARENT_PREFIX: u8 = 0x5e;
const LOCAL0: u8 = 0x60;
const LOCAL7: u8 = 0x67;
const ARG0: u8 = 0x68;
const ARG6: u8 = 0x6e;
const STORE_OP: u8 = 0x70;
const AND_OP: u8 = 0x7b;
const OR_OP: u8 = 0x7d;
const NOT_OP: u8 = 0x80;
const CREATE_DWORD_FIELD_OP: u8 = 0x8a;
const LAND_OP: u8 = 0x90;
const LOR_OP: u8 = 0x91;
const LNOT_OP: u8 = 0x92;
const LEQUAL_OP: u8 = 0x93;
const IF_OP: u8 = 0xa0;
const ELSE_OP: u8 = 0xa1;
const NOOP_OP: u8 = 0xa3;
const RETURN_OP: u8 = 0xa4;
const ONES_OP: u8 = 0xff;
// Second bytes after EXT_PREFIX.
const EXT_MUTEX: u8 = 0x01;
const EXT_EVENT: u8 = 0x02;
const EXT_REGION: u8 = 0x80;
const EXT_FIELD: u8 = 0x81;
const EXT_DEVICE: u8 = 0x82;
const EXT_PROCESSOR: u8 = 0x83;
const EXT_POWER_RESOURCE: u8 = 0x84;
const EXT_THERMAL_ZONE: u8 = 0x85;
const EXT_INDEX_FIELD: u8 = 0x86;
const EXT_BANK_FIELD: u8 = 0x87;

/// Deepest name path read, in segments.
pub const MAX_PATH: usize = 16;
/// Deepest nesting of scopes, devices and other blocks walked.
const MAX_NESTING: usize = 32;

/// A full namespace path: segments from the root.
#[derive(Clone, Copy)]
pub struct Path {
    segments: [[u8; 4]; MAX_PATH],
    len: usize,
}

// Equal when the segments in use are; what lies past `len` is not part
// of the path.
impl PartialEq for Path {
    fn eq(&self, other: &Self) -> bool {
        self.segments() == other.segments()
    }
}

impl Eq for Path {}

impl Path {
    pub const ROOT: Path = Path { segments: [[0; 4]; MAX_PATH], len: 0 };

    pub fn segments(&self) -> &[[u8; 4]] {
        &self.segments[..self.len]
    }

    /// The last segment, if any.
    pub fn last(&self) -> Option<[u8; 4]> {
        self.segments().last().copied()
    }

    /// The path without its last segment.
    pub fn parent(&self) -> Option<Path> {
        let mut parent = *self;
        parent.len = parent.len.checked_sub(1)?;
        Some(parent)
    }

    fn push(&mut self, segment: [u8; 4]) -> Result<(), AmlError> {
        *self.segments.get_mut(self.len).ok_or(AmlError::BadName)? = segment;
        self.len += 1;
        Ok(())
    }

    /// This path with one more segment.
    #[cfg(test)]
    pub fn child(&self, segment: [u8; 4]) -> Option<Path> {
        let mut child = *self;
        child.push(segment).ok()?;
        Some(child)
    }
}

impl core::fmt::Debug for Path {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("\\")?;
        for (i, segment) in self.segments().iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            for &byte in segment {
                let c = if byte.is_ascii_graphic() { byte as char } else { '?' };
                core::fmt::Write::write_char(f, c)?;
            }
        }
        Ok(())
    }
}

/// A name string as encoded: how many scopes up it starts (or from the
/// root), and its segments.
#[derive(Clone, Copy)]
struct NameString {
    root: bool,
    parents: usize,
    segments: [[u8; 4]; MAX_PATH],
    count: usize,
}

impl NameString {
    /// The path this name declares when it appears in `scope`.
    fn resolve(&self, scope: &Path) -> Result<Path, AmlError> {
        let mut path = if self.root { Path::ROOT } else { *scope };
        path.len = path.len.checked_sub(self.parents).ok_or(AmlError::BadName)?;
        for &segment in &self.segments[..self.count] {
            path.push(segment)?;
        }
        Ok(path)
    }

    fn single(&self) -> Option<[u8; 4]> {
        (!self.root && self.parents == 0 && self.count == 1).then_some(self.segments[0])
    }
}

fn byte(aml: &[u8], at: usize) -> Result<u8, AmlError> {
    aml.get(at).copied().ok_or(AmlError::Truncated)
}

fn is_lead_char(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte == b'_'
}

/// A NameString at `at`: (name, bytes used).
fn name_string(aml: &[u8], at: usize) -> Result<(NameString, usize), AmlError> {
    let mut name = NameString { root: false, parents: 0, segments: [[0; 4]; MAX_PATH], count: 0 };
    let mut i = at;
    if byte(aml, i)? == ROOT_PREFIX {
        name.root = true;
        i += 1;
    } else {
        while byte(aml, i)? == PARENT_PREFIX {
            name.parents += 1;
            i += 1;
            if name.parents > MAX_PATH {
                return Err(AmlError::BadName);
            }
        }
    }
    let count = match byte(aml, i)? {
        ZERO_OP => {
            i += 1;
            0
        }
        DUAL_NAME_PREFIX => {
            i += 1;
            2
        }
        MULTI_NAME_PREFIX => {
            let count = usize::from(byte(aml, i + 1)?);
            if count == 0 {
                return Err(AmlError::BadName);
            }
            i += 2;
            count
        }
        lead if is_lead_char(lead) => 1,
        _ => return Err(AmlError::Unsupported),
    };
    if count > MAX_PATH {
        return Err(AmlError::BadName);
    }
    for n in 0..count {
        let segment: [u8; 4] = aml.get(i..i + 4).ok_or(AmlError::Truncated)?.try_into().unwrap();
        if !is_lead_char(segment[0])
            || !segment[1..].iter().all(|&b| is_lead_char(b) || b.is_ascii_digit())
        {
            return Err(AmlError::BadName);
        }
        name.segments[n] = segment;
        i += 4;
    }
    name.count = count;
    Ok((name, i - at))
}

/// A PkgLength at `at`: (length, bytes used). The length counts its own
/// bytes, as the specification defines it.
fn pkg_length(aml: &[u8], at: usize) -> Result<(usize, usize), AmlError> {
    let lead = byte(aml, at)?;
    let follow = usize::from(lead >> 6);
    if follow == 0 {
        return Ok((usize::from(lead & 0x3f), 1));
    }
    if lead & 0x30 != 0 {
        return Err(AmlError::Unsupported);
    }
    let mut length = usize::from(lead & 0x0f);
    for n in 0..follow {
        length |= usize::from(byte(aml, at + 1 + n)?) << (4 + 8 * n);
    }
    Ok((length, 1 + follow))
}

/// The end of a package that starts with a PkgLength at `at`, checked
/// against `limit`.
fn package_end(aml: &[u8], at: usize, limit: usize) -> Result<(usize, usize), AmlError> {
    let (length, used) = pkg_length(aml, at)?;
    if length < used {
        return Err(AmlError::Truncated);
    }
    let end = at.checked_add(length).ok_or(AmlError::Truncated)?;
    if end > limit {
        return Err(AmlError::Truncated);
    }
    Ok((end, used))
}

/// A constant integer at `at`, if there is one: (value, bytes used).
fn const_integer(aml: &[u8], at: usize) -> Result<Option<(u64, usize)>, AmlError> {
    let read = |n: usize| -> Result<u64, AmlError> {
        let bytes = aml.get(at + 1..at + 1 + n).ok_or(AmlError::Truncated)?;
        Ok(bytes.iter().rev().fold(0u64, |acc, &b| acc << 8 | u64::from(b)))
    };
    Ok(Some(match byte(aml, at)? {
        ZERO_OP => (0, 1),
        ONE_OP => (1, 1),
        ONES_OP => (u64::MAX, 1),
        BYTE_PREFIX => (read(1)?, 2),
        WORD_PREFIX => (read(2)?, 3),
        DWORD_PREFIX => (read(4)?, 5),
        QWORD_PREFIX => (read(8)?, 9),
        _ => return Ok(None),
    }))
}

/// The length of one DataRefObject at `at`: a constant, a string, a
/// buffer or a package. Anything else is unsupported here.
fn data_object_len(aml: &[u8], at: usize, limit: usize) -> Result<usize, AmlError> {
    if let Some((_, used)) = const_integer(aml, at)? {
        return Ok(used);
    }
    match byte(aml, at)? {
        STRING_PREFIX => {
            let rest = aml.get(at + 1..limit).ok_or(AmlError::Truncated)?;
            let nul = rest.iter().position(|&b| b == 0).ok_or(AmlError::Truncated)?;
            Ok(nul + 2)
        }
        BUFFER_OP | PACKAGE_OP | VAR_PACKAGE_OP => {
            let (end, _) = package_end(aml, at + 1, limit)?;
            Ok(end - at)
        }
        _ => Err(AmlError::Unsupported),
    }
}

/// A TermArg that a namespace-level object carries (a region's offset or
/// length). Only a constant is read: a name could be a method call whose
/// arguments follow, which this walk cannot size. Returns its length.
fn simple_term_len(aml: &[u8], at: usize) -> Result<usize, AmlError> {
    match const_integer(aml, at)? {
        Some((_, used)) => Ok(used),
        None => Err(AmlError::Unsupported),
    }
}

/// One object the namespace walk found.
#[derive(Clone, Copy, Debug)]
pub enum Object<'a> {
    /// `Device (...)`. Its contents are reported as their own objects.
    Device,
    /// `Name (..., data)`: the DataRefObject's bytes, from its opcode.
    Name(&'a [u8]),
    /// `Method (...)`: argument count and body.
    Method { args: u8, body: &'a [u8] },
    /// Anything else declared: a region, a field's names, a mutex, an
    /// external, an alias, a processor, a power resource, a thermal zone.
    Other,
}

/// What a walk callback asks next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Walk {
    Continue,
    Stop,
}

/// Walk one definition block (the bytes after a DSDT or SSDT header) and
/// call `visit` for every object, with its full path, in table order.
/// Names declared inside a conditional (`If`/`Else` at namespace level)
/// are not reported, and the block's report says that one was seen.
/// Returns whether any conditional block was skipped.
pub fn for_each_object<'a>(
    aml: &'a [u8],
    visit: &mut impl FnMut(&Path, Object<'a>) -> Walk,
) -> Result<bool, AmlError> {
    let mut skipped = false;
    walk_terms(aml, 0, aml.len(), &Path::ROOT, 0, visit, &mut skipped).map(|_| skipped)
}

fn walk_terms<'a>(
    aml: &'a [u8],
    mut at: usize,
    end: usize,
    scope: &Path,
    depth: usize,
    visit: &mut impl FnMut(&Path, Object<'a>) -> Walk,
    skipped: &mut bool,
) -> Result<Walk, AmlError> {
    if depth > MAX_NESTING {
        return Err(AmlError::Limit);
    }
    while at < end {
        let op = byte(aml, at)?;
        let report = |visit: &mut dyn FnMut(&Path, Object<'a>) -> Walk, path: &Path, object| visit(path, object);
        match op {
            SCOPE_OP => {
                let (block_end, used) = package_end(aml, at + 1, end)?;
                let (name, name_len) = name_string(aml, at + 1 + used)?;
                let path = name.resolve(scope)?;
                let body = at + 1 + used + name_len;
                if walk_terms(aml, body, block_end, &path, depth + 1, visit, skipped)? == Walk::Stop {
                    return Ok(Walk::Stop);
                }
                at = block_end;
            }
            NAME_OP => {
                let (name, name_len) = name_string(aml, at + 1)?;
                let path = name.resolve(scope)?;
                let data = at + 1 + name_len;
                let len = data_object_len(aml, data, end)?;
                if report(visit, &path, Object::Name(&aml[data..data + len])) == Walk::Stop {
                    return Ok(Walk::Stop);
                }
                at = data + len;
            }
            METHOD_OP => {
                let (block_end, used) = package_end(aml, at + 1, end)?;
                let (name, name_len) = name_string(aml, at + 1 + used)?;
                let path = name.resolve(scope)?;
                let flags_at = at + 1 + used + name_len;
                let flags = byte(aml, flags_at)?;
                if flags_at + 1 > block_end {
                    return Err(AmlError::Truncated);
                }
                let object =
                    Object::Method { args: flags & 7, body: &aml[flags_at + 1..block_end] };
                if report(visit, &path, object) == Walk::Stop {
                    return Ok(Walk::Stop);
                }
                at = block_end;
            }
            EXTERNAL_OP => {
                let (_, name_len) = name_string(aml, at + 1)?;
                at += 1 + name_len + 2;
            }
            ALIAS_OP => {
                let (_, first) = name_string(aml, at + 1)?;
                let (name, second) = name_string(aml, at + 1 + first)?;
                let path = name.resolve(scope)?;
                if report(visit, &path, Object::Other) == Walk::Stop {
                    return Ok(Walk::Stop);
                }
                at += 1 + first + second;
            }
            IF_OP => {
                // A conditional definition: whether its names exist
                // depends on evaluation, so none of them is reported, nor
                // those of an Else that follows it.
                let (mut block_end, _) = package_end(aml, at + 1, end)?;
                if block_end < end && byte(aml, block_end)? == ELSE_OP {
                    block_end = package_end(aml, block_end + 1, end)?.0;
                }
                *skipped = true;
                at = block_end;
            }
            NOOP_OP => at += 1,
            EXT_PREFIX => {
                let ext = byte(aml, at + 1)?;
                match ext {
                    EXT_DEVICE | EXT_PROCESSOR | EXT_POWER_RESOURCE | EXT_THERMAL_ZONE => {
                        let (block_end, used) = package_end(aml, at + 2, end)?;
                        let (name, name_len) = name_string(aml, at + 2 + used)?;
                        let path = name.resolve(scope)?;
                        let mut body = at + 2 + used + name_len;
                        // Fixed data after the name: ProcID, PblkAddr,
                        // PblkLen; SystemLevel, ResourceOrder.
                        body += match ext {
                            EXT_PROCESSOR => 6,
                            EXT_POWER_RESOURCE => 3,
                            _ => 0,
                        };
                        if body > block_end {
                            return Err(AmlError::Truncated);
                        }
                        let object = if ext == EXT_DEVICE { Object::Device } else { Object::Other };
                        if report(visit, &path, object) == Walk::Stop {
                            return Ok(Walk::Stop);
                        }
                        if walk_terms(aml, body, block_end, &path, depth + 1, visit, skipped)? == Walk::Stop {
                            return Ok(Walk::Stop);
                        }
                        at = block_end;
                    }
                    EXT_REGION => {
                        let (name, name_len) = name_string(aml, at + 2)?;
                        let path = name.resolve(scope)?;
                        let mut i = at + 2 + name_len + 1;
                        i += simple_term_len(aml, i)?;
                        i += simple_term_len(aml, i)?;
                        if report(visit, &path, Object::Other) == Walk::Stop {
                            return Ok(Walk::Stop);
                        }
                        at = i;
                    }
                    EXT_FIELD | EXT_INDEX_FIELD | EXT_BANK_FIELD => {
                        // The field's unit names are not reported: none of
                        // them may be read or written by this reader.
                        let (block_end, _) = package_end(aml, at + 2, end)?;
                        at = block_end;
                    }
                    EXT_MUTEX => {
                        let (name, name_len) = name_string(aml, at + 2)?;
                        let path = name.resolve(scope)?;
                        if report(visit, &path, Object::Other) == Walk::Stop {
                            return Ok(Walk::Stop);
                        }
                        at += 2 + name_len + 1;
                    }
                    EXT_EVENT => {
                        let (name, name_len) = name_string(aml, at + 2)?;
                        let path = name.resolve(scope)?;
                        if report(visit, &path, Object::Other) == Walk::Stop {
                            return Ok(Walk::Stop);
                        }
                        at += 2 + name_len;
                    }
                    _ => return Err(AmlError::Unsupported),
                }
            }
            _ => return Err(AmlError::Unsupported),
        }
    }
    if at != end {
        return Err(AmlError::Truncated);
    }
    Ok(Walk::Continue)
}

/// An EISA ID as AML encodes it in a DWord (`EISAID ("PNP0A08")`).
pub const fn eisa_id(id: &[u8; 7]) -> u32 {
    const fn hex(c: u8) -> u32 {
        (if c <= b'9' { c - b'0' } else { c - b'A' + 10 }) as u32
    }
    let value = ((id[0] - 0x40) as u32) << 26
        | ((id[1] - 0x40) as u32) << 21
        | ((id[2] - 0x40) as u32) << 16
        | hex(id[3]) << 12
        | hex(id[4]) << 8
        | hex(id[5]) << 4
        | hex(id[6]);
    value.swap_bytes()
}

/// What a `_HID` or `_CID` Name holds, compared with an EISA ID: an
/// integer equal to its encoding, or the string itself.
pub fn names_id(data: &[u8], id: &[u8; 7]) -> bool {
    if let Ok(Some((value, used))) = const_integer(data, 0) {
        return used == data.len() && value == u64::from(eisa_id(id));
    }
    data.first() == Some(&STRING_PREFIX) && data.get(1..8) == Some(&id[..]) && data.get(8) == Some(&0)
}

/// The integer a Name holds, if it is a constant.
pub fn name_integer(data: &[u8]) -> Option<u64> {
    match const_integer(data, 0) {
        Ok(Some((value, used))) if used == data.len() => Some(value),
        _ => None,
    }
}

/// The initializer bytes of a `Buffer` Name whose size is a constant and
/// equals its initializer's length.
pub fn name_buffer(data: &[u8]) -> Option<&[u8]> {
    if data.first() != Some(&BUFFER_OP) {
        return None;
    }
    let (end, used) = package_end(data, 1, data.len()).ok()?;
    if end != data.len() {
        return None;
    }
    let (size, size_len) = const_integer(data, 1 + used).ok()??;
    let bytes = data.get(1 + used + size_len..end)?;
    (size == bytes.len() as u64).then_some(bytes)
}

/// The bus range a host bridge's `_CRS` resource template declares: the
/// one Word, DWord or QWord address space descriptor of the bus number
/// type (ACPICA `ACPI_BUS_NUMBER_RANGE`). None when there is no such
/// descriptor, more than one, or the template is malformed.
pub fn bus_range(template: &[u8]) -> Option<(u8, u8)> {
    const LARGE: u8 = 0x80;
    const SMALL_NAME: u8 = 0x78;
    const SMALL_LEN: u8 = 0x07;
    const END_TAG: u8 = 0x78;
    const ADDRESS32: u8 = 0x87;
    const ADDRESS16: u8 = 0x88;
    const ADDRESS64: u8 = 0x8a;
    const BUS_NUMBER_RANGE: u8 = 0x02;
    let mut found = None;
    let mut at = 0;
    loop {
        let tag = *template.get(at)?;
        if tag & LARGE == 0 {
            let len = usize::from(tag & SMALL_LEN);
            if tag & SMALL_NAME == END_TAG {
                return found.map(|range: Option<(u8, u8)>| range).flatten();
            }
            at += 1 + len;
            continue;
        }
        let len = usize::from(u16::from_le_bytes(template.get(at + 1..at + 3)?.try_into().ok()?));
        let body = template.get(at + 3..at + 3 + len)?;
        let width = match tag {
            ADDRESS16 => 2,
            ADDRESS32 => 4,
            ADDRESS64 => 8,
            _ => 0,
        };
        if width != 0 && *body.first()? == BUS_NUMBER_RANGE {
            if found.is_some() || body.len() < 3 + 5 * width {
                return None;
            }
            let field = |n: usize| -> u64 {
                body[3 + n * width..3 + (n + 1) * width].iter().rev().fold(0, |acc, &b| acc << 8 | u64::from(b))
            };
            let (min, max) = (field(1), field(2));
            found = Some((min <= max && max <= 0xff).then(|| (min as u8, max as u8)));
        }
        at += 3 + len;
    }
}

/// Most apertures one host bridge's `_CRS` may declare.
pub const MAX_APERTURES: usize = 8;

/// What an aperture forwards.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApertureKind {
    Memory,
    Io,
}

/// One range a host bridge forwards to its buses (ADR-0312), inclusive,
/// in the CPU's address space, which here is also the bus address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Aperture {
    pub kind: ApertureKind,
    pub min: u64,
    pub max: u64,
}

/// The memory and I/O ranges a host bridge's `_CRS` resource template
/// declares it produces (ADR-0312): each Word, DWord or QWord address
/// space descriptor of the memory or I/O type with the producer flag
/// (`ACPI_RESOURCE_FLAG_PC` clear). Descriptors the bridge consumes, such
/// as the configuration ports, are skipped, and so is the bus number
/// descriptor (see [`bus_range`]).
///
/// None, so that no range is trusted, when the template is malformed or
/// has no end tag, when a produced range has its minimum above its
/// maximum, a length that is not `max - min + 1`, or a nonzero
/// translation offset (this kernel would have to translate addresses),
/// when an extended address space descriptor appears, or when there are
/// more than [`MAX_APERTURES`].
pub fn apertures(template: &[u8]) -> Option<([Option<Aperture>; MAX_APERTURES], usize)> {
    const LARGE: u8 = 0x80;
    const SMALL_NAME: u8 = 0x78;
    const SMALL_LEN: u8 = 0x07;
    const END_TAG: u8 = 0x78;
    const ADDRESS32: u8 = 0x87;
    const ADDRESS16: u8 = 0x88;
    const ADDRESS64: u8 = 0x8a;
    const EXTENDED_ADDRESS64: u8 = 0x8b;
    const MEMORY_RANGE: u8 = 0x00;
    const IO_RANGE: u8 = 0x01;
    const CONSUMER: u8 = 0x01;
    let mut found = [None; MAX_APERTURES];
    let mut count = 0;
    let mut at = 0;
    loop {
        let tag = *template.get(at)?;
        if tag & LARGE == 0 {
            let len = usize::from(tag & SMALL_LEN);
            if tag & SMALL_NAME == END_TAG {
                return Some((found, count));
            }
            at += 1 + len;
            continue;
        }
        let len = usize::from(u16::from_le_bytes(template.get(at + 1..at + 3)?.try_into().ok()?));
        let body = template.get(at + 3..at + 3 + len)?;
        let width = match tag {
            ADDRESS16 => 2,
            ADDRESS32 => 4,
            ADDRESS64 => 8,
            EXTENDED_ADDRESS64 => return None,
            _ => 0,
        };
        if width != 0 {
            if body.len() < 3 + 5 * width {
                return None;
            }
            let kind = match body[0] {
                MEMORY_RANGE => Some(ApertureKind::Memory),
                IO_RANGE => Some(ApertureKind::Io),
                _ => None,
            };
            if let Some(kind) = kind.filter(|_| body[1] & CONSUMER == 0) {
                let field = |n: usize| -> u64 {
                    body[3 + n * width..3 + (n + 1) * width].iter().rev().fold(0, |acc, &b| acc << 8 | u64::from(b))
                };
                let (min, max, translation, length) = (field(1), field(2), field(3), field(4));
                if min > max || translation != 0 || max - min != length.checked_sub(1)? {
                    return None;
                }
                *found.get_mut(count)? = Some(Aperture { kind, min, max });
                count += 1;
            }
        }
        at += 3 + len;
    }
}

/// Whether `min..=max` of `kind` lies wholly inside one aperture.
pub fn inside_apertures(apertures: &[Option<Aperture>], kind: ApertureKind, min: u64, max: u64) -> bool {
    apertures.iter().flatten().any(|a| a.kind == kind && a.min <= min && max <= a.max)
}

// ---- Method evaluation -------------------------------------------------

/// Largest buffer a method may create or receive.
pub const MAX_BUFFER: usize = 64;
/// Most buffers live in one evaluation.
const MAX_BUFFERS: usize = 8;
/// Most namespace names one evaluation may hold a private copy of
/// (ADR-0313).
pub const MAX_NAMES: usize = 16;
/// Most fields a method may create.
const MAX_FIELDS: usize = 8;
/// Most opcodes one evaluation may execute.
const MAX_STEPS: usize = 4096;

/// A value: an integer or a buffer, by its index in the evaluation's
/// storage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Value {
    Integer(u64),
    Buffer(usize),
}

#[derive(Clone, Copy)]
struct Buffer {
    bytes: [u8; MAX_BUFFER],
    len: usize,
}

#[derive(Clone, Copy)]
struct Field {
    name: [u8; 4],
    buffer: usize,
    offset: usize,
}

/// The state of one method evaluation. Arguments are given before the
/// call; the returned value's buffer, if any, is read with [`Frame::buffer`].
pub struct Frame {
    buffers: [Buffer; MAX_BUFFERS],
    buffer_count: usize,
    fields: [Field; MAX_FIELDS],
    field_count: usize,
    args: [Option<Value>; 7],
    locals: [Option<Value>; 8],
    /// Namespace names of the method's own scope, copied in before the
    /// call (ADR-0313). A method reads them and may store integers to
    /// them; every store changes this copy only, never the firmware's.
    names: [Option<([u8; 4], Value)>; MAX_NAMES],
    steps: usize,
    /// Integers are 64-bit for a definition block of revision 2 or
    /// later, 32-bit before.
    wide: bool,
}

/// What a statement did.
enum Flow {
    Next,
    Return(Value),
}

impl Frame {
    pub fn new(wide: bool) -> Self {
        Self {
            buffers: [Buffer { bytes: [0; MAX_BUFFER], len: 0 }; MAX_BUFFERS],
            buffer_count: 0,
            fields: [Field { name: [0; 4], buffer: 0, offset: 0 }; MAX_FIELDS],
            field_count: 0,
            args: [None; 7],
            locals: [None; 8],
            names: [None; MAX_NAMES],
            steps: 0,
            wide,
        }
    }

    /// A new buffer holding `bytes`, zero-filled to `size`.
    pub fn new_buffer(&mut self, size: usize, bytes: &[u8]) -> Result<Value, AmlError> {
        if size > MAX_BUFFER || bytes.len() > size || self.buffer_count == MAX_BUFFERS {
            return Err(AmlError::Limit);
        }
        let buffer = &mut self.buffers[self.buffer_count];
        buffer.bytes = [0; MAX_BUFFER];
        buffer.bytes[..bytes.len()].copy_from_slice(bytes);
        buffer.len = size;
        self.buffer_count += 1;
        Ok(Value::Buffer(self.buffer_count - 1))
    }

    pub fn set_arg(&mut self, n: usize, value: Value) {
        self.args[n] = Some(value);
    }

    /// Give the method a private copy of a name in its own scope
    /// (ADR-0313): an integer, or a buffer made with [`Frame::new_buffer`].
    /// A name given twice is refused, as is one past [`MAX_NAMES`].
    pub fn add_name(&mut self, name: [u8; 4], value: Value) -> Result<(), AmlError> {
        if self.name_index(name).is_some() {
            return Err(AmlError::Unsupported);
        }
        let slot = self.names.iter_mut().find(|slot| slot.is_none()).ok_or(AmlError::Limit)?;
        *slot = Some((name, value));
        Ok(())
    }

    /// The current value of a name given with [`Frame::add_name`].
    pub fn name_value(&self, name: [u8; 4]) -> Option<Value> {
        self.name_index(name).and_then(|n| self.names[n]).map(|(_, value)| value)
    }

    fn name_index(&self, name: [u8; 4]) -> Option<usize> {
        self.names.iter().position(|slot| matches!(slot, Some((n, _)) if *n == name))
    }

    pub fn buffer(&self, value: Value) -> Option<&[u8]> {
        match value {
            Value::Buffer(n) => Some(&self.buffers[n].bytes[..self.buffers[n].len]),
            Value::Integer(_) => None,
        }
    }

    fn mask(&self, value: u64) -> u64 {
        if self.wide { value } else { value & 0xffff_ffff }
    }

    fn step(&mut self) -> Result<(), AmlError> {
        self.steps += 1;
        if self.steps > MAX_STEPS { Err(AmlError::Limit) } else { Ok(()) }
    }

    fn field(&self, name: [u8; 4]) -> Option<Field> {
        self.fields[..self.field_count].iter().rev().find(|field| field.name == name).copied()
    }

    fn read_field(&self, field: Field) -> u64 {
        let bytes = &self.buffers[field.buffer].bytes[field.offset..field.offset + 4];
        u64::from(u32::from_le_bytes(bytes.try_into().unwrap()))
    }

    fn integer(&self, value: Value) -> Result<u64, AmlError> {
        match value {
            Value::Integer(n) => Ok(n),
            Value::Buffer(_) => Err(AmlError::Fatal),
        }
    }
}

/// Run `body`, a method of `scope`, in `frame`. `lookup` gives the data
/// of a Name a method reads from the namespace (with the method's scope
/// and the name as written); it may decline. Returns the method's
/// returned value, or Integer 0 when it returns nothing.
pub fn evaluate(
    frame: &mut Frame,
    body: &[u8],
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
) -> Result<Value, AmlError> {
    match block(frame, body, 0, body.len(), 0, lookup)? {
        Flow::Return(value) => Ok(value),
        Flow::Next => Ok(Value::Integer(0)),
    }
}

fn block(
    frame: &mut Frame,
    aml: &[u8],
    mut at: usize,
    end: usize,
    depth: usize,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
) -> Result<Flow, AmlError> {
    if depth > MAX_NESTING {
        return Err(AmlError::Limit);
    }
    let aml = aml.get(..end).ok_or(AmlError::Truncated)?;
    while at < end {
        frame.step()?;
        let op = byte(aml, at)?;
        match op {
            IF_OP => {
                let (if_end, used) = package_end(aml, at + 1, end)?;
                let (predicate, pred_len) = term(frame, aml, at + 1 + used, if_end, depth, lookup)?;
                let taken = frame.integer(predicate)? != 0;
                let mut next = if_end;
                let else_block = if byte(aml, if_end).ok() == Some(ELSE_OP) && if_end < end {
                    let (else_end, else_used) = package_end(aml, if_end + 1, end)?;
                    next = else_end;
                    Some((if_end + 1 + else_used, else_end))
                } else {
                    None
                };
                let flow = if taken {
                    block(frame, aml, at + 1 + used + pred_len, if_end, depth + 1, lookup)?
                } else if let Some((start, else_end)) = else_block {
                    block(frame, aml, start, else_end, depth + 1, lookup)?
                } else {
                    Flow::Next
                };
                if let Flow::Return(value) = flow {
                    return Ok(Flow::Return(value));
                }
                at = next;
            }
            RETURN_OP => {
                let (value, _) = term(frame, aml, at + 1, end, depth, lookup)?;
                return Ok(Flow::Return(value));
            }
            NOOP_OP => at += 1,
            CREATE_DWORD_FIELD_OP => {
                let (source, a) = term(frame, aml, at + 1, end, depth, lookup)?;
                let (index, b) = term(frame, aml, at + 1 + a, end, depth, lookup)?;
                let (name, c) = name_string(aml, at + 1 + a + b)?;
                let Value::Buffer(buffer) = source else {
                    return Err(AmlError::Fatal);
                };
                let offset = usize::try_from(frame.integer(index)?).map_err(|_| AmlError::Fatal)?;
                if offset.checked_add(4).is_none_or(|end| end > frame.buffers[buffer].len) {
                    return Err(AmlError::Fatal);
                }
                let name = name.single().ok_or(AmlError::Unsupported)?;
                if frame.field_count == MAX_FIELDS {
                    return Err(AmlError::Limit);
                }
                frame.fields[frame.field_count] = Field { name, buffer, offset };
                frame.field_count += 1;
                at += 1 + a + b + c;
            }
            _ => {
                // An expression used as a statement: its result is dropped.
                let (_, used) = term(frame, aml, at, end, depth, lookup)?;
                at += used;
            }
        }
    }
    if at != end {
        return Err(AmlError::Truncated);
    }
    Ok(Flow::Next)
}

/// Where a result goes.
enum Target {
    None,
    Local(usize),
    Arg(usize),
    Field(Field),
    /// A name the caller copied into the frame (ADR-0313).
    Name(usize),
}

fn target(frame: &Frame, aml: &[u8], at: usize) -> Result<(Target, usize), AmlError> {
    match byte(aml, at)? {
        ZERO_OP => Ok((Target::None, 1)),
        op @ LOCAL0..=LOCAL7 => Ok((Target::Local(usize::from(op - LOCAL0)), 1)),
        op @ ARG0..=ARG6 => Ok((Target::Arg(usize::from(op - ARG0)), 1)),
        _ => {
            let (name, used) = name_string(aml, at)?;
            // Only a field this method created, or a name the caller copied
            // into the frame, may be written: a store to any other name
            // would change global or hardware state.
            let single = name.single();
            if let Some(field) = single.and_then(|n| frame.field(n)) {
                return Ok((Target::Field(field), used));
            }
            let index = single.and_then(|n| frame.name_index(n)).ok_or(AmlError::Unsupported)?;
            Ok((Target::Name(index), used))
        }
    }
}

fn store(frame: &mut Frame, value: Value, target: &Target) -> Result<(), AmlError> {
    match *target {
        Target::None => Ok(()),
        // A buffer stored to a Local or Arg is a copy in AML; this
        // evaluator shares storage, so it refuses rather than alias.
        Target::Local(_) | Target::Arg(_) if matches!(value, Value::Buffer(_)) => Err(AmlError::Unsupported),
        Target::Local(n) => {
            frame.locals[n] = Some(value);
            Ok(())
        }
        Target::Arg(n) => {
            frame.args[n] = Some(value);
            Ok(())
        }
        Target::Field(field) => {
            let integer = frame.integer(value)?;
            frame.buffers[field.buffer].bytes[field.offset..field.offset + 4]
                .copy_from_slice(&(integer as u32).to_le_bytes());
            Ok(())
        }
        // A copied name holding an integer takes an integer; a buffer
        // would alias storage, and a name holding a buffer is not resized.
        Target::Name(index) => match (frame.names[index], value) {
            (Some((name, Value::Integer(_))), Value::Integer(integer)) => {
                frame.names[index] = Some((name, Value::Integer(frame.mask(integer))));
                Ok(())
            }
            _ => Err(AmlError::Unsupported),
        },
    }
}

/// Evaluate one TermArg at `at`: (value, bytes used).
fn term(
    frame: &mut Frame,
    aml: &[u8],
    at: usize,
    end: usize,
    depth: usize,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
) -> Result<(Value, usize), AmlError> {
    // Expressions nest by recursion, so they are bounded like blocks.
    if depth > MAX_NESTING {
        return Err(AmlError::Limit);
    }
    frame.step()?;
    // Nothing an operand reads may lie past the enclosing package.
    let aml = aml.get(..end).ok_or(AmlError::Truncated)?;
    if let Some((value, used)) = const_integer(aml, at)? {
        return Ok((Value::Integer(frame.mask(value)), used));
    }
    let op = byte(aml, at)?;
    match op {
        LOCAL0..=LOCAL7 => {
            let value = frame.locals[usize::from(op - LOCAL0)].ok_or(AmlError::Fatal)?;
            Ok((value, 1))
        }
        ARG0..=ARG6 => {
            let value = frame.args[usize::from(op - ARG0)].ok_or(AmlError::Fatal)?;
            Ok((value, 1))
        }
        BUFFER_OP => {
            let (buffer_end, used) = package_end(aml, at + 1, end)?;
            let (size, size_len) = term(frame, aml, at + 1 + used, buffer_end, depth + 1, lookup)?;
            let size = usize::try_from(frame.integer(size)?).map_err(|_| AmlError::Limit)?;
            let init = aml.get(at + 1 + used + size_len..buffer_end).ok_or(AmlError::Truncated)?;
            Ok((frame.new_buffer(size.max(init.len()), init)?, buffer_end - at))
        }
        STORE_OP => {
            let (value, a) = term(frame, aml, at + 1, end, depth + 1, lookup)?;
            let (target, b) = target(frame, aml, at + 1 + a)?;
            store(frame, value, &target)?;
            Ok((value, 1 + a + b))
        }
        AND_OP | OR_OP => {
            let (left, a) = term(frame, aml, at + 1, end, depth + 1, lookup)?;
            let (right, b) = term(frame, aml, at + 1 + a, end, depth + 1, lookup)?;
            let (target, c) = target(frame, aml, at + 1 + a + b)?;
            let (left, right) = (frame.integer(left)?, frame.integer(right)?);
            let value = Value::Integer(if op == AND_OP { left & right } else { left | right });
            store(frame, value, &target)?;
            Ok((value, 1 + a + b + c))
        }
        NOT_OP => {
            let (operand, a) = term(frame, aml, at + 1, end, depth + 1, lookup)?;
            let (target, b) = target(frame, aml, at + 1 + a)?;
            let value = Value::Integer(frame.mask(!frame.integer(operand)?));
            store(frame, value, &target)?;
            Ok((value, 1 + a + b))
        }
        LNOT_OP => {
            let (operand, a) = term(frame, aml, at + 1, end, depth + 1, lookup)?;
            Ok((logical(frame, frame.integer(operand)? == 0), 1 + a))
        }
        LAND_OP | LOR_OP => {
            let (left, a) = term(frame, aml, at + 1, end, depth + 1, lookup)?;
            let (right, b) = term(frame, aml, at + 1 + a, end, depth + 1, lookup)?;
            let (left, right) = (frame.integer(left)? != 0, frame.integer(right)? != 0);
            let result = if op == LAND_OP { left && right } else { left || right };
            Ok((logical(frame, result), 1 + a + b))
        }
        LEQUAL_OP => {
            let (left, a) = term(frame, aml, at + 1, end, depth + 1, lookup)?;
            let (right, b) = term(frame, aml, at + 1 + a, end, depth + 1, lookup)?;
            let equal = match (left, right) {
                (Value::Integer(l), Value::Integer(r)) => l == r,
                (Value::Buffer(_), Value::Buffer(_)) => frame.buffer(left) == frame.buffer(right),
                // Implicit conversion between types is not done here.
                _ => return Err(AmlError::Unsupported),
            };
            Ok((logical(frame, equal), 1 + a + b))
        }
        _ => {
            let (name, used) = name_string(aml, at).map_err(|_| AmlError::Unsupported)?;
            if let Some(field) = name.single().and_then(|n| frame.field(n)) {
                return Ok((Value::Integer(frame.read_field(field)), used));
            }
            if let Some(value) = name.single().and_then(|n| frame.name_value(n)) {
                return Ok((value, used));
            }
            // A namespace Name holding an integer may be read. A method
            // call or any other object is not evaluated.
            if name.root || name.parents != 0 {
                return Err(AmlError::Unsupported);
            }
            let value = lookup(&name.segments[..name.count]).ok_or(AmlError::Unsupported)?;
            Ok((Value::Integer(frame.mask(value)), used))
        }
    }
}

fn logical(frame: &Frame, value: bool) -> Value {
    Value::Integer(if value { frame.mask(u64::MAX) } else { 0 })
}

#[cfg(test)]
pub mod test_aml {
    //! Small AML encoders for tests.

    pub fn pkg(mut body: Vec<u8>) -> Vec<u8> {
        // Two-byte PkgLength covers every test block.
        let length = body.len() + 2;
        assert!(length < 0x1000);
        let mut out = vec![0x40 | (length & 0x0f) as u8, (length >> 4) as u8];
        out.append(&mut body);
        out
    }

    pub fn seg(name: &str) -> Vec<u8> {
        let mut bytes = name.as_bytes().to_vec();
        bytes.resize(4, b'_');
        bytes
    }

    pub fn path(names: &[&str], root: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if root {
            out.push(0x5c);
        }
        match names.len() {
            1 => {}
            2 => out.push(0x2e),
            n => out.extend([0x2f, n as u8]),
        }
        for name in names {
            out.extend(seg(name));
        }
        out
    }

    pub fn scope(names: &[&str], root: bool, body: Vec<u8>) -> Vec<u8> {
        let mut inner = path(names, root);
        inner.extend(body);
        let mut out = vec![0x10];
        out.extend(pkg(inner));
        out
    }

    pub fn device(name: &str, body: Vec<u8>) -> Vec<u8> {
        let mut inner = seg(name);
        inner.extend(body);
        let mut out = vec![0x5b, 0x82];
        out.extend(pkg(inner));
        out
    }

    pub fn name(name: &str, data: Vec<u8>) -> Vec<u8> {
        let mut out = vec![0x08];
        out.extend(seg(name));
        out.extend(data);
        out
    }

    pub fn method(name: &str, args: u8, body: Vec<u8>) -> Vec<u8> {
        let mut inner = seg(name);
        inner.push(args);
        inner.extend(body);
        let mut out = vec![0x14];
        out.extend(pkg(inner));
        out
    }

    pub fn dword(value: u32) -> Vec<u8> {
        let mut out = vec![0x0c];
        out.extend(value.to_le_bytes());
        out
    }

    pub fn buffer(bytes: &[u8]) -> Vec<u8> {
        let mut inner = vec![0x0a, bytes.len() as u8];
        inner.extend(bytes);
        let mut out = vec![0x11];
        out.extend(pkg(inner));
        out
    }

    pub fn if_(predicate: Vec<u8>, body: Vec<u8>) -> Vec<u8> {
        let mut inner = predicate;
        inner.extend(body);
        let mut out = vec![0xa0];
        out.extend(pkg(inner));
        out
    }

    pub fn else_(body: Vec<u8>) -> Vec<u8> {
        let mut out = vec![0xa1];
        out.extend(pkg(body));
        out
    }

    pub fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::test_aml::*;
    use super::*;

    fn objects(aml: &[u8]) -> Result<(Vec<(String, String)>, bool), AmlError> {
        let mut found = Vec::new();
        let skipped = for_each_object(aml, &mut |path, object| {
            let kind = match object {
                Object::Device => "Device".to_string(),
                Object::Name(data) => format!("Name {data:02x?}"),
                Object::Method { args, body } => format!("Method {args} {}", body.len()),
                Object::Other => "Other".to_string(),
            };
            found.push((format!("{path:?}"), kind));
            Walk::Continue
        })?;
        Ok((found, skipped))
    }

    #[test]
    fn paths_resolve_through_scopes_devices_and_prefixes() {
        let aml = cat(&[
            scope(&["_SB"], true, cat(&[
                device("PCI0", cat(&[name("_HID", dword(eisa_id(b"PNP0A08"))), method("_OSC", 4, vec![0xa3])])),
            ])),
            scope(&["_SB", "PCI0"], true, name("_CRS", buffer(&[0x79, 0x00]))),
            // A relative scope from the root, and a parent prefix.
            // `Name (^XYZ_, 5)` inside `\_SB.DEV1` declares `\_SB.XYZ_`.
            scope(&["_SB"], false, device("DEV1", cat(&[vec![0x08, 0x5e], b"XYZ_".to_vec(), dword(5)]))),
        ]);
        let (found, skipped) = objects(&aml).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(!skipped);
        let names: Vec<_> = found.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            names,
            ["\\_SB_.PCI0", "\\_SB_.PCI0._HID", "\\_SB_.PCI0._OSC", "\\_SB_.PCI0._CRS", "\\_SB_.DEV1", "\\_SB_.XYZ_"]
        );
        assert_eq!(found[2].1, "Method 4 1");
    }

    #[test]
    fn paths_compare_by_their_segments_only() {
        let hid = Path::ROOT.child(*b"PCI0").unwrap().child(*b"_HID").unwrap();
        let cid = Path::ROOT.child(*b"PCI0").unwrap().child(*b"_CID").unwrap();
        assert_ne!(hid, cid);
        assert_eq!(hid.parent(), cid.parent());
        assert_eq!(hid.parent().unwrap().parent(), Some(Path::ROOT));
        assert_eq!(Path::ROOT.parent(), None);
    }

    #[test]
    fn unknown_opcodes_and_bad_lengths_stop_the_walk() {
        // A statement at namespace level is not a definition.
        assert_eq!(objects(&[0x70, 0x00, 0x60]).err(), Some(AmlError::Unsupported));
        // A package longer than the table.
        let mut long = scope(&["_SB"], true, vec![]);
        long.truncate(long.len() - 1);
        assert!(objects(&long).is_err());
        // An unknown extended opcode.
        assert_eq!(objects(&[0x5b, 0x99]).err(), Some(AmlError::Unsupported));
        // A name segment with a lower-case letter.
        assert_eq!(objects(&cat(&[vec![0x08], b"_hid".to_vec(), vec![0x00]])).err(), Some(AmlError::BadName));
        // More parent prefixes than the scope has.
        assert_eq!(objects(&cat(&[vec![0x08, 0x5e], b"ABCD".to_vec(), vec![0x00]])).err(), Some(AmlError::BadName));
        // An empty table walks to nothing.
        assert_eq!(objects(&[]).unwrap().0, vec![]);
    }

    #[test]
    fn conditional_definitions_are_skipped_and_reported() {
        let aml = cat(&[
            if_(vec![0x01], device("HIDE", vec![])),
            else_(device("ALSO", vec![])),
            device("SEEN", vec![]),
        ]);
        let (found, skipped) = objects(&aml).unwrap();
        assert!(skipped);
        assert_eq!(found, vec![("\\SEEN".to_string(), "Device".to_string())]);
    }

    #[test]
    fn regions_fields_mutexes_and_externals_are_walked_past() {
        let region = cat(&[vec![0x5b, 0x80], seg("REG0"), vec![0x00], dword(0x1000), vec![0x0a, 0x10]]);
        let field = cat(&[vec![0x5b, 0x81], pkg(cat(&[seg("REG0"), vec![0x01], seg("FLD0"), vec![0x20]]))]);
        let mutex = cat(&[vec![0x5b, 0x01], seg("MUT0"), vec![0x00]]);
        let external = cat(&[vec![0x15], seg("EXT0"), vec![0x08, 0x00]]);
        let aml = cat(&[region, field, mutex, external, name("AFTR", dword(1))]);
        let (found, _) = objects(&aml).unwrap();
        let names: Vec<_> = found.iter().map(|(p, _)| p.as_str()).collect();
        // Field unit names are never reported: they cannot be read here.
        assert_eq!(names, ["\\REG0", "\\MUT0", "\\AFTR"]);
    }

    #[test]
    fn eisa_ids_and_ids_as_strings() {
        // ACPI's encoding of PNP0A08, as QEMU's `aml_eisaid` writes it.
        assert_eq!(eisa_id(b"PNP0A08"), 0x080a_d041);
        assert!(names_id(&dword(eisa_id(b"PNP0A08")), b"PNP0A08"));
        assert!(!names_id(&dword(eisa_id(b"PNP0A03")), b"PNP0A08"));
        assert!(names_id(b"\x0dPNP0A08\x00", b"PNP0A08"));
        assert!(!names_id(b"\x0dPNP0A08X\x00", b"PNP0A08"));
        assert!(!names_id(&cat(&[dword(eisa_id(b"PNP0A08")), vec![0]]), b"PNP0A08"));
    }

    /// A Word, DWord or QWord address space descriptor.
    fn address(tag: u8, width: usize, kind: u8, flags: u8, min: u64, max: u64, translation: u64, length: u64) -> Vec<u8> {
        let mut body = vec![kind, flags, 0];
        for v in [0, min, max, translation, length] {
            body.extend(&v.to_le_bytes()[..width]);
        }
        let mut d = vec![tag];
        d.extend((body.len() as u16).to_le_bytes());
        d.extend(body);
        d
    }

    #[test]
    fn copied_names_are_bounded_and_change_only_the_copy() {
        let mut frame = Frame::new(false);
        frame.add_name(*b"CTRL", Value::Integer(7)).unwrap();
        assert_eq!(frame.add_name(*b"CTRL", Value::Integer(8)), Err(AmlError::Unsupported));
        for n in 1..MAX_NAMES {
            frame.add_name([b'N', b'0' + (n / 10) as u8, b'0' + (n % 10) as u8, b'_'], Value::Integer(0)).unwrap();
        }
        assert_eq!(frame.add_name(*b"MORE", Value::Integer(0)), Err(AmlError::Limit));
        // Or (CTRL, 0xFFFFFFFF0, CTRL) in a 32-bit table keeps 32 bits.
        let body = cat(&[vec![0x7d], seg("CTRL"), vec![0x0e], 0xf_ffff_fff0u64.to_le_bytes().to_vec(), seg("CTRL"), vec![0xa4], seg("CTRL")]);
        assert_eq!(evaluate(&mut frame, &body, &mut |_| None), Ok(Value::Integer(0xffff_fff7)));
        assert_eq!(frame.name_value(*b"CTRL"), Some(Value::Integer(0xffff_fff7)));
        // A name that was not copied is still refused as a target.
        assert_eq!(evaluate(&mut frame, &cat(&[vec![0x70, 0x01], seg("OSCC")]), &mut |_| None), Err(AmlError::Unsupported));
    }

    #[test]
    fn apertures_are_the_produced_memory_and_io_ranges() {
        let end = vec![0x79, 0x00];
        // QEMU q35's PCI0: the bus range, the config ports it consumes,
        // two I/O ranges, the VGA hole, the 32-bit hole and a 64-bit hole.
        let template = cat(&[
            address(0x88, 2, 0x02, 0x0c, 0, 0xff, 0, 0x100),
            vec![0x47, 0x01, 0xf8, 0x0c, 0xf8, 0x0c, 0x01, 0x08],
            address(0x88, 2, 0x01, 0x0c, 0, 0x0cf7, 0, 0x0cf8),
            address(0x88, 2, 0x01, 0x0c, 0x0d00, 0xffff, 0, 0xf300),
            address(0x87, 4, 0x00, 0x0c, 0xa_0000, 0xb_ffff, 0, 0x2_0000),
            address(0x87, 4, 0x00, 0x0c, 0x8000_0000, 0xafff_ffff, 0, 0x3000_0000),
            address(0x8a, 8, 0x00, 0x0c, 0x8_0000_0000, 0xf_ffff_ffff, 0, 0x8_0000_0000),
            end.clone(),
        ]);
        let (found, count) = apertures(&template).unwrap();
        assert_eq!(count, 5);
        assert_eq!(found[0], Some(Aperture { kind: ApertureKind::Io, min: 0, max: 0x0cf7 }));
        assert_eq!(found[3], Some(Aperture { kind: ApertureKind::Memory, min: 0x8000_0000, max: 0xafff_ffff }));
        assert_eq!(found[4], Some(Aperture { kind: ApertureKind::Memory, min: 0x8_0000_0000, max: 0xf_ffff_ffff }));
        assert!(inside_apertures(&found, ApertureKind::Memory, 0xa000_0000, 0xa01f_ffff));
        assert!(!inside_apertures(&found, ApertureKind::Memory, 0xaff0_0000, 0xb00f_ffff), "straddles the end");
        assert!(!inside_apertures(&found, ApertureKind::Io, 0xa000_0000, 0xa01f_ffff), "wrong kind");
        assert!(!inside_apertures(&found, ApertureKind::Io, 0x0cf8, 0x0cff), "the config ports are consumed");
        // A consumed memory range is not an aperture.
        let consumed = cat(&[address(0x87, 4, 0x00, 0x0d, 0x1000, 0x1fff, 0, 0x1000), end.clone()]);
        assert_eq!(apertures(&consumed).unwrap().1, 0);
    }

    #[test]
    fn apertures_refuse_what_this_kernel_cannot_trust() {
        let end = vec![0x79, 0x00];
        let good = address(0x87, 4, 0x00, 0x0c, 0x1000_0000, 0x1fff_ffff, 0, 0x1000_0000);
        assert!(apertures(&cat(&[good.clone(), end.clone()])).is_some());
        // No end tag, or cut short.
        assert!(apertures(&good).is_none());
        assert!(apertures(&cat(&[good.clone(), end.clone()])[..good.len() - 2]).is_none());
        // A translation offset, a length that disagrees, min above max.
        assert!(apertures(&cat(&[address(0x87, 4, 0, 0x0c, 0x1000, 0x1fff, 0x1000, 0x1000), end.clone()])).is_none());
        assert!(apertures(&cat(&[address(0x87, 4, 0, 0x0c, 0x1000, 0x1fff, 0, 0x2000), end.clone()])).is_none());
        assert!(apertures(&cat(&[address(0x87, 4, 0, 0x0c, 0x2000, 0x1fff, 0, 0), end.clone()])).is_none());
        // An extended address space descriptor.
        assert!(apertures(&cat(&[vec![0x8b, 0x35, 0x00], vec![0; 0x35], end.clone()])).is_none());
        // More than MAX_APERTURES.
        let many: Vec<Vec<u8>> = (0..=MAX_APERTURES as u64)
            .map(|n| address(0x87, 4, 0, 0x0c, n << 20, (n << 20) | 0xf_ffff, 0, 0x10_0000))
            .chain([end.clone()])
            .collect();
        assert!(apertures(&cat(&many)).is_none());
    }

    #[test]
    fn bus_ranges_come_from_one_bus_descriptor() {
        let word_bus = |min: u16, max: u16| {
            let mut d = vec![0x88, 0x0d, 0x00, 0x02, 0x0c, 0x00];
            for v in [0, min, max, 0, max.wrapping_sub(min).wrapping_add(1)] {
                d.extend(v.to_le_bytes());
            }
            d
        };
        let io = vec![0x47, 0x01, 0xf8, 0x0c, 0xf8, 0x0c, 0x01, 0x08];
        let end = vec![0x79, 0x00];
        assert_eq!(bus_range(&cat(&[word_bus(0, 0xff), io.clone(), end.clone()])), Some((0, 0xff)));
        assert_eq!(bus_range(&cat(&[io.clone(), word_bus(0x10, 0x1f), end.clone()])), Some((0x10, 0x1f)));
        // DWord and QWord forms.
        let mut dword_bus = vec![0x87, 0x17, 0x00, 0x02, 0x0c, 0x00];
        for v in [0u32, 0x20, 0x2f, 0, 0x10] {
            dword_bus.extend(v.to_le_bytes());
        }
        assert_eq!(bus_range(&cat(&[dword_bus, end.clone()])), Some((0x20, 0x2f)));
        let mut qword_bus = vec![0x8a, 0x2b, 0x00, 0x02, 0x0c, 0x00];
        for v in [0u64, 0x30, 0x3f, 0, 0x10] {
            qword_bus.extend(v.to_le_bytes());
        }
        assert_eq!(bus_range(&cat(&[qword_bus, end.clone()])), Some((0x30, 0x3f)));
        // None, two, a range past 255 or reversed, no end tag, truncated.
        assert_eq!(bus_range(&cat(&[io.clone(), end.clone()])), None);
        assert_eq!(bus_range(&cat(&[word_bus(0, 1), word_bus(2, 3), end.clone()])), None);
        assert_eq!(bus_range(&cat(&[word_bus(0, 0x100), end.clone()])), None);
        assert_eq!(bus_range(&cat(&[word_bus(5, 4), end.clone()])), None);
        assert_eq!(bus_range(&word_bus(0, 0xff)), None);
        assert_eq!(bus_range(&word_bus(0, 0xff)[..10]), None);
        // A memory range is not a bus range.
        let mut memory = word_bus(0, 0xff);
        memory[3] = 0x00;
        assert_eq!(bus_range(&cat(&[memory, end])), None);
    }

    #[test]
    fn buffers_and_integers_read_from_names() {
        assert_eq!(name_integer(&dword(7)), Some(7));
        assert_eq!(name_integer(&[0x0a, 0x05]), Some(5));
        assert_eq!(name_integer(&[0x01]), Some(1));
        assert_eq!(name_integer(b"\x0dAB\x00"), None);
        assert_eq!(name_buffer(&buffer(&[1, 2, 3])), Some(&[1u8, 2, 3][..]));
        // A size that differs from the initializer is not a plain buffer.
        let mut padded = buffer(&[1, 2, 3]);
        padded[4] = 8;
        assert_eq!(name_buffer(&padded), None);
        assert_eq!(name_buffer(&dword(1)), None);
    }

    fn run(body: &[u8], frame: &mut Frame) -> Result<Value, AmlError> {
        evaluate(frame, body, &mut |_| None)
    }

    #[test]
    fn methods_evaluate_integers_buffers_and_fields() {
        // Local0 = 0x1e | 1; Return (Local0 & 0x11)
        let body = cat(&[vec![0x7d, 0x0a, 0x1e, 0x01, 0x60], vec![0xa4, 0x7b, 0x60, 0x0a, 0x11, 0x00]]);
        assert_eq!(run(&body, &mut Frame::new(true)), Ok(Value::Integer(0x11)));
        // A dword field over Arg0 is written through.
        let body = cat(&[
            vec![0x8a, 0x68, 0x0a, 0x04],
            seg("CDW2"),
            vec![0x70, 0x0c, 0x78, 0x56, 0x34, 0x12],
            seg("CDW2"),
            vec![0xa4, 0x68],
        ]);
        let mut frame = Frame::new(true);
        let arg = frame.new_buffer(8, &[]).unwrap();
        frame.set_arg(0, arg);
        let returned = run(&body, &mut frame).unwrap();
        assert_eq!(frame.buffer(returned), Some(&[0, 0, 0, 0, 0x78, 0x56, 0x34, 0x12][..]));
        // If/Else on buffer equality.
        let body = cat(&[if_(cat(&[vec![0x93, 0x68], buffer(&[1, 2])]), vec![0xa4, 0x0a, 0x0a]), else_(vec![0xa4, 0x0a, 0x0b])]);
        for (given, expected) in [(&[1u8, 2][..], 10), (&[1u8, 3][..], 11), (&[1u8][..], 11)] {
            let mut frame = Frame::new(true);
            let arg = frame.new_buffer(given.len(), given).unwrap();
            frame.set_arg(0, arg);
            assert_eq!(run(&body, &mut frame), Ok(Value::Integer(expected)), "{given:?}");
        }
        // 32-bit integers for revision 1 tables.
        assert_eq!(run(&[0xa4, 0xff], &mut Frame::new(false)), Ok(Value::Integer(0xffff_ffff)));
        assert_eq!(run(&[0xa4, 0x92, 0x00], &mut Frame::new(false)), Ok(Value::Integer(0xffff_ffff)));
    }

    #[test]
    fn anything_outside_the_subset_is_refused() {
        let with_arg = |body: &[u8]| {
            let mut frame = Frame::new(true);
            let arg = frame.new_buffer(12, &[]).unwrap();
            frame.set_arg(0, arg);
            run(body, &mut frame)
        };
        // A store to a namespace name (global state, or a field unit).
        assert_eq!(with_arg(&cat(&[vec![0x70, 0x01], seg("CTRL")])), Err(AmlError::Unsupported));
        // A method call or unknown name.
        assert_eq!(with_arg(&cat(&[vec![0xa4], seg("FOO_")])), Err(AmlError::Unsupported));
        // While, Notify, Add, an extended opcode.
        for op in [0xa2u8, 0x86, 0x72, 0x5b] {
            assert_eq!(with_arg(&[op, 0x00, 0x00, 0x00]), Err(AmlError::Unsupported), "{op:#x}");
        }
        // A field past the buffer's end, or on an integer.
        assert_eq!(with_arg(&cat(&[vec![0x8a, 0x68, 0x0a, 0x09], seg("CDW1")])), Err(AmlError::Fatal));
        assert_eq!(with_arg(&cat(&[vec![0x8a, 0x01, 0x00], seg("CDW1")])), Err(AmlError::Fatal));
        // An argument never given, a local never set.
        assert_eq!(with_arg(&[0xa4, 0x69]), Err(AmlError::Fatal));
        assert_eq!(with_arg(&[0xa4, 0x60]), Err(AmlError::Fatal));
        // A buffer compared with an integer is not converted.
        assert_eq!(with_arg(&[0xa4, 0x93, 0x68, 0x01]), Err(AmlError::Unsupported));
        // A buffer larger than the evaluator holds.
        assert_eq!(with_arg(&cat(&[vec![0xa4], buffer(&[0; 65])])), Err(AmlError::Limit));
        // A namespace integer may be read only by a plain single name.
        let mut frame = Frame::new(true);
        let body = cat(&[vec![0xa4], seg("SUPP")]);
        assert_eq!(evaluate(&mut frame, &body, &mut |name| (name == [*b"SUPP"]).then_some(9)), Ok(Value::Integer(9)));
    }

    #[test]
    fn malformed_operands_are_errors_not_panics() {
        // A Buffer whose size operand runs past its package.
        assert_eq!(run(&[0xa4, 0x11, 0x02, 0x0c, 0, 0, 0, 0], &mut Frame::new(true)), Err(AmlError::Truncated));
        // An If whose body ends before its last statement's operand.
        assert_eq!(run(&[0xa0, 0x03, 0x01, 0xa4, 0x0a, 0x2a], &mut Frame::new(true)), Err(AmlError::Truncated));
        // A method body that ends inside an operand.
        assert_eq!(run(&[0x7b, 0x01], &mut Frame::new(true)), Err(AmlError::Truncated));
        // A MultiNamePrefix with no segments.
        assert_eq!(objects(&[0x08, 0x2f, 0x00, 0x0a, 0x05]).err(), Some(AmlError::BadName));
        // A region whose offset is a name (perhaps a call) is not sized.
        let region = cat(&[vec![0x5b, 0x80], seg("REG0"), vec![0x00], seg("BASE"), vec![0x0a, 0x10]]);
        assert_eq!(objects(&region).err(), Some(AmlError::Unsupported));
        // An Else with no If before it.
        assert_eq!(objects(&else_(vec![])).err(), Some(AmlError::Unsupported));
    }

    #[test]
    fn deep_expressions_stop_at_the_nesting_bound() {
        // Without the bound, 4000 nested LNot would need far more than a
        // 2 MiB stack even in an unoptimized build (400 overflowed the
        // kernel's 128 KiB in an optimized one).
        let mut body = vec![0xa4];
        body.extend(vec![0x92; 4000]);
        body.push(0x01);
        let result = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || run(&body, &mut Frame::new(true)))
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(result, Err(AmlError::Limit));
        // Within the bound it evaluates.
        let mut body = vec![0xa4];
        body.extend(vec![0x92; 20]);
        body.push(0x01);
        assert_eq!(run(&body, &mut Frame::new(true)), Ok(Value::Integer(u64::MAX)));
    }

    #[test]
    fn a_buffer_is_never_shared_between_names() {
        let mut frame = Frame::new(true);
        let arg = frame.new_buffer(4, &[]).unwrap();
        frame.set_arg(3, arg);
        // Store (Arg3, Local0) would copy in AML; refused here.
        assert_eq!(run(&[0x70, 0x6b, 0x60], &mut frame), Err(AmlError::Unsupported));
        // An integer stores as before.
        assert_eq!(run(&[0x70, 0x0a, 0x07, 0x60, 0xa4, 0x60], &mut Frame::new(true)), Ok(Value::Integer(7)));
    }

    #[test]
    fn the_namespace_forms_firmware_uses_are_sized_right() {
        // Processor (CPU0, 1, 0x0000b010, 6) { Name (X, 1) }
        let processor = cat(&[
            vec![0x5b, 0x83],
            pkg(cat(&[seg("CPU0"), vec![0x01, 0x10, 0xb0, 0x00, 0x00, 0x06], name("X", vec![0x01])])),
        ]);
        // PowerResource (PWR0, 0, 0) { }
        let power = cat(&[vec![0x5b, 0x84], pkg(cat(&[seg("PWR0"), vec![0x00, 0x00, 0x00]]))]);
        let event = cat(&[vec![0x5b, 0x02], seg("EVT0")]);
        let qword = name("QW", cat(&[vec![0x0e], 0x1122_3344_5566_7788u64.to_le_bytes().to_vec()]));
        let var_package = name("VP", cat(&[vec![0x13], pkg(vec![0x0a, 0x02, 0x01, 0x00])]));
        let string = name("ST", b"\x0dQEMU\x00".to_vec());
        let alias = cat(&[vec![0x06], seg("QW"), seg("AL")]);
        // A scope larger than 4 KiB needs a three-byte PkgLength.
        let big = name("BIG", buffer(&[0x5a; 200]));
        let mut large_body = Vec::new();
        for _ in 0..25 {
            large_body.extend(big.clone());
        }
        let mut large_inner = path(&["LRG"], false);
        large_inner.extend(large_body);
        let length = large_inner.len() + 3;
        assert!(length > 0xfff);
        let mut large = vec![0x10, 0x80 | (length & 0x0f) as u8, (length >> 4) as u8, (length >> 12) as u8];
        large.extend(large_inner);
        let aml = cat(&[processor, power, event, qword, var_package, string, alias, large, name("END", vec![0x00])]);
        let (found, _) = objects(&aml).unwrap();
        let names: Vec<_> = found.iter().map(|(p, _)| p.as_str()).collect();
        let mut expected = vec!["\\CPU0", "\\CPU0.X___", "\\PWR0", "\\EVT0", "\\QW__", "\\VP__", "\\ST__", "\\AL__"];
        expected.extend(std::iter::repeat_n("\\LRG_.BIG_", 25));
        expected.push("\\END_");
        assert_eq!(names, expected);
        assert!(found[4].1.contains("0e, 88, 77"), "{}", found[4].1);
    }

    #[test]
    fn evaluation_is_bounded() {
        // Nested Ifs past the nesting bound.
        let mut body = vec![0xa4, 0x01];
        for _ in 0..40 {
            body = if_(vec![0x01], body);
        }
        assert_eq!(run(&body, &mut Frame::new(true)), Err(AmlError::Limit));
        // Too many statements.
        let body = vec![0xa3; MAX_STEPS + 1];
        assert_eq!(run(&body, &mut Frame::new(true)), Err(AmlError::Limit));
        // Truncated operands.
        assert_eq!(run(&[0x7b, 0x01], &mut Frame::new(true)), Err(AmlError::Truncated));
    }
}
