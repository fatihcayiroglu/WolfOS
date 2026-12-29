//! USB HID report descriptor parser (HID 1.11, section 6.2.2).
//!
//! The device's own report descriptor says where every field of its
//! reports lives. This walks the short items, keeps the global and local
//! item state the specification defines (with a bounded Push/Pop stack),
//! and records each Input field in a fixed-capacity table: no allocation,
//! no recursion, and every malformed or over-capacity descriptor is
//! refused rather than truncated.
//!
//! On top of the table sit two checks the xHCI driver needs: whether a
//! keyboard's descriptor really describes the boot keyboard report the
//! driver reads under the boot protocol, and how to find and decode the
//! buttons, X, Y and wheel of a pointer.

#[cfg(any(test, protected_desktop))]
#[path = "hid_touchpad.rs"]
pub mod touchpad;

/// The most Input fields one descriptor may describe.
pub const MAX_FIELDS: usize = 32;
/// The most usages one main item may list one by one.
pub const MAX_USAGES: usize = 16;
/// Push/Pop depth the parser accepts.
pub const MAX_STACK: usize = 4;
/// Collection nesting the parser accepts.
pub const MAX_COLLECTIONS: usize = 8;
/// The widest field this parser decodes: 32 bits per element.
pub const MAX_REPORT_SIZE: u32 = 32;
/// The longest input report, in bits, the decoder accepts (64 bytes).
pub const MAX_REPORT_BITS: u32 = 64 * 8;
/// The longest feature report: a certificate some touchpads carry has 256
/// bytes. It is only walked past.
pub const MAX_FEATURE_BITS: u32 = 512 * 8;
/// The most report IDs of one descriptor.
pub const MAX_IDS: usize = 16;

pub const PAGE_GENERIC_DESKTOP: u16 = 0x01;
#[cfg(any(test, feature = "xhci-smoke", protected_desktop))]
pub const PAGE_KEYBOARD: u16 = 0x07;
#[cfg(test)]
pub const PAGE_LED: u16 = 0x08;
pub const PAGE_BUTTON: u16 = 0x09;

pub const USAGE_POINTER: u16 = 0x01;
pub const USAGE_MOUSE: u16 = 0x02;
#[cfg(any(test, feature = "xhci-smoke", protected_desktop))]
pub const USAGE_KEYBOARD: u16 = 0x06;
pub const USAGE_X: u16 = 0x30;
pub const USAGE_Y: u16 = 0x31;
pub const USAGE_WHEEL: u16 = 0x38;

/// Main item data bits (HID 1.11, 6.2.2.5).
pub const FLAG_CONSTANT: u32 = 1 << 0;
pub const FLAG_VARIABLE: u32 = 1 << 1;
pub const FLAG_RELATIVE: u32 = 1 << 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportError {
    /// An item's data runs past the end of the descriptor.
    Truncated,
    /// A long item (0xFE); no USB HID class device needs one.
    LongItem,
    /// A main, global or local tag the specification does not define.
    UnknownTag(u8),
    /// The reserved item type 3.
    ReservedType,
    /// A main item with no Report Size or Report Count, or a size of 0.
    MissingSize,
    /// Report Size over 32 bits.
    FieldTooWide,
    /// The fields of one report add up to more than 64 bytes.
    ReportTooLong,
    /// More Input fields than MAX_FIELDS.
    TooManyFields,
    /// More single usages before a main item than MAX_USAGES.
    TooManyUsages,
    /// Push past MAX_STACK, or Pop with nothing pushed.
    StackOverflow,
    StackUnderflow,
    /// Collection past MAX_COLLECTIONS, or End Collection with none open.
    CollectionOverflow,
    CollectionUnderflow,
    /// The descriptor ended with collections still open.
    UnclosedCollection,
    /// Report ID 0 is reserved; a descriptor either uses IDs for every
    /// report or for none.
    BadReportId,
    MixedReportIds,
    /// Usage Minimum without Usage Maximum, or the other way round, or a
    /// minimum above the maximum.
    BadUsageRange,
    /// Logical Minimum above Logical Maximum.
    BadLogicalRange,
    /// The descriptor declared no Input field at all.
    NoInput,
}

impl ReportError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Truncated => "report_descriptor_truncated",
            Self::LongItem => "report_descriptor_long_item",
            Self::UnknownTag(_) => "report_descriptor_unknown_tag",
            Self::ReservedType => "report_descriptor_reserved_type",
            Self::MissingSize => "report_descriptor_missing_size",
            Self::FieldTooWide => "report_field_too_wide",
            Self::ReportTooLong => "report_too_long",
            Self::TooManyFields => "report_too_many_fields",
            Self::TooManyUsages => "report_too_many_usages",
            Self::StackOverflow => "report_stack_overflow",
            Self::StackUnderflow => "report_stack_underflow",
            Self::CollectionOverflow => "report_collection_overflow",
            Self::CollectionUnderflow => "report_collection_underflow",
            Self::UnclosedCollection => "report_unclosed_collection",
            Self::BadReportId => "report_bad_id",
            Self::MixedReportIds => "report_mixed_ids",
            Self::BadUsageRange => "report_bad_usage_range",
            Self::BadLogicalRange => "report_bad_logical_range",
            Self::NoInput => "report_no_input",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainKind {
    Input,
    Output,
    Feature,
}

/// One Input field: `count` elements of `size` bits starting at
/// `bit_offset` in the report body (after the report ID byte, if any).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub report_id: u8,
    pub bit_offset: u32,
    pub size: u32,
    pub count: u32,
    pub flags: u32,
    pub usage_page: u16,
    /// For a Variable field with a usage range, or an Array field: the
    /// range of usages it covers.
    pub usage_min: u16,
    pub usage_max: u16,
    /// For a Variable field listed usage by usage: the usages in order.
    pub usages: [u16; MAX_USAGES],
    pub usages_len: u8,
    pub logical_min: i32,
    pub logical_max: i32,
    /// The usage of the innermost Application collection around it.
    pub application_page: u16,
    pub application: u16,
}

impl Field {
    pub fn is_constant(&self) -> bool {
        self.flags & FLAG_CONSTANT != 0
    }
    pub fn is_variable(&self) -> bool {
        self.flags & FLAG_VARIABLE != 0
    }
    pub fn is_relative(&self) -> bool {
        self.flags & FLAG_RELATIVE != 0
    }
    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn bits(&self) -> u32 {
        self.size * self.count
    }

    /// The usage of element `index` of a Variable field, if it has one.
    pub fn usage_of(&self, index: u32) -> Option<u16> {
        if !self.is_variable() || index >= self.count {
            return None;
        }
        if self.usages_len > 0 {
            // A list shorter than the count repeats its last usage
            // (HID 1.11, 6.2.2.8).
            let last = usize::from(self.usages_len) - 1;
            return Some(self.usages[(index as usize).min(last)]);
        }
        if self.usage_max >= self.usage_min && (self.usage_min != 0 || self.usage_max != 0) {
            let usage = u32::from(self.usage_min) + index;
            return Some(usage.min(u32::from(self.usage_max)) as u16);
        }
        None
    }
}

/// Every Input field of a descriptor, plus totals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReportLayout {
    pub fields: [Option<Field>; MAX_FIELDS],
    pub field_count: usize,
    pub uses_report_ids: bool,
    /// Input bits of the first report ID (or of the only report).
    pub input_bits: u32,
    pub output_bits: u32,
    pub feature_bits: u32,
    pub collections: u32,
    pub first_application_page: u16,
    pub first_application: u16,
}

impl ReportLayout {
    pub fn fields(&self) -> impl Iterator<Item = &Field> {
        self.fields[..self.field_count].iter().flatten()
    }

    /// Bytes of an input report for `report_id`, ID byte included.
    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn input_bytes(&self, report_id: u8) -> u32 {
        let bits: u32 = self
            .fields()
            .filter(|f| f.report_id == report_id)
            .map(|f| f.bits())
            .sum();
        bits.div_ceil(8) + u32::from(self.uses_report_ids)
    }

    /// The Variable field and element index that carry `page`/`usage`.
    pub fn find(&self, page: u16, usage: u16) -> Option<(&Field, u32)> {
        for field in self.fields() {
            if field.is_constant() || field.usage_page != page {
                continue;
            }
            for index in 0..field.count {
                if field.usage_of(index) == Some(usage) {
                    return Some((field, index));
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy, Default)]
struct Globals {
    usage_page: u16,
    logical_min: i32,
    logical_max: i32,
    report_size: Option<u32>,
    report_count: Option<u32>,
    report_id: u8,
    #[cfg(any(test, protected_desktop))]
    span: Span,
}

#[derive(Clone, Copy, Default)]
struct Locals {
    usages: [u16; MAX_USAGES],
    usages_len: usize,
    /// A usage item's own 32-bit form carries its page in the high half.
    usage_pages: [u16; MAX_USAGES],
    usage_min: Option<(u16, u16)>,
    usage_max: Option<(u16, u16)>,
}

fn unsigned(data: &[u8]) -> u32 {
    data.iter()
        .rev()
        .fold(0u32, |value, byte| (value << 8) | u32::from(*byte))
}

fn signed(data: &[u8]) -> i32 {
    match data.len() {
        0 => 0,
        1 => i32::from(data[0] as i8),
        2 => i32::from(i16::from_le_bytes([data[0], data[1]])),
        _ => i32::from_le_bytes([data[0], data[1], data[2], data[3]]),
    }
}

/// A usage's page and id: the 4-byte form names its own page.
fn usage_value(data: &[u8], page: u16) -> (u16, u16) {
    let value = unsigned(data);
    if data.len() == 4 {
        ((value >> 16) as u16, value as u16)
    } else {
        (page, value as u16)
    }
}

/// Walk `bytes` and return its Input layout.
pub fn parse(bytes: &[u8]) -> Result<ReportLayout, ReportError> {
    let mut fields = [None; MAX_FIELDS];
    let mut field_count = 0;
    let totals = walk(bytes, &mut |item| {
        if item.kind == MainKind::Input {
            *fields.get_mut(field_count).ok_or(ReportError::TooManyFields)? = Some(*item.field);
            field_count += 1;
        }
        Ok(())
    })?;
    if field_count == 0 {
        return Err(ReportError::NoInput);
    }
    Ok(ReportLayout {
        fields,
        field_count,
        uses_report_ids: totals.uses_report_ids,
        input_bits: totals.input_bits,
        output_bits: totals.output_bits,
        feature_bits: totals.feature_bits,
        collections: totals.collections,
        first_application_page: totals.first_application_page,
        first_application: totals.first_application,
    })
}

/// How large what a field tells is outside the device: its physical range
/// in `unit`, times ten to the power of `exponent` (HID 1.11, 6.2.2.7).
#[cfg(any(test, protected_desktop))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub min: i32,
    pub max: i32,
    pub unit: u32,
    pub exponent: u32,
}

/// One main item with something in it, as `walk` finds it.
pub struct Item<'a> {
    pub kind: MainKind,
    pub field: &'a Field,
    #[cfg(any(test, protected_desktop))]
    pub span: Span,
    /// The innermost collection: its number, from 1, its page and usage.
    #[cfg(any(test, protected_desktop))]
    pub group: (u32, u16, u16),
}

/// What a descriptor says in all.
#[derive(Default)]
pub struct Totals {
    uses_report_ids: bool,
    input_bits: u32,
    output_bits: u32,
    feature_bits: u32,
    collections: u32,
    first_application_page: u16,
    first_application: u16,
}

/// Go through all of `bytes`, telling `each` every field in its order.
pub fn walk(
    bytes: &[u8],
    each: &mut dyn FnMut(&Item<'_>) -> Result<(), ReportError>,
) -> Result<Totals, ReportError> {
    let mut layout = Totals::default();
    let mut globals = Globals::default();
    let mut stack = [Globals::default(); MAX_STACK];
    let mut depth = 0usize;
    let mut locals = Locals::default();
    #[cfg(any(test, protected_desktop))]
    let mut numbers = [0u32; MAX_COLLECTIONS];
    // (page, usage, is_application) of each open collection.
    let mut open = [(0u16, 0u16, false); MAX_COLLECTIONS];
    let mut nesting = 0usize;
    let mut saw_id = false;
    let mut saw_main_without_id = false;
    // Bit cursors per main kind; reports with IDs keep one cursor per ID
    // for the first ID only, which is all the layout totals report.
    let mut cursor = [0u32; 3];
    let mut first_id: Option<u8> = None;
    let mut cursors_by_id = [(0u8, [0u32; 3]); MAX_IDS];
    let mut ids = 0usize;

    let mut at = 0usize;
    while at < bytes.len() {
        let prefix = bytes[at];
        if prefix == 0xfe {
            return Err(ReportError::LongItem);
        }
        let size = match prefix & 0x3 {
            3 => 4,
            n => usize::from(n),
        };
        let kind = (prefix >> 2) & 0x3;
        let tag = prefix >> 4;
        if at + 1 + size > bytes.len() {
            return Err(ReportError::Truncated);
        }
        let data = &bytes[at + 1..at + 1 + size];
        at += 1 + size;
        match kind {
            0 => match tag {
                0x8 | 0x9 | 0xb => {
                    let main = match tag {
                        0x8 => MainKind::Input,
                        0x9 => MainKind::Output,
                        _ => MainKind::Feature,
                    };
                    let (Some(report_size), Some(report_count)) =
                        (globals.report_size, globals.report_count)
                    else {
                        return Err(ReportError::MissingSize);
                    };
                    if report_size == 0 {
                        return Err(ReportError::MissingSize);
                    }
                    if report_size > MAX_REPORT_SIZE {
                        return Err(ReportError::FieldTooWide);
                    }
                    if saw_id && globals.report_id == 0 {
                        return Err(ReportError::MixedReportIds);
                    }
                    if !saw_id {
                        saw_main_without_id = true;
                    }
                    if globals.logical_min > globals.logical_max
                        && !(globals.logical_min >= 0 && globals.logical_max < 0)
                    {
                        // A negative maximum with a non-negative minimum
                        // is the common "unsigned value written signed"
                        // case; anything else above the max is broken.
                        return Err(ReportError::BadLogicalRange);
                    }
                    let (usage_min, usage_max) = match (locals.usage_min, locals.usage_max) {
                        (None, None) => (0, 0),
                        (Some((pa, a)), Some((pb, b))) => {
                            if pa != pb || a > b {
                                return Err(ReportError::BadUsageRange);
                            }
                            (a, b)
                        }
                        _ => return Err(ReportError::BadUsageRange),
                    };
                    let flags = unsigned(data);
                    let slot = match main {
                        MainKind::Input => 0,
                        MainKind::Output => 1,
                        MainKind::Feature => 2,
                    };
                    let cursors = if globals.report_id == 0 {
                        &mut cursor
                    } else {
                        let id = globals.report_id;
                        let found = cursors_by_id[..ids].iter().position(|(i, _)| *i == id);
                        let index = match found {
                            Some(index) => index,
                            None => {
                                if ids == cursors_by_id.len() {
                                    return Err(ReportError::TooManyFields);
                                }
                                cursors_by_id[ids] = (id, [0; 3]);
                                ids += 1;
                                ids - 1
                            }
                        };
                        &mut cursors_by_id[index].1
                    };
                    let bits = report_size
                        .checked_mul(report_count)
                        .ok_or(ReportError::ReportTooLong)?;
                    let offset = cursors[slot];
                    let end = offset.checked_add(bits).ok_or(ReportError::ReportTooLong)?;
                    if end > if main == MainKind::Feature { MAX_FEATURE_BITS } else { MAX_REPORT_BITS } {
                        return Err(ReportError::ReportTooLong);
                    }
                    cursors[slot] = end;
                    if first_id.is_none() {
                        first_id = Some(globals.report_id);
                    }
                    if Some(globals.report_id) == first_id {
                        match main {
                            MainKind::Input => layout.input_bits = end,
                            MainKind::Output => layout.output_bits = end,
                            MainKind::Feature => layout.feature_bits = end,
                        }
                    }
                    if report_count > 0 {
                        let page = if locals.usages_len > 0 {
                            locals.usage_pages[0]
                        } else if let Some((page, _)) = locals.usage_min {
                            page
                        } else {
                            globals.usage_page
                        };
                        let (application_page, application) = open[..nesting]
                            .iter()
                            .rev()
                            .find(|c| c.2)
                            .map(|c| (c.0, c.1))
                            .unwrap_or((0, 0));
                        let field = Field {
                            report_id: globals.report_id,
                            bit_offset: offset,
                            size: report_size,
                            count: report_count,
                            flags,
                            usage_page: page,
                            usage_min,
                            usage_max,
                            usages: locals.usages,
                            usages_len: locals.usages_len as u8,
                            logical_min: globals.logical_min,
                            logical_max: globals.logical_max,
                            application_page,
                            application,
                        };
                        each(&Item {
                            kind: main,
                            field: &field,
                            #[cfg(any(test, protected_desktop))]
                            span: globals.span,
                            #[cfg(any(test, protected_desktop))]
                            group: nesting.checked_sub(1).map_or((0, 0, 0), |last| {
                                (numbers[last], open[last].0, open[last].1)
                            }),
                        })?;
                    }
                    locals = Locals::default();
                }
                0xa => {
                    if nesting == MAX_COLLECTIONS {
                        return Err(ReportError::CollectionOverflow);
                    }
                    let application = unsigned(data) == 1;
                    let (page, usage) = if locals.usages_len > 0 {
                        (locals.usage_pages[0], locals.usages[0])
                    } else {
                        (globals.usage_page, 0)
                    };
                    if application && layout.collections == 0 {
                        layout.first_application_page = page;
                        layout.first_application = usage;
                    }
                    open[nesting] = (page, usage, application);
                    layout.collections += 1;
                    #[cfg(any(test, protected_desktop))]
                    {
                        numbers[nesting] = layout.collections;
                    }
                    nesting += 1;
                    locals = Locals::default();
                }
                0xc => {
                    if nesting == 0 {
                        return Err(ReportError::CollectionUnderflow);
                    }
                    nesting -= 1;
                    locals = Locals::default();
                }
                other => return Err(ReportError::UnknownTag(other)),
            },
            1 => match tag {
                0x0 => globals.usage_page = unsigned(data) as u16,
                0x1 => globals.logical_min = signed(data),
                0x2 => {
                    // Logical Maximum is signed too, but a one- or
                    // two-byte maximum above the signed range with a
                    // non-negative minimum means the unsigned value.
                    let value = signed(data);
                    globals.logical_max = if value < 0 && globals.logical_min >= 0 && data.len() < 4
                    {
                        unsigned(data) as i32
                    } else {
                        value
                    };
                }
                #[cfg(any(test, protected_desktop))]
                0x3 => globals.span.min = signed(data),
                #[cfg(any(test, protected_desktop))]
                0x4 => globals.span.max = signed(data),
                #[cfg(any(test, protected_desktop))]
                0x5 => globals.span.exponent = unsigned(data),
                #[cfg(any(test, protected_desktop))]
                0x6 => globals.span.unit = unsigned(data),
                #[cfg(not(any(test, protected_desktop)))]
                0x3 | 0x4 | 0x5 | 0x6 => {} // physical range, unit exponent, unit
                0x7 => globals.report_size = Some(unsigned(data)),
                0x8 => {
                    let id = unsigned(data);
                    if id == 0 || id > 0xff {
                        return Err(ReportError::BadReportId);
                    }
                    if saw_main_without_id {
                        return Err(ReportError::MixedReportIds);
                    }
                    saw_id = true;
                    layout.uses_report_ids = true;
                    globals.report_id = id as u8;
                }
                0x9 => globals.report_count = Some(unsigned(data)),
                0xa => {
                    if depth == MAX_STACK {
                        return Err(ReportError::StackOverflow);
                    }
                    stack[depth] = globals;
                    depth += 1;
                }
                0xb => {
                    if depth == 0 {
                        return Err(ReportError::StackUnderflow);
                    }
                    depth -= 1;
                    globals = stack[depth];
                }
                other => return Err(ReportError::UnknownTag(other)),
            },
            2 => match tag {
                0x0 => {
                    if locals.usages_len == MAX_USAGES {
                        return Err(ReportError::TooManyUsages);
                    }
                    let (page, usage) = usage_value(data, globals.usage_page);
                    locals.usages[locals.usages_len] = usage;
                    locals.usage_pages[locals.usages_len] = page;
                    locals.usages_len += 1;
                }
                0x1 => locals.usage_min = Some(usage_value(data, globals.usage_page)),
                0x2 => locals.usage_max = Some(usage_value(data, globals.usage_page)),
                // Designator, string and delimiter items carry no layout.
                0x3 | 0x4 | 0x5 | 0x7 | 0x8 | 0x9 | 0xa => {}
                other => return Err(ReportError::UnknownTag(other)),
            },
            _ => return Err(ReportError::ReservedType),
        }
    }
    if nesting != 0 {
        return Err(ReportError::UnclosedCollection);
    }
    Ok(layout)
}

/// Read element `index` of `field` from a report body (report ID byte
/// already stripped), sign-extended when the field's logical minimum is
/// negative.
pub fn extract(body: &[u8], field: &Field, index: u32) -> Option<i32> {
    if index >= field.count {
        return None;
    }
    bits(body, field.bit_offset + index * field.size, field.size, field.logical_min < 0)
}

/// `size` bits of `body` from bit `start` on, with a sign or not.
pub fn bits(body: &[u8], start: u32, size: u32, sign: bool) -> Option<i32> {
    let end = start + size;
    if end.div_ceil(8) as usize > body.len() {
        return None;
    }
    let mut value = 0u64;
    for bit in 0..size {
        let at = start + bit;
        let byte = body[(at / 8) as usize];
        if (byte >> (at % 8)) & 1 != 0 {
            value |= 1 << bit;
        }
    }
    if sign && size < 64 && value & (1 << (size - 1)) != 0 {
        value |= !0u64 << size;
    }
    Some(value as i64 as i32)
}

/// The boot keyboard report the boot protocol promises: eight modifier
/// bits (usages E0..E7), one constant byte, six one-byte key array slots
/// over the keyboard page.
#[cfg(any(test, feature = "xhci-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardLayout {
    pub modifiers_offset: u32,
    pub keys_offset: u32,
    pub keys: u32,
    pub key_usage_max: u16,
    pub led_bits: u32,
    pub input_bytes: u32,
}

/// Check that a keyboard's descriptor describes the boot report the
/// driver parses: modifiers at bit 0, keys at bit 16, six slots.
#[cfg(any(test, feature = "xhci-smoke"))]
pub fn boot_keyboard_layout(layout: &ReportLayout) -> Option<KeyboardLayout> {
    if layout.uses_report_ids
        || layout.first_application_page != PAGE_GENERIC_DESKTOP
        || layout.first_application != USAGE_KEYBOARD
    {
        return None;
    }
    let mut modifiers = None;
    let mut keys = None;
    for field in layout.fields() {
        if field.is_constant() || field.usage_page != PAGE_KEYBOARD {
            continue;
        }
        if field.is_variable() && field.size == 1 && field.count == 8 {
            if field.usage_of(0) == Some(0xe0) && field.usage_of(7) == Some(0xe7) {
                modifiers = Some(field.bit_offset);
            }
        } else if !field.is_variable() && field.size == 8 {
            keys = Some((field.bit_offset, field.count, field.usage_max));
        }
    }
    let modifiers_offset = modifiers?;
    let (keys_offset, count, key_usage_max) = keys?;
    if modifiers_offset != 0 || keys_offset != 16 || count != 6 || layout.input_bits != 64 {
        return None;
    }
    Some(KeyboardLayout {
        modifiers_offset,
        keys_offset,
        keys: count,
        key_usage_max,
        led_bits: layout.output_bits,
        input_bytes: layout.input_bytes(0),
    })
}

/// Where a keyboard's modifiers and its list of held keys are, in whatever
/// report it has them (a Bluetooth keyboard has no boot protocol to go by).
#[cfg(any(test, protected_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeysLayout {
    modifiers: Field,
    keys: Field,
}

/// None for one that is no keyboard, or tells of its keys a bit each.
#[cfg(any(test, protected_desktop))]
pub fn keys_layout(layout: &ReportLayout) -> Option<KeysLayout> {
    let of_keys = |field: &&Field| {
        !field.is_constant() && field.usage_page == PAGE_KEYBOARD
            && (field.application_page, field.application) == (PAGE_GENERIC_DESKTOP, USAGE_KEYBOARD)
    };
    let modifiers = *layout.fields().filter(of_keys).find(|field| {
        field.is_variable() && (field.size, field.count) == (1, 8) && field.usage_of(0) == Some(0xe0) && field.usage_of(7) == Some(0xe7)
    })?;
    let keys = *layout.fields().filter(of_keys).find(|field| {
        !field.is_variable() && field.size == 8 && field.logical_min >= 0 && field.report_id == modifiers.report_id
    })?;
    Some(KeysLayout { modifiers, keys })
}

/// The modifiers and the first six keys a report says are held; none if it
/// is of another kind.
#[cfg(any(test, protected_desktop))]
pub fn decode_keys(layout: &KeysLayout, report: &[u8]) -> Option<(u8, [u8; 6])> {
    let body = match (layout.keys.report_id, report) {
        (0, _) => report,
        (id, [first, body @ ..]) if *first == id => body,
        _ => return None,
    };
    let modifiers = extract(body, &Field { count: 1, size: 8, ..layout.modifiers }, 0)? as u8;
    let (mut held, mut count) = ([0; 6], 0);
    for index in 0..layout.keys.count {
        // Values count from the first usage, which is 0 on most.
        let value = extract(body, &layout.keys, index)? & 0xff;
        let usage = i32::from(layout.keys.usage_min) + value - layout.keys.logical_min;
        if value >= layout.keys.logical_min && usage > 0 && usage <= 0xff && count < held.len() {
            held[count] = usage as u8;
            count += 1;
        }
    }
    Some((modifiers, held))
}

/// Where a pointer's buttons, X, Y and wheel are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerLayout {
    pub report_id: u8,
    pub buttons: Field,
    pub x: (Field, u32),
    pub y: (Field, u32),
    pub wheel: Option<(Field, u32)>,
    pub absolute: bool,
}

impl PointerLayout {
    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn button_count(&self) -> u32 {
        self.buttons.count
    }
}

/// Find a mouse's or tablet's fields: buttons on the button page, X and Y
/// on the generic desktop page in one report, both absolute or both
/// relative.
pub fn pointer_layout(layout: &ReportLayout) -> Option<PointerLayout> {
    if layout.first_application_page != PAGE_GENERIC_DESKTOP
        || (layout.first_application != USAGE_MOUSE && layout.first_application != USAGE_POINTER)
    {
        return None;
    }
    let (x, xi) = layout.find(PAGE_GENERIC_DESKTOP, USAGE_X)?;
    let (y, yi) = layout.find(PAGE_GENERIC_DESKTOP, USAGE_Y)?;
    if x.report_id != y.report_id || x.is_relative() != y.is_relative() {
        return None;
    }
    let buttons = *layout.fields().find(|f| {
        !f.is_constant()
            && f.is_variable()
            && f.usage_page == PAGE_BUTTON
            && f.size == 1
            && f.report_id == x.report_id
    })?;
    let wheel = layout
        .find(PAGE_GENERIC_DESKTOP, USAGE_WHEEL)
        .filter(|(w, _)| w.report_id == x.report_id)
        .map(|(w, i)| (*w, i));
    Some(PointerLayout {
        report_id: x.report_id,
        buttons,
        x: (*x, xi),
        y: (*y, yi),
        wheel,
        absolute: !x.is_relative(),
    })
}

/// One decoded pointer report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerState {
    pub buttons: u32,
    pub x: i32,
    pub y: i32,
    pub wheel: i32,
}

/// Decode a pointer report (with its ID byte, if the layout uses IDs).
pub fn decode_pointer(pointer: &PointerLayout, report: &[u8]) -> Option<PointerState> {
    let body = if pointer.report_id != 0 {
        if report.first() != Some(&pointer.report_id) {
            return None;
        }
        &report[1..]
    } else {
        report
    };
    let mut buttons = 0u32;
    for index in 0..pointer.buttons.count.min(32) {
        if extract(body, &pointer.buttons, index)? != 0 {
            buttons |= 1 << index;
        }
    }
    let wheel = match pointer.wheel {
        Some((field, index)) => extract(body, &field, index)?,
        None => 0,
    };
    Some(PointerState {
        buttons,
        x: extract(body, &pointer.x.0, pointer.x.1)?,
        y: extract(body, &pointer.y.0, pointer.y.1)?,
        wheel,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boot keyboard descriptor from HID 1.11 Appendix B.1.
    const BOOT_KEYBOARD: &[u8] = &[
        0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25,
        0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05,
        0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91,
        0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65, 0x05, 0x07, 0x19, 0x00, 0x29, 0x65,
        0x81, 0x00, 0xc0,
    ];

    /// An absolute pointer shaped like a USB tablet: five buttons, three
    /// pad bits, 16-bit X and Y up to 0x7fff, a relative signed wheel.
    const TABLET: &[u8] = &[
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29,
        0x05, 0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x03,
        0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x00, 0x26, 0xff, 0x7f, 0x35, 0x00,
        0x46, 0xff, 0x7f, 0x75, 0x10, 0x95, 0x02, 0x81, 0x02, 0x05, 0x01, 0x09, 0x38, 0x15, 0x81,
        0x25, 0x7f, 0x35, 0x00, 0x45, 0x00, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06, 0xc0, 0xc0,
    ];

    /// A relative mouse with a report ID, 8-bit signed X/Y/wheel.
    const MOUSE_WITH_ID: &[u8] = &[
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x02, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19,
        0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01,
        0x75, 0x05, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25,
        0x7f, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06, 0xc0, 0xc0,
    ];

    #[test]
    fn boot_keyboard_matches_the_boot_report() {
        let layout = parse(BOOT_KEYBOARD).unwrap();
        assert_eq!(layout.field_count, 3);
        assert_eq!(layout.input_bits, 64);
        assert_eq!(layout.output_bits, 8);
        assert_eq!(layout.input_bytes(0), 8);
        assert!(!layout.uses_report_ids);
        let keyboard = boot_keyboard_layout(&layout).unwrap();
        assert_eq!(keyboard.keys_offset, 16);
        assert_eq!(keyboard.keys, 6);
        assert_eq!(keyboard.key_usage_max, 0x65);
        assert_eq!(keyboard.led_bits, 8);
        assert!(pointer_layout(&layout).is_none());
    }

    /// A keyboard whose key array declares Logical Maximum 0xff in one
    /// byte (signed -1): with a non-negative minimum it means 255.
    const KEYBOARD_FULL_RANGE: &[u8] = &[
        0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x75, 0x01, 0x95, 0x08, 0x05, 0x07, 0x19, 0xe0, 0x29,
        0xe7, 0x15, 0x00, 0x25, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05,
        0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91,
        0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0xff, 0x05, 0x07, 0x19, 0x00, 0x29, 0xff,
        0x81, 0x00, 0xc0,
    ];

    #[test]
    fn one_byte_maximum_above_the_signed_range_reads_unsigned() {
        let layout = parse(KEYBOARD_FULL_RANGE).unwrap();
        let keyboard = boot_keyboard_layout(&layout).unwrap();
        assert_eq!(keyboard.key_usage_max, 0xff);
        let keys = layout
            .fields()
            .find(|f| !f.is_variable() && !f.is_constant())
            .unwrap();
        assert_eq!((keys.logical_min, keys.logical_max), (0, 255));
        assert_eq!(extract(&[0, 0, 0xfe, 0, 0, 0, 0, 0], keys, 0), Some(0xfe));
    }

    #[test]
    fn keyboard_with_keys_moved_is_not_boot_compatible() {
        let mut moved = BOOT_KEYBOARD.to_vec();
        // Drop the reserved byte (Report Count 1, Report Size 8, Input
        // Constant): keys would start at bit 8.
        let at = moved
            .windows(6)
            .position(|w| w == [0x95, 0x01, 0x75, 0x08, 0x81, 0x01])
            .unwrap();
        moved.drain(at..at + 6);
        let layout = parse(&moved).unwrap();
        assert_eq!(layout.input_bits, 56);
        assert!(boot_keyboard_layout(&layout).is_none());
    }

    #[test]
    fn tablet_pointer_decodes_absolute_coordinates() {
        let layout = parse(TABLET).unwrap();
        assert_eq!(layout.input_bits, 48);
        assert_eq!(layout.input_bytes(0), 6);
        assert_eq!(layout.collections, 2);
        let pointer = pointer_layout(&layout).unwrap();
        assert!(pointer.absolute);
        assert_eq!(pointer.button_count(), 5);
        assert_eq!(pointer.x.0.bit_offset, 8);
        assert_eq!(pointer.x.0.size, 16);
        assert_eq!(pointer.x.0.logical_max, 0x7fff);
        assert_eq!(pointer.y.1, 1);
        let (wheel, _) = pointer.wheel.unwrap();
        assert!(wheel.is_relative());
        assert_eq!(wheel.logical_min, -127);

        let state = decode_pointer(&pointer, &[0x05, 0x34, 0x12, 0xff, 0x7f, 0xfe]).unwrap();
        assert_eq!(
            state,
            PointerState {
                buttons: 0b101,
                x: 0x1234,
                y: 0x7fff,
                wheel: -2
            }
        );
        let idle = decode_pointer(&pointer, &[0; 6]).unwrap();
        assert_eq!(
            idle,
            PointerState {
                buttons: 0,
                x: 0,
                y: 0,
                wheel: 0
            }
        );
        assert!(decode_pointer(&pointer, &[0; 5]).is_none());
    }

    #[test]
    fn relative_mouse_with_report_id() {
        let layout = parse(MOUSE_WITH_ID).unwrap();
        assert!(layout.uses_report_ids);
        assert_eq!(layout.input_bytes(2), 5);
        let pointer = pointer_layout(&layout).unwrap();
        assert!(!pointer.absolute);
        assert_eq!(pointer.report_id, 2);
        let state = decode_pointer(&pointer, &[2, 0x02, 0x05, 0xfb, 0x01]).unwrap();
        assert_eq!(
            state,
            PointerState {
                buttons: 0b10,
                x: 5,
                y: -5,
                wheel: 1
            }
        );
        assert!(decode_pointer(&pointer, &[1, 0, 0, 0, 0]).is_none());
    }

    #[test]
    fn a_keyboard_is_read_by_its_map() {
        let keys = keys_layout(&parse(BOOT_KEYBOARD).unwrap()).unwrap();
        assert_eq!(decode_keys(&keys, &[2, 0, 4, 5, 0, 0, 0, 0]), Some((2, [4, 5, 0, 0, 0, 0])));
        assert_eq!(decode_keys(&keys, &[0, 0, 1, 1, 1, 1, 1, 1]), Some((0, [1; 6])));
        assert_eq!(decode_keys(&keys, &[2, 0, 4]), None);
        // With a number, and without the byte between.
        let mut numbered = BOOT_KEYBOARD[..6].to_vec();
        numbered.extend([0x85, 3]);
        numbered.extend(&BOOT_KEYBOARD[6..22]);
        numbered.extend(&BOOT_KEYBOARD[46..]);
        let keys = keys_layout(&parse(&numbered).unwrap()).unwrap();
        assert_eq!(decode_keys(&keys, &[3, 1, 4, 0, 6, 0, 0, 0]), Some((1, [4, 6, 0, 0, 0, 0])));
        assert_eq!(decode_keys(&keys, &[2, 1, 4, 0, 6, 0, 0, 0]), None);
        assert_eq!(keys_layout(&parse(MOUSE_WITH_ID).unwrap()), None);
        assert_eq!(keys_layout(&parse(TABLET).unwrap()), None);
    }

    #[test]
    fn malformed_descriptors_are_refused() {
        assert_eq!(parse(&[0x05]), Err(ReportError::Truncated));
        assert_eq!(parse(&[0xfe, 0x00, 0x00]), Err(ReportError::LongItem));
        assert_eq!(parse(&[0x0c]), Err(ReportError::ReservedType));
        assert_eq!(parse(&[0xc0]), Err(ReportError::CollectionUnderflow));
        assert_eq!(parse(&[0xb4]), Err(ReportError::StackUnderflow));
        assert_eq!(parse(&[0x81, 0x02]), Err(ReportError::MissingSize));
        assert_eq!(
            parse(&[0x75, 0x21, 0x95, 0x01, 0x81, 0x02]),
            Err(ReportError::FieldTooWide)
        );
        assert_eq!(parse(&[0xa1, 0x01]), Err(ReportError::UnclosedCollection));
        assert_eq!(parse(&[0x85, 0x00]), Err(ReportError::BadReportId));
        assert_eq!(parse(&[0x05, 0x01]), Err(ReportError::NoInput));
        assert_eq!(
            parse(&[0x19, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02]),
            Err(ReportError::BadUsageRange)
        );
        assert_eq!(
            parse(&[0x19, 0x05, 0x29, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02]),
            Err(ReportError::BadUsageRange)
        );
        // 65 bytes of input.
        assert_eq!(
            parse(&[0x75, 0x08, 0x95, 0x41, 0x81, 0x02]),
            Err(ReportError::ReportTooLong)
        );
        // An unnumbered main item, then a report ID.
        assert_eq!(
            parse(&[0x75, 0x08, 0x95, 0x01, 0x81, 0x02, 0x85, 0x01, 0x81, 0x02]),
            Err(ReportError::MixedReportIds)
        );
        assert_eq!(
            parse(&[0x15, 0x05, 0x25, 0x01, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02]),
            Err(ReportError::BadLogicalRange)
        );
        let deep: Vec<u8> = core::iter::repeat_n(0xa4, MAX_STACK + 1).collect();
        assert_eq!(parse(&deep), Err(ReportError::StackOverflow));
        let nested: Vec<u8> = core::iter::repeat_n([0xa1, 0x00], MAX_COLLECTIONS + 1)
            .flatten()
            .collect();
        assert_eq!(parse(&nested), Err(ReportError::CollectionOverflow));
        let many: Vec<u8> = core::iter::repeat_n([0x09, 0x30], MAX_USAGES + 1)
            .flatten()
            .collect();
        assert_eq!(parse(&many), Err(ReportError::TooManyUsages));
        let fields: Vec<u8> = [0x75, 0x01, 0x95, 0x01]
            .into_iter()
            .chain(core::iter::repeat_n([0x81, 0x02], MAX_FIELDS + 1).flatten())
            .collect();
        assert_eq!(parse(&fields), Err(ReportError::TooManyFields));
    }

    #[test]
    fn push_and_pop_restore_globals() {
        // Size 8 pushed, size 1 used, popped back to 8.
        let bytes = [
            0x75, 0x08, 0x95, 0x01, 0xa4, 0x75, 0x01, 0x81, 0x02, 0xb4, 0x81, 0x02,
        ];
        let layout = parse(&bytes).unwrap();
        let sizes: Vec<u32> = layout.fields().map(|f| f.size).collect();
        assert_eq!(sizes, [1, 8]);
        assert_eq!(layout.input_bits, 9);
        assert_eq!(layout.input_bytes(0), 2);
    }

    #[test]
    fn extract_handles_unaligned_and_signed_fields() {
        let field = Field {
            report_id: 0,
            bit_offset: 3,
            size: 7,
            count: 2,
            flags: FLAG_VARIABLE,
            usage_page: PAGE_GENERIC_DESKTOP,
            usage_min: 0,
            usage_max: 0,
            usages: [0; MAX_USAGES],
            usages_len: 0,
            logical_min: -64,
            logical_max: 63,
            application_page: 0,
            application: 0,
        };
        // Element 0 = bits 3..10 = 0b1111111 (-1); element 1 = bits 10..17 = 0b0000101 (5).
        let body = [0b1111_1000, 0b0001_0111, 0b0000_0000];
        assert_eq!(extract(&body, &field, 0), Some(-1));
        assert_eq!(extract(&body, &field, 1), Some(5));
        assert_eq!(extract(&body, &field, 2), None);
        assert_eq!(extract(&body[..2], &field, 1), None);
        let unsigned = Field {
            logical_min: 0,
            logical_max: 127,
            ..field
        };
        assert_eq!(extract(&body, &unsigned, 0), Some(127));
    }

    #[test]
    fn four_byte_usage_names_its_own_page() {
        // Usage (Button 1) written as page 9 << 16 | 1 under page 1.
        let bytes = [
            0x05, 0x01, 0x0b, 0x01, 0x00, 0x09, 0x00, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02,
        ];
        let layout = parse(&bytes).unwrap();
        let field = layout.fields().next().unwrap();
        assert_eq!(field.usage_page, PAGE_BUTTON);
        assert_eq!(field.usage_of(0), Some(1));
    }
}
