//! `NSDecimal` and `NSDecimalNumber`: sums as people do them, without the errors of twos (ADR-0584).

use alloc::format;
use core::{
    cell::Cell,
    ptr::null_mut,
    sync::atomic::{AtomicPtr, Ordering},
};

use wolfos_macho::decimal::{Decimal, Raw, Round, Said};

use super::{
    constant,
    number::{self, Number},
    raise, text,
};
use crate::{
    objc::{self, Id, Own, Sel, class, does, keeping, keeps, kept, send},
    raw::{get, put},
};

/// How a sum is cut, and which of its faults are thrown.
struct Handler {
    round: Cell<Round>,
    places: Cell<i16>,
    /// Not exact, too small, too big, by zero.
    throws: Cell<[bool; 4]>,
}
impl Default for Handler {
    fn default() -> Self {
        Self { round: Cell::new(0), places: Cell::new(NO_PLACES), throws: Cell::new([false, true, true, true]) }
    }
}
keeps!(Handler);
/// As many digits as there are.
const NO_PLACES: i16 = i16::MAX;

type Two = extern "C" fn(*mut Raw, *const Raw, *const Raw, Round) -> usize;

pub const CLASSES: &[Own] = &[
    Own { name: "NSDecimalNumber", parent: "NSNumber", keeps: None, does: does! {
        "initWithDecimal:" init; "initWithString:" init_text; "initWithString:locale:" init_text; "initWithMantissa:exponent:isNegative:" init_parts; "initWithDouble:" init_real; "initWithInteger:" init_whole;
        "initWithInt:" init_int; "initWithLongLong:" init_whole; "initWithUnsignedInteger:" init_unsigned; "initWithUnsignedLongLong:" init_unsigned; "decimalValue" value; "description" shown; "stringValue" shown;
        "descriptionWithLocale:" shown; "decimalNumberByAdding:" plus; "decimalNumberBySubtracting:" minus; "decimalNumberByMultiplyingBy:" times; "decimalNumberByDividingBy:" by; "decimalNumberByRaisingToPower:" raised;
        "decimalNumberByMultiplyingByPowerOf10:" shifted; "decimalNumberByAdding:withBehavior:" plus_so; "decimalNumberBySubtracting:withBehavior:" minus_so; "decimalNumberByMultiplyingBy:withBehavior:" times_so;
        "decimalNumberByDividingBy:withBehavior:" by_so; "decimalNumberByRaisingToPower:withBehavior:" raised_so; "decimalNumberByMultiplyingByPowerOf10:withBehavior:" shifted_so; "decimalNumberByRoundingAccordingToBehavior:" cut;
    }, class_does: does! {
        "decimalNumberWithDecimal:" new; "decimalNumberWithString:" new_text; "decimalNumberWithString:locale:" new_text; "decimalNumberWithMantissa:exponent:isNegative:" new_parts;
        "zero" zero; "one" one; "notANumber" none; "maximumDecimalNumber" biggest; "minimumDecimalNumber" smallest; "defaultBehavior" plain; "setDefaultBehavior:" set_plain;
    } },
    Own { name: "NSDecimalNumberHandler", parent: "NSObject", keeps: keeping::<Handler>(), does: does! {
        "initWithRoundingMode:scale:raiseOnExactness:raiseOnOverflow:raiseOnUnderflow:raiseOnDivideByZero:" init_handler; "roundingMode" round; "scale" places;
    }, class_does: does! {
        "defaultDecimalNumberHandler" plain;
        "decimalNumberHandlerWithRoundingMode:scale:raiseOnExactness:raiseOnOverflow:raiseOnUnderflow:raiseOnDivideByZero:" new_handler;
    } },
];
/// What any number answers.
pub const ADDED: &[(&str, &[objc::Does])] = &[("NSNumber", does! { "decimalValue" value; })];

pub fn make(value: Option<Decimal>) -> Id {
    let new = objc::create(class("NSDecimalNumber"), 0);
    number::set(new, Number::Decimal(value));
    objc::autorelease(new)
}
/// Of any number, or of nothing.
fn of(object: Id) -> Option<Decimal> {
    if object.is_null() {
        return Some(Decimal::default());
    }
    match number::number(object) {
        Number::Decimal(value) => value,
        Number::Real(value, _) => Decimal::of_real(value),
        Number::Truth(is) => Some(Decimal::whole(is.into())),
        Number::Whole(value, _) => Some(Decimal::whole(value.into())),
        Number::Unsigned(value) => Some(Decimal::whole(value.into())),
    }
}
fn with(object: Id, value: Option<Decimal>) -> Id {
    number::set(object, Number::Decimal(value));
    object
}
extern "C" fn init(object: Id, _: Sel, value: Raw) -> Id {
    with(object, value.read())
}
extern "C" fn new(_: Id, _: Sel, value: Raw) -> Id {
    make(value.read())
}
fn read(from: Id) -> Option<Decimal> {
    let all = text::shown(from);
    Decimal::read(all.trim_start(), ".").map(|(value, _)| value)
}
extern "C" fn init_text(object: Id, _: Sel, from: Id) -> Id {
    with(object, read(from))
}
extern "C" fn new_text(_: Id, _: Sel, from: Id) -> Id {
    make(read(from))
}
fn of_parts(digits: u64, power: i16, minus: bool) -> Option<Decimal> {
    Decimal { minus, digits: digits.into(), power: 0 }.shifted(power.into()).0
}
extern "C" fn init_parts(object: Id, _: Sel, digits: u64, power: i16, minus: bool) -> Id {
    with(object, of_parts(digits, power, minus))
}
extern "C" fn new_parts(_: Id, _: Sel, digits: u64, power: i16, minus: bool) -> Id {
    make(of_parts(digits, power, minus))
}
extern "C" fn init_real(object: Id, _: Sel, value: f64) -> Id {
    with(object, Decimal::of_real(value))
}
extern "C" fn init_whole(object: Id, _: Sel, value: i64) -> Id {
    with(object, Some(Decimal::whole(value.into())))
}
extern "C" fn init_int(object: Id, _: Sel, value: i32) -> Id {
    with(object, Some(Decimal::whole(value.into())))
}
extern "C" fn init_unsigned(object: Id, _: Sel, value: u64) -> Id {
    with(object, Some(Decimal::whole(value.into())))
}
extern "C" fn value(object: Id, _: Sel) -> Raw {
    Raw::of(of(object))
}
extern "C" fn shown(object: Id, _: Sel) -> Id {
    text::make(&written(of(object)))
}
pub fn written(value: Option<Decimal>) -> alloc::string::String {
    value.map_or("NaN".into(), |value| value.shown("."))
}
extern "C" fn zero(_: Id, _: Sel) -> Id {
    make(Some(Decimal::default()))
}
extern "C" fn one(_: Id, _: Sel) -> Id {
    make(Some(Decimal::whole(1)))
}
extern "C" fn none(_: Id, _: Sel) -> Id {
    make(None)
}
const BIGGEST: Decimal = Decimal { minus: false, digits: u128::MAX, power: 127 };
extern "C" fn biggest(_: Id, _: Sel) -> Id {
    make(Some(BIGGEST))
}
extern "C" fn smallest(_: Id, _: Sel) -> Id {
    make(Some(BIGGEST.negated()))
}

// What a sum does with what it can not keep.

/// The one that a program made the usual one, for good.
static PLAIN: AtomicPtr<u8> = AtomicPtr::new(null_mut());

extern "C" fn plain(_: Id, _: Sel) -> Id {
    let plain = PLAIN.load(Ordering::Acquire);
    if plain.is_null() { objc::autorelease(objc::new("NSDecimalNumberHandler")) } else { plain }
}
extern "C" fn set_plain(_: Id, _: Sel, new: Id) {
    PLAIN.store(objc::retain(new), Ordering::Release);
}
extern "C" fn init_handler(object: Id, _: Sel, round: Round, places: i16, exact: bool, big: bool, small: bool, zero: bool) -> Id {
    let kept = kept::<Handler>(object);
    kept.round.set(round);
    kept.places.set(places);
    kept.throws.set([exact, small, big, zero]);
    object
}
extern "C" fn new_handler(_: Id, name: Sel, round: Round, places: i16, exact: bool, big: bool, small: bool, zero: bool) -> Id {
    init_handler(objc::autorelease(objc::new("NSDecimalNumberHandler")), name, round, places, exact, big, small, zero)
}
extern "C" fn round(object: Id, _: Sel) -> Round {
    kept::<Handler>(object).round.get()
}
extern "C" fn places(object: Id, _: Sel) -> i16 {
    kept::<Handler>(object).places.get()
}
/// Does a sum as its handler says, which may be a program's own.
fn done(object: Id, name: Sel, other: Id, handler: Id, sum: impl FnOnce(Decimal, Decimal, Round) -> (Option<Decimal>, Said)) -> Id {
    let (Some(a), Some(b)) = (of(object), of(other)) else { return make(None) };
    let handler = if handler.is_null() { plain(handler, name) } else { handler };
    let (round, places) = (send!(handler, "roundingMode"; Round), send!(handler, "scale"; i16));
    let (value, said) = sum(a, b, round);
    let value = value.map(|value| if places == NO_PLACES { value } else { value.rounded(places.into(), round) });
    if said == Said::Fine {
        return make(value);
    }
    if !objc::is_kind(handler, class("NSDecimalNumberHandler")) {
        let new = send!(handler, "exceptionDuringOperation:error:leftOperand:rightOperand:", name, said as usize, object, other; Id);
        return if new.is_null() { make(value) } else { new };
    }
    if kept::<Handler>(handler).throws.get()[said as usize - 1] {
        let (name, reason) = match said {
            Said::NotExact => ("NSDecimalNumberExactnessException", "not exact"),
            Said::TooSmall => ("NSDecimalNumberUnderflowException", "underflow"),
            Said::TooBig => ("NSDecimalNumberOverflowException", "overflow"),
            _ => ("NSDecimalNumberDivideByZeroException", "divide by zero"),
        };
        raise(name, &format!("NSDecimalNumber {reason} exception"));
    }
    make(value)
}
macro_rules! sums {
    ($($plain:ident $so:ident: $sum:expr;)*) => {$(
        extern "C" fn $plain(object: Id, name: Sel, other: Id) -> Id {
            done(object, name, other, null_mut(), $sum)
        }
        extern "C" fn $so(object: Id, name: Sel, other: Id, handler: Id) -> Id {
            done(object, name, other, handler, $sum)
        }
    )*};
}
sums! {
    plus plus_so: |a, b, how| a.plus(b, how);
    minus minus_so: |a, b, how| a.plus(b.negated(), how);
    times times_so: |a, b, how| a.times(b, how);
    by by_so: |a, b, how| a.by(b, how);
}
extern "C" fn raised(object: Id, name: Sel, to: usize) -> Id {
    raised_so(object, name, to, null_mut())
}
extern "C" fn raised_so(object: Id, name: Sel, to: usize, handler: Id) -> Id {
    done(object, name, null_mut(), handler, |a, _, how| a.raised(to, how))
}
extern "C" fn shifted(object: Id, name: Sel, by: i16) -> Id {
    shifted_so(object, name, by, null_mut())
}
extern "C" fn shifted_so(object: Id, name: Sel, by: i16, handler: Id) -> Id {
    done(object, name, null_mut(), handler, |a, _, _| a.shifted(by.into()))
}
extern "C" fn cut(object: Id, name: Sel, handler: Id) -> Id {
    done(object, name, null_mut(), handler, |a, _, _| (Some(a), Said::Fine))
}

// The same for programs that have the numbers themselves.

fn put_sum(to: *mut Raw, (value, said): (Option<Decimal>, Said)) -> usize {
    put(to, Raw::of(value));
    said as usize
}
fn two(to: *mut Raw, a: *const Raw, b: *const Raw, sum: impl FnOnce(Decimal, Decimal) -> (Option<Decimal>, Said)) -> usize {
    match (get(a).read(), get(b).read()) {
        (Some(a), Some(b)) => put_sum(to, sum(a, b)),
        _ => put_sum(to, (None, Said::Fine)),
    }
}
extern "C" fn add(to: *mut Raw, a: *const Raw, b: *const Raw, how: Round) -> usize {
    two(to, a, b, |a, b| a.plus(b, how))
}
extern "C" fn subtract(to: *mut Raw, a: *const Raw, b: *const Raw, how: Round) -> usize {
    two(to, a, b, |a, b| a.plus(b.negated(), how))
}
extern "C" fn multiply(to: *mut Raw, a: *const Raw, b: *const Raw, how: Round) -> usize {
    two(to, a, b, |a, b| a.times(b, how))
}
extern "C" fn divide(to: *mut Raw, a: *const Raw, b: *const Raw, how: Round) -> usize {
    two(to, a, b, |a, b| a.by(b, how))
}
extern "C" fn power(to: *mut Raw, a: *const Raw, by: usize, how: Round) -> usize {
    two(to, a, a, |a, _| a.raised(by, how))
}
extern "C" fn shift(to: *mut Raw, a: *const Raw, by: i16, _: Round) -> usize {
    two(to, a, a, |a, _| a.shifted(by.into()))
}
extern "C" fn round_to(to: *mut Raw, a: *const Raw, places: isize, how: Round) {
    let places = if places == NO_PLACES as isize { i32::MAX } else { places.clamp(-1000, 1000) as i32 };
    put(to, Raw::of(get(a).read().map(|a| a.rounded(places, how))));
}
extern "C" fn compare(a: *const Raw, b: *const Raw) -> isize {
    match (get(a).read(), get(b).read()) {
        (Some(a), Some(b)) => a.cmp(b) as isize,
        (a, b) => a.is_some().cmp(&b.is_some()) as isize,
    }
}
extern "C" fn copy(to: *mut Raw, from: *const Raw) {
    put(to, get(from));
}
extern "C" fn compact(at: *mut Raw) {
    put(at, Raw::of(get(at).read()));
}
/// Ours are always as short as they can be, so two of the same power need nothing else.
extern "C" fn normalize(a: *mut Raw, b: *mut Raw, _: Round) -> usize {
    let (Some(mut one), Some(mut two)) = (get(a).read(), get(b).read()) else { return 0 };
    let mut said = Said::Fine;
    let (big, small) = if one.power > two.power { (&mut one, &mut two) } else { (&mut two, &mut one) };
    if big.digits == 0 {
        big.power = small.power;
    }
    while big.power > small.power && small.digits != 0 {
        if let Some(digits) = big.digits.checked_mul(10) {
            (big.digits, big.power) = (digits, big.power - 1);
        } else {
            said = Said::NotExact;
            (small.digits, small.power) = (small.digits / 10, small.power + 1);
        }
    }
    small.power = big.power;
    put(a, Raw::of(Some(one)));
    put(b, Raw::of(Some(two)));
    said as usize
}
extern "C" fn as_text(value: *const Raw, _: Id) -> Id {
    text::make(&written(get(value).read()))
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_NSDecimalAdd" => add as Two as *const (),
        "_NSDecimalSubtract" => subtract as Two as *const (),
        "_NSDecimalMultiply" => multiply as Two as *const (),
        "_NSDecimalDivide" => divide as Two as *const (),
        "_NSDecimalPower" => power as *const (),
        "_NSDecimalMultiplyByPowerOf10" => shift as *const (),
        "_NSDecimalRound" => round_to as *const (),
        "_NSDecimalCompare" => compare as *const (),
        "_NSDecimalCopy" => copy as *const (),
        "_NSDecimalCompact" => compact as *const (),
        "_NSDecimalNormalize" => normalize as *const (),
        "_NSDecimalString" => as_text as *const (),
        "_NSDecimalNumberExactnessException" | "_NSDecimalNumberUnderflowException" | "_NSDecimalNumberOverflowException" | "_NSDecimalNumberDivideByZeroException" => constant(&name[1..]),
        _ => return None,
    })
}
