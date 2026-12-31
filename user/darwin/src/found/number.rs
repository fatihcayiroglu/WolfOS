//! `NSNumber`, `NSValue`, `NSNull` and how numbers are written for people.

use alloc::{format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{alike, one_for_all, text};
use crate::{
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
    raw::{self, get, put},
};
use wolfos_cocoa::shape::{Point, Rect};
use wolfos_macho::decimal::Decimal;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    Truth(bool),
    /// A whole one, and the letter of its kind.
    Whole(i64, u8),
    Unsigned(u64),
    Real(f64, u8),
    /// An `NSDecimalNumber`; none is not a number.
    Decimal(Option<Decimal>),
}
#[derive(Default)]
struct Kept(Cell<Option<Number>>);
keeps!(Kept);
/// Any bytes, and how the compiler writes what they are.
#[derive(Default)]
struct Value {
    kind: RefCell<Vec<u8>>,
    bytes: RefCell<Vec<u8>>,
}
keeps!(Value);
#[derive(Default)]
struct Form {
    /// 0 plain, 1 with groups and three digits, 3 percent.
    style: Cell<usize>,
    least: Cell<Option<usize>>,
    most: Cell<Option<usize>>,
    whole_least: Cell<usize>,
    groups: Cell<Option<bool>>,
    decimals: Cell<Option<bool>>,
    lowest: super::Held,
    highest: super::Held,
}
keeps!(Form);

macro_rules! makes {
    ($($name:ident $init:ident $kind:ty: $make:expr;)*) => {$(
        extern "C" fn $name(_: Id, _: Sel, value: $kind) -> Id {
            make($make(value))
        }
        extern "C" fn $init(object: Id, _: Sel, value: $kind) -> Id {
            kept::<Kept>(object).0.set(Some($make(value)));
            object
        }
    )*};
}
makes! {
    new_truth init_truth bool: Number::Truth;
    new_char init_char i8: |v: i8| Number::Whole(v.into(), b'c');
    new_byte init_byte u8: |v: u8| Number::Whole(v.into(), b's');
    new_short init_short i16: |v: i16| Number::Whole(v.into(), b's');
    new_ushort init_ushort u16: |v: u16| Number::Whole(v.into(), b'i');
    new_int init_int i32: |v: i32| Number::Whole(v.into(), b'i');
    new_uint init_uint u32: |v: u32| Number::Whole(v.into(), b'q');
    new_long init_long i64: |v: i64| Number::Whole(v, b'q');
    new_ulong init_ulong u64: Number::Unsigned;
    new_float init_float f32: |v: f32| Number::Real(v.into(), b'f');
    new_double init_double f64: |v: f64| Number::Real(v, b'd');
}
/// What a decimal one is without its part after the point, if there is room for that.
fn whole_of(value: Option<Decimal>) -> Option<i128> {
    let value = value.filter(|value| value.power >= 0)?;
    let whole = i128::try_from(value.digits.checked_mul(10u128.checked_pow(value.power as u32)?)?).ok()?;
    Some(if value.minus { -whole } else { whole })
}
fn real_of(value: Option<Decimal>) -> f64 {
    value.map_or(f64::NAN, Decimal::real)
}
macro_rules! gives {
    ($($name:ident $kind:ty;)*) => {$(
        extern "C" fn $name(object: Id, _: Sel) -> $kind {
            match number(object) {
                Number::Truth(yes) => u8::from(yes) as $kind,
                Number::Whole(value, _) => value as $kind,
                Number::Unsigned(value) => value as $kind,
                Number::Real(value, _) => value as $kind,
                Number::Decimal(value) => whole_of(value).map_or(real_of(value) as $kind, |whole| whole as $kind),
            }
        }
    )*};
}
gives! { as_i8 i8; as_u8 u8; as_i16 i16; as_u16 u16; as_i32 i32; as_u32 u32; as_i64 i64; as_u64 u64; as_f32 f32; as_f64 f64; }

pub const CLASSES: &[Own] = &[
    Own { name: "NSValue", parent: "NSObject", keeps: keeping::<Value>(), does: does! {
        "initWithBytes:objCType:" value_init; "getValue:" value_give; "getValue:size:" value_give; "objCType" value_kind; "pointerValue" as_pointer; "nonretainedObjectValue" as_pointer;
        "rangeValue" as_two; "sizeValue" as_two_reals; "pointValue" as_two_reals; "rectValue" as_four_reals; "isEqual:" value_equal; "isEqualToValue:" value_equal; "hash" value_hash;
        "copyWithZone:" super::copy_is_itself;
    }, class_does: does! {
        "valueWithBytes:objCType:" value_new; "value:withObjCType:" value_new; "valueWithPointer:" of_pointer; "valueWithNonretainedObject:" of_pointer; "valueWithRange:" of_two;
        "valueWithSize:" of_two_reals; "valueWithPoint:" of_two_reals; "valueWithRect:" of_four_reals;
    } },
    Own { name: "NSNumber", parent: "NSValue", keeps: keeping::<Kept>(), does: does! {
        "initWithBool:" init_truth; "initWithChar:" init_char; "initWithUnsignedChar:" init_byte; "initWithShort:" init_short; "initWithUnsignedShort:" init_ushort; "initWithInt:" init_int;
        "initWithUnsignedInt:" init_uint; "initWithLong:" init_long; "initWithUnsignedLong:" init_ulong; "initWithLongLong:" init_long; "initWithUnsignedLongLong:" init_ulong;
        "initWithInteger:" init_long; "initWithUnsignedInteger:" init_ulong; "initWithFloat:" init_float; "initWithDouble:" init_double;
        "boolValue" as_truth; "charValue" as_i8; "unsignedCharValue" as_u8; "shortValue" as_i16; "unsignedShortValue" as_u16; "intValue" as_i32; "unsignedIntValue" as_u32; "longValue" as_i64;
        "unsignedLongValue" as_u64; "longLongValue" as_i64; "unsignedLongLongValue" as_u64; "integerValue" as_i64; "unsignedIntegerValue" as_u64; "floatValue" as_f32; "doubleValue" as_f64;
        "stringValue" shown; "description" shown; "descriptionWithLocale:" shown; "compare:" compare; "isEqual:" is_equal; "isEqualToNumber:" is_equal; "hash" hash; "objCType" kind; "getValue:" give;
    }, class_does: does! {
        "numberWithBool:" new_truth; "numberWithChar:" new_char; "numberWithUnsignedChar:" new_byte; "numberWithShort:" new_short; "numberWithUnsignedShort:" new_ushort; "numberWithInt:" new_int;
        "numberWithUnsignedInt:" new_uint; "numberWithLong:" new_long; "numberWithUnsignedLong:" new_ulong; "numberWithLongLong:" new_long; "numberWithUnsignedLongLong:" new_ulong;
        "numberWithInteger:" new_long; "numberWithUnsignedInteger:" new_ulong; "numberWithFloat:" new_float; "numberWithDouble:" new_double;
    } },
    Own { name: "NSNull", parent: "NSObject", keeps: None, does: does! {
        "description" null_shown; "retain" crate::block::same; "release" crate::block::nothing; "copyWithZone:" crate::block::same;
    }, class_does: does! { "null" null; } },
    Own { name: "NSFormatter", parent: "NSObject", keeps: None, does: does! { "stringForObjectValue:" super::none; "getObjectValue:forString:errorDescription:" no_object; }, class_does: &[] },
    Own { name: "NSNumberFormatter", parent: "NSFormatter", keeps: keeping::<Form>(), does: does! {
        "setFormatterBehavior:" ignored; "setNumberStyle:" set_style; "numberStyle" style; "setLocalizesFormat:" ignored; "setAllowsFloats:" set_decimals; "allowsFloats" decimals;
        "setHasThousandSeparators:" set_groups; "setUsesGroupingSeparator:" set_groups; "usesGroupingSeparator" groups; "minimumFractionDigits" least; "maximumFractionDigits" most; "minimumIntegerDigits" whole_least; "setMinimumFractionDigits:" set_least; "setMaximumFractionDigits:" set_most;
        "setMinimumIntegerDigits:" set_whole_least; "setMinimum:" set_lowest; "setMaximum:" set_highest; "minimum" lowest; "maximum" highest;
        "stringFromNumber:" write; "stringForObjectValue:" write; "numberFromString:" read; "getObjectValue:forString:errorDescription:" read_into;
    }, class_does: does! { "localizedStringFromNumber:numberStyle:" write_as; } },
];

fn make(number: Number) -> Id {
    let new = objc::create(objc::class("NSNumber"), 0);
    kept::<Kept>(new).0.set(Some(number));
    objc::autorelease(new)
}
pub fn whole(value: i64) -> Id {
    make(Number::Whole(value, b'q'))
}
pub fn unsigned(value: u64) -> Id {
    make(Number::Unsigned(value))
}
pub fn real(value: f64) -> Id {
    make(Number::Real(value, b'd'))
}
pub fn truth(value: bool) -> Id {
    make(Number::Truth(value))
}
pub fn set(object: Id, number: Number) {
    kept::<Kept>(object).0.set(Some(number));
}
pub fn number(object: Id) -> Number {
    kept::<Kept>(object).0.get().unwrap_or(Number::Whole(0, b'i'))
}
extern "C" fn as_truth(object: Id, _: Sel) -> bool {
    match number(object) {
        Number::Truth(yes) => yes,
        Number::Whole(value, _) => value != 0,
        Number::Unsigned(value) => value != 0,
        Number::Real(value, _) => value != 0.,
        Number::Decimal(value) => value.is_none_or(|value| value.digits != 0),
    }
}
/// As short as it can be to be the same number again, as `%0.16g` and Apple's do.
pub fn written(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value < 0. { "-inf".into() } else { "inf".into() };
    }
    let size = value.abs();
    if value != 0. && !(1e-4..1e16).contains(&size) {
        let text = format!("{value:e}");
        let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
        let power: i32 = power.parse().unwrap_or(0);
        return format!("{digits}e{}{:02}", if power < 0 { '-' } else { '+' }, power.abs());
    }
    format!("{value}")
}
extern "C" fn shown(object: Id, _: Sel) -> Id {
    text::make(&match number(object) {
        Number::Truth(yes) => format!("{}", u8::from(yes)),
        Number::Whole(value, _) => format!("{value}"),
        Number::Unsigned(value) => format!("{value}"),
        Number::Real(value, b'f') => {
            let short = value as f32;
            if short.abs() >= 1e-4 && short.abs() < 1e7 || short == 0. { format!("{short}") } else { written(value) }
        }
        Number::Real(value, _) => written(value),
        Number::Decimal(value) => super::decimal::written(value),
    })
}
fn order(a: Number, b: Number) -> core::cmp::Ordering {
    let whole = |n| match n {
        Number::Truth(yes) => Some(i128::from(yes)),
        Number::Whole(value, _) => Some(value.into()),
        Number::Unsigned(value) => Some(value.into()),
        Number::Real(..) => None,
        Number::Decimal(value) => whole_of(value),
    };
    if let (Number::Decimal(Some(a)), Number::Decimal(Some(b))) = (a, b) {
        return a.cmp(b);
    }
    let real = |n| match n {
        Number::Real(value, _) => value,
        Number::Decimal(value) => real_of(value),
        _ => whole(n).unwrap_or(0) as f64,
    };
    match (whole(a), whole(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        _ => real(a).total_cmp(&real(b)),
    }
}
extern "C" fn compare(object: Id, _: Sel, other: Id) -> isize {
    order(number(object), number(other)) as isize
}
extern "C" fn is_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSNumber")) && order(number(object), number(other)).is_eq()
}
extern "C" fn hash(object: Id, name: Sel) -> usize {
    let real = as_f64(object, name);
    if libm::trunc(real) == real && real.abs() < 1e18 { (real as i64).unsigned_abs() as usize } else { real.to_bits() as usize >> 3 }
}
extern "C" fn kind(object: Id, _: Sel) -> *const u8 {
    match number(object) {
        Number::Truth(_) | Number::Whole(_, b'c') => c"c",
        Number::Whole(_, b's') => c"s",
        Number::Whole(_, b'i') => c"i",
        Number::Whole(..) => c"q",
        Number::Unsigned(_) => c"Q",
        Number::Real(_, b'f') => c"f",
        Number::Real(..) | Number::Decimal(_) => c"d",
    }.as_ptr().cast()
}
extern "C" fn give(object: Id, name: Sel, to: *mut u8) {
    match get(kind(object, name)) {
        b'c' => put(to.cast(), as_i8(object, name)),
        b's' => put(to.cast(), as_i16(object, name)),
        b'i' => put(to.cast(), as_i32(object, name)),
        b'f' => put(to.cast(), as_f32(object, name)),
        b'd' => put(to.cast(), as_f64(object, name)),
        b'Q' => put(to.cast(), as_u64(object, name)),
        _ => put(to.cast(), as_i64(object, name)),
    }
}

// Any other value.

/// How many bytes what the compiler writes so has, and how it must lie.
fn size(kind: &mut &[u8]) -> (usize, usize) {
    let Some((&first, rest)) = kind.split_first() else { return (0, 1) };
    *kind = rest;
    match first {
        b'c' | b'C' | b'B' => (1, 1),
        b's' | b'S' => (2, 2),
        b'i' | b'I' | b'f' => (4, 4),
        b'^' => {
            size(kind);
            (8, 8)
        }
        b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' => size(kind),
        b'{' => {
            let from = kind.iter().position(|b| matches!(b, b'=' | b'}')).map_or(kind.len(), |at| if kind[at] == b'=' { at + 1 } else { at });
            *kind = &kind[from..];
            let (mut whole, mut most) = (0usize, 1);
            while !matches!(kind.first(), Some(b'}') | None) {
                let (bytes, lies) = if kind[0] == b'b' { bits(kind) } else { size(kind) };
                whole = whole.next_multiple_of(lies) + bytes;
                most = most.max(lies);
            }
            *kind = kind.get(1..).unwrap_or(&[]);
            (whole.next_multiple_of(most), most)
        }
        b'[' => {
            let digits = kind.iter().take_while(|b| b.is_ascii_digit()).count();
            let count: usize = core::str::from_utf8(&kind[..digits]).ok().and_then(|n| n.parse().ok()).unwrap_or(0);
            *kind = &kind[digits..];
            let (bytes, lies) = size(kind);
            *kind = kind.get(1..).unwrap_or(&[]);
            (count * bytes, lies)
        }
        _ => (8, 8),
    }
}
/// Fields of so many bits each, one after the other: they are in whole numbers of 32 bits.
fn bits(kind: &mut &[u8]) -> (usize, usize) {
    let mut all = 0usize;
    while let Some(rest) = kind.strip_prefix(b"b") {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        all += core::str::from_utf8(&rest[..digits]).ok().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
        *kind = &rest[digits..];
    }
    (all.div_ceil(32) * 4, 4)
}
fn fill(object: Id, bytes: &[u8], kind: &[u8]) -> Id {
    let kept = kept::<Value>(object);
    *kept.bytes.borrow_mut() = bytes.to_vec();
    *kept.kind.borrow_mut() = [kind, b"\0"].concat();
    object
}
extern "C" fn value_init(object: Id, _: Sel, at: *const u8, kind: *const u8) -> Id {
    let kind = raw::text(kind);
    fill(object, raw::bytes(at, size(&mut &*kind).0), kind)
}
extern "C" fn value_new(_: Id, name: Sel, at: *const u8, kind: *const u8) -> Id {
    objc::autorelease(value_init(objc::create(objc::class("NSValue"), 0), name, at, kind))
}
fn new_value<const N: usize>(words: [u64; N], kind: &[u8]) -> Id {
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    objc::autorelease(fill(objc::create(objc::class("NSValue"), 0), &bytes, kind))
}
extern "C" fn of_pointer(_: Id, _: Sel, at: usize) -> Id {
    new_value([at as u64], b"^v")
}
extern "C" fn of_two(_: Id, _: Sel, range: super::Range) -> Id {
    new_value([range.at as u64, range.count as u64], b"{_NSRange=QQ}")
}
extern "C" fn of_two_reals(_: Id, _: Sel, a: f64, b: f64) -> Id {
    new_value([a.to_bits(), b.to_bits()], b"{CGSize=dd}")
}
extern "C" fn of_four_reals(_: Id, _: Sel, all: Rect) -> Id {
    new_value([all.at.x, all.at.y, all.size.width, all.size.height].map(f64::to_bits), b"{CGRect={CGPoint=dd}{CGSize=dd}}")
}
fn word(object: Id, n: usize) -> u64 {
    kept::<Value>(object).bytes.borrow().get(n * 8..n * 8 + 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes)
}
extern "C" fn as_pointer(object: Id, _: Sel) -> usize {
    word(object, 0) as usize
}
extern "C" fn as_two(object: Id, _: Sel) -> super::Range {
    super::Range { at: word(object, 0) as usize, count: word(object, 1) as usize }
}
extern "C" fn as_two_reals(object: Id, _: Sel) -> Point {
    Point { x: f64::from_bits(word(object, 0)), y: f64::from_bits(word(object, 1)) }
}
pub extern "C" fn as_four_reals(object: Id, _: Sel) -> Rect {
    let [x, y, width, height] = [0, 1, 2, 3].map(|n| f64::from_bits(word(object, n)));
    Rect::new(x, y, width, height)
}
extern "C" fn value_give(object: Id, _: Sel, to: *mut u8) {
    let bytes = kept::<Value>(object).bytes.borrow();
    raw::room(to, bytes.len()).copy_from_slice(&bytes);
}
extern "C" fn value_kind(object: Id, _: Sel) -> *const u8 {
    kept::<Value>(object).kind.borrow().as_ptr()
}
extern "C" fn value_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::class_of(object) == objc::class_of(other) && *kept::<Value>(object).bytes.borrow() == *kept::<Value>(other).bytes.borrow()
}
extern "C" fn value_hash(object: Id, _: Sel) -> usize {
    word(object, 0) as usize >> 3
}

extern "C" fn null(_: Id, _: Sel) -> Id {
    nothing()
}
pub fn nothing() -> Id {
    one_for_all!("NSNull")
}
extern "C" fn null_shown(_: Id, _: Sel) -> Id {
    text::make("<null>")
}

// Written for people, in English.

extern "C" fn ignored(_: Id, _: Sel, _: usize) {}
extern "C" fn no_object(_: Id, _: Sel, _: *mut Id, _: Id, _: *mut Id) -> bool {
    false
}
macro_rules! sets {
    ($($set:ident $get:ident $field:ident $kind:ty: $to:expr, $from:expr;)*) => {$(
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            kept::<Form>(object).$field.set($to(value));
        }
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            $from(kept::<Form>(object).$field.get())
        }
    )*};
}
sets! {
    set_style style style usize: |v| v, |v| v;
    set_decimals decimals decimals bool: Some, |v: Option<bool>| v.unwrap_or(true);
    set_groups groups groups bool: Some, |v: Option<bool>| v.unwrap_or(false);
    set_least least least usize: Some, |v: Option<usize>| v.unwrap_or(0);
    set_most most most usize: Some, |v: Option<usize>| v.unwrap_or(0);
    set_whole_least whole_least whole_least usize: |v| v, |v| v;
    set_lowest lowest lowest Id: |v| v, |v| v;
    set_highest highest highest Id: |v| v, |v| v;
}
fn form(object: Id, value: f64) -> String {
    let kept = kept::<Form>(object);
    let style = kept.style.get();
    let most = if kept.decimals.get() == Some(false) { 0 } else { kept.most.get().unwrap_or(if style == 1 { 3 } else { 0 }) }.max(kept.least.get().unwrap_or(0)).min(20);
    let value = if style == 3 { value * 100. } else { value };
    let mut text = format!("{:.most$}", value.abs());
    if let Some((whole, part)) = text.split_once('.') {
        let least = kept.least.get().unwrap_or(0);
        let mut part = part;
        while part.len() > least && part.ends_with('0') {
            part = &part[..part.len() - 1];
        }
        text = if part.is_empty() { whole.into() } else { format!("{whole}.{part}") };
    }
    let count = text.find('.').unwrap_or(text.len());
    for _ in count..kept.whole_least.get().min(64) {
        text.insert(0, '0');
    }
    if kept.groups.get().unwrap_or(style == 1) {
        let mut at = text.find('.').unwrap_or(text.len());
        while at > 3 {
            at -= 3;
            text.insert(at, ',');
        }
    }
    let minus = if value < 0. && text.bytes().any(|b| (b'1'..=b'9').contains(&b)) { "-" } else { "" };
    format!("{minus}{text}{}", if style == 3 { "%" } else { "" })
}
extern "C" fn write(object: Id, _: Sel, value: Id) -> Id {
    if value.is_null() || !objc::is_kind(value, objc::class("NSNumber")) { null_mut() } else { text::make(&form(object, send!(value, "doubleValue"; f64))) }
}
extern "C" fn write_as(_: Id, name: Sel, value: Id, style: usize) -> Id {
    let form = objc::autorelease(objc::new("NSNumberFormatter"));
    set_style(form, name, style);
    write(form, name, value)
}
fn parsed(object: Id, text: &str) -> Option<f64> {
    let kept = kept::<Form>(object);
    let plain = text.trim().replace(',', "");
    let (plain, by) = plain.strip_suffix('%').filter(|_| kept.style.get() == 3).map_or((&*plain, 1.), |rest| (rest, 0.01));
    if plain.is_empty() || !plain.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) {
        return None;
    }
    let value = plain.parse::<f64>().ok()? * by;
    let is_whole = libm::trunc(value) == value;
    let limit = |at: &super::Held| (!at.get().is_null()).then(|| send!(at.get(), "doubleValue"; f64));
    if kept.decimals.get() == Some(false) && !is_whole || limit(&kept.lowest).is_some_and(|low| value < low) || limit(&kept.highest).is_some_and(|high| value > high) {
        return None;
    }
    Some(value)
}
extern "C" fn read(object: Id, _: Sel, text: Id) -> Id {
    parsed(object, &text::shown(text)).map_or(null_mut(), |value| if libm::trunc(value) == value && value.abs() < 9e18 { whole(value as i64) } else { real(value) })
}
extern "C" fn read_into(object: Id, name: Sel, to: *mut Id, text: Id, error: *mut Id) -> bool {
    let value = read(object, name, text);
    if value.is_null() {
        crate::raw::maybe(error, text::make("The value is not a number that fits here."));
        return false;
    }
    crate::raw::maybe(to, value);
    true
}

// Core Foundation.

/// Its numbers for kinds: how many bytes, and whether it is a real one.
fn cf_kind(kind: isize) -> Option<(usize, bool)> {
    Some(match kind {
        1 | 7 => (1, false),
        2 | 8 => (2, false),
        3 | 9 => (4, false),
        4 | 10 | 11 | 14 | 15 => (8, false),
        5 | 12 => (4, true),
        6 | 13 | 16 => (8, true),
        _ => return None,
    })
}
extern "C" fn cf_make(_: Id, kind: isize, at: *const u8) -> Id {
    let number = match cf_kind(kind) {
        Some((1, _)) => Number::Whole(get(at.cast::<i8>()).into(), b'c'),
        Some((2, _)) => Number::Whole(get(at.cast::<i16>()).into(), b's'),
        Some((4, false)) => Number::Whole(get(at.cast::<i32>()).into(), b'i'),
        Some((4, true)) => Number::Real(get(at.cast::<f32>()).into(), b'f'),
        Some((_, false)) => Number::Whole(get(at.cast::<i64>()), b'q'),
        Some((_, true)) => Number::Real(get(at.cast::<f64>()), b'd'),
        None => return null_mut(),
    };
    objc::retain(make(number))
}
extern "C" fn cf_give(object: Id, kind: isize, to: *mut u8) -> bool {
    let (whole, real) = (send!(object, "longLongValue"; i64), send!(object, "doubleValue"; f64));
    match cf_kind(kind) {
        Some((1, _)) => put(to.cast(), whole as i8),
        Some((2, _)) => put(to.cast(), whole as i16),
        Some((4, false)) => put(to.cast(), whole as i32),
        Some((4, true)) => put(to.cast(), real as f32),
        Some((_, false)) => put(to.cast(), whole),
        Some((_, true)) => put(to.cast(), real),
        None => return false,
    }
    // Whether it is the same number there.
    match cf_kind(kind) {
        Some((4, true)) => f64::from(real as f32) == real,
        Some((_, true)) => true,
        Some((bytes, false)) => {
            let shift = 64 - bytes * 8;
            whole as f64 == real && whole << shift >> shift == whole
        }
        None => false,
    }
}
extern "C" fn cf_truth(object: Id) -> bool {
    send!(object, "boolValue"; bool)
}
extern "C" fn cf_is_real(object: Id) -> bool {
    matches!(number(object), Number::Real(..) | Number::Decimal(_))
}
extern "C" fn cf_order(a: Id, b: Id, _: Id) -> isize {
    if alike(a, b) { 0 } else { order(number(a), number(b)) as isize }
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_CFNumberCreate" => cf_make as *const (),
        "_CFNumberGetValue" => cf_give as *const (),
        "_CFNumberIsFloatType" => cf_is_real as *const (),
        "_CFNumberCompare" => cf_order as *const (),
        "_CFBooleanGetValue" => cf_truth as *const (),
        "_kCFBooleanTrue" => super::value(objc::retain(truth(true))),
        "_kCFBooleanFalse" => super::value(objc::retain(truth(false))),
        "_kCFNull" => super::value(nothing()),
        // The empty ones of literals.
        "___NSArray0__" => super::value(objc::retain(super::list::make(&[]))),
        "___NSDictionary0__" => super::value(objc::retain(super::table::make(&[]))),
        _ => return None,
    })
}
