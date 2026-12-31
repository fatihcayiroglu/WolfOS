//! Measures and what they are measured in, and paths through trees by numbers (ADR-0584).

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{Held, NOT_FOUND, alike, number, out_of_bounds, raise, text};
use crate::{
    lock::Shared,
    objc::{self, Id, Own, Sel, class, does, keeping, keeps, kept, send},
    raw::{get, put},
};

#[derive(Default)]
struct Path(RefCell<Vec<usize>>);
keeps!(Path);
/// How it is written, and what makes it the first of its kind.
#[derive(Default)]
struct Unit {
    sign: Held,
    by: Held,
}
keeps!(Unit);
/// So many times, and so much more.
struct Line(Cell<f64>, Cell<f64>);
impl Default for Line {
    fn default() -> Self {
        Self(Cell::new(1.), Cell::new(0.))
    }
}
keeps!(Line);
#[derive(Default)]
struct Measure {
    value: Cell<f64>,
    unit: Held,
}
keeps!(Measure);

/// The message, the sign, and how many of the first one it is, or that and how much more.
type Known = (&'static str, &'static str, f64, f64);
const LENGTHS: &[Known] = &[
    ("meters", "m", 1., 0.), ("kilometers", "km", 1e3, 0.), ("decimeters", "dm", 0.1, 0.), ("centimeters", "cm", 0.01, 0.), ("millimeters", "mm", 0.001, 0.), ("micrometers", "µm", 1e-6, 0.),
    ("nanometers", "nm", 1e-9, 0.), ("inches", "in", 0.0254, 0.), ("feet", "ft", 0.3048, 0.), ("yards", "yd", 0.9144, 0.), ("miles", "mi", 1609.344, 0.), ("nauticalMiles", "NM", 1852., 0.),
];
const MASSES: &[Known] = &[
    ("kilograms", "kg", 1., 0.), ("grams", "g", 1e-3, 0.), ("milligrams", "mg", 1e-6, 0.), ("micrograms", "µg", 1e-9, 0.), ("metricTons", "t", 1e3, 0.), ("ounces", "oz", 0.0283495, 0.),
    ("poundsMass", "lb", 0.453592, 0.), ("stones", "st", 0.157473, 0.), ("carats", "ct", 0.0002, 0.),
];
const TIMES: &[Known] = &[
    ("seconds", "s", 1., 0.), ("minutes", "min", 60., 0.), ("hours", "hr", 3600., 0.), ("milliseconds", "ms", 1e-3, 0.), ("microseconds", "µs", 1e-6, 0.), ("nanoseconds", "ns", 1e-9, 0.),
];
const HEATS: &[Known] = &[("kelvin", "K", 1., 0.), ("celsius", "°C", 1., 273.15), ("fahrenheit", "°F", 0.555_555_555_555_56, 255.372_222_222_22)];
const ANGLES: &[Known] = &[
    ("degrees", "°", 1., 0.), ("radians", "rad", 57.295_779_513_082_32, 0.), ("arcMinutes", "ʹ", 0.016_667, 0.), ("arcSeconds", "ʺ", 0.000_277_78, 0.), ("gradians", "grad", 0.9, 0.), ("revolutions", "rev", 360., 0.),
];
const SPEEDS: &[Known] = &[("metersPerSecond", "m/s", 1., 0.), ("kilometersPerHour", "km/h", 0.277_778, 0.), ("milesPerHour", "mph", 0.447_04, 0.), ("knots", "kn", 0.514_444, 0.)];
const AREAS: &[Known] = &[
    ("squareMeters", "m²", 1., 0.), ("squareKilometers", "km²", 1e6, 0.), ("squareCentimeters", "cm²", 1e-4, 0.), ("squareMillimeters", "mm²", 1e-6, 0.), ("squareInches", "in²", 0.000_645_16, 0.),
    ("squareFeet", "ft²", 0.092_903, 0.), ("squareMiles", "mi²", 2.59e6, 0.), ("acres", "ac", 4046.86, 0.), ("ares", "a", 100., 0.), ("hectares", "ha", 10000., 0.),
];
const ROOMS: &[Known] = &[
    ("liters", "L", 1., 0.), ("milliliters", "mL", 1e-3, 0.), ("cubicMeters", "m³", 1000., 0.), ("cubicCentimeters", "cm³", 1e-3, 0.), ("cubicInches", "in³", 0.016_387_1, 0.), ("cubicFeet", "ft³", 28.3168, 0.),
    ("gallons", "gal", 3.785_41, 0.), ("pints", "pt", 0.473_176, 0.), ("cups", "cup", 0.24, 0.), ("fluidOunces", "fl oz", 0.029_573_5, 0.),
];
const BYTES: &[Known] = &[
    ("bytes", "B", 8., 0.), ("bits", "bit", 1., 0.), ("kilobytes", "kB", 8e3, 0.), ("megabytes", "MB", 8e6, 0.), ("gigabytes", "GB", 8e9, 0.), ("terabytes", "TB", 8e12, 0.), ("kibibytes", "KiB", 8192., 0.),
    ("mebibytes", "MiB", 8_388_608., 0.), ("gibibytes", "GiB", 8_589_934_592., 0.), ("tebibytes", "TiB", 8_796_093_022_208., 0.),
];
const KINDS: [(&str, &[Known], &str); 9] = [
    ("NSUnitLength", LENGTHS, "meters"), ("NSUnitMass", MASSES, "kilograms"), ("NSUnitDuration", TIMES, "seconds"), ("NSUnitTemperature", HEATS, "kelvin"), ("NSUnitAngle", ANGLES, "degrees"),
    ("NSUnitSpeed", SPEEDS, "metersPerSecond"), ("NSUnitArea", AREAS, "squareMeters"), ("NSUnitVolume", ROOMS, "liters"), ("NSUnitInformationStorage", BYTES, "bits"),
];

pub const CLASSES: &[Own] = &[
    Own { name: "NSIndexPath", parent: "NSObject", keeps: keeping::<Path>(), does: does! {
        "initWithIndex:" path_init; "initWithIndexes:length:" path_init_all; "length" length; "indexAtPosition:" at; "getIndexes:" give; "getIndexes:range:" give_range; "indexPathByAddingIndex:" longer;
        "indexPathByRemovingLastIndex" shorter; "item" at_place::<1>; "row" at_place::<1>; "section" at_place::<0>; "compare:" path_compare; "isEqual:" path_equal; "hash" path_hash; "copyWithZone:" super::copy_is_itself;
        "description" path_shown;
    }, class_does: does! { "indexPathWithIndex:" path_new; "indexPathWithIndexes:length:" path_new_all; "indexPathForItem:inSection:" path_of_two; "indexPathForRow:inSection:" path_of_two; } },
    Own { name: "NSUnitConverter", parent: "NSObject", keeps: None, does: does! { "baseUnitValueFromValue:" same_value; "valueFromBaseUnitValue:" same_value; }, class_does: &[] },
    Own { name: "NSUnitConverterLinear", parent: "NSUnitConverter", keeps: keeping::<Line>(), does: does! {
        "initWithCoefficient:" line_init; "initWithCoefficient:constant:" line_init_two; "coefficient" times; "constant" more; "baseUnitValueFromValue:" to_first; "valueFromBaseUnitValue:" from_first; "isEqual:" line_equal;
        "hash" line_hash;
    }, class_does: &[] },
    Own { name: "NSUnit", parent: "NSObject", keeps: keeping::<Unit>(), does: does! {
        "initWithSymbol:" unit_init; "symbol" sign; "isEqual:" unit_equal; "hash" unit_hash; "description" sign; "copyWithZone:" super::copy_is_itself;
    }, class_does: &[] },
    Own { name: "NSDimension", parent: "NSUnit", keeps: None, does: does! { "initWithSymbol:converter:" unit_init_by; "converter" by; }, class_does: does! { "baseUnit" first; } },
    Own { name: "NSUnitLength", parent: "NSDimension", keeps: None, does: &[], class_does: does! {
        "meters" known; "kilometers" known; "decimeters" known; "centimeters" known; "millimeters" known; "micrometers" known; "nanometers" known; "inches" known; "feet" known; "yards" known; "miles" known; "nauticalMiles" known;
    } },
    Own { name: "NSUnitMass", parent: "NSDimension", keeps: None, does: &[], class_does: does! {
        "kilograms" known; "grams" known; "milligrams" known; "micrograms" known; "metricTons" known; "ounces" known; "poundsMass" known; "stones" known; "carats" known;
    } },
    Own { name: "NSUnitDuration", parent: "NSDimension", keeps: None, does: &[], class_does: does! { "seconds" known; "minutes" known; "hours" known; "milliseconds" known; "microseconds" known; "nanoseconds" known; } },
    Own { name: "NSUnitTemperature", parent: "NSDimension", keeps: None, does: &[], class_does: does! { "kelvin" known; "celsius" known; "fahrenheit" known; } },
    Own { name: "NSUnitAngle", parent: "NSDimension", keeps: None, does: &[], class_does: does! { "degrees" known; "radians" known; "arcMinutes" known; "arcSeconds" known; "gradians" known; "revolutions" known; } },
    Own { name: "NSUnitSpeed", parent: "NSDimension", keeps: None, does: &[], class_does: does! { "metersPerSecond" known; "kilometersPerHour" known; "milesPerHour" known; "knots" known; } },
    Own { name: "NSUnitArea", parent: "NSDimension", keeps: None, does: &[], class_does: does! {
        "squareMeters" known; "squareKilometers" known; "squareCentimeters" known; "squareMillimeters" known; "squareInches" known; "squareFeet" known; "squareMiles" known; "acres" known; "ares" known; "hectares" known;
    } },
    Own { name: "NSUnitVolume", parent: "NSDimension", keeps: None, does: &[], class_does: does! {
        "liters" known; "milliliters" known; "cubicMeters" known; "cubicCentimeters" known; "cubicInches" known; "cubicFeet" known; "gallons" known; "pints" known; "cups" known; "fluidOunces" known;
    } },
    Own { name: "NSUnitInformationStorage", parent: "NSDimension", keeps: None, does: &[], class_does: does! {
        "bytes" known; "bits" known; "kilobytes" known; "megabytes" known; "gigabytes" known; "terabytes" known; "kibibytes" known; "mebibytes" known; "gibibytes" known; "tebibytes" known;
    } },
    Own { name: "NSMeasurement", parent: "NSObject", keeps: keeping::<Measure>(), does: does! {
        "initWithDoubleValue:unit:" measure_init; "doubleValue" amount; "unit" measured_in; "canBeConvertedToUnit:" can_be; "measurementByConvertingToUnit:" turned; "measurementByAddingMeasurement:" plus;
        "measurementBySubtractingMeasurement:" minus; "isEqual:" measure_equal; "hash" measure_hash; "copyWithZone:" super::copy_is_itself; "description" measure_shown;
    }, class_does: &[] },
];

// Paths.

fn steps(object: Id) -> Vec<usize> {
    if object.is_null() { Vec::new() } else { kept::<Path>(object).0.borrow().clone() }
}
fn path_with(object: Id, steps: Vec<usize>) -> Id {
    *kept::<Path>(object).0.borrow_mut() = steps;
    object
}
fn path(steps: Vec<usize>) -> Id {
    objc::autorelease(path_with(objc::new("NSIndexPath"), steps))
}
fn numbers(at: *const usize, count: usize) -> Vec<usize> {
    (0..count).map(|n| get(at.wrapping_add(n))).collect()
}
extern "C" fn path_init(object: Id, _: Sel, step: usize) -> Id {
    path_with(object, [step].to_vec())
}
extern "C" fn path_init_all(object: Id, _: Sel, at: *const usize, count: usize) -> Id {
    path_with(object, numbers(at, count))
}
extern "C" fn path_new(_: Id, _: Sel, step: usize) -> Id {
    path([step].to_vec())
}
extern "C" fn path_new_all(_: Id, _: Sel, at: *const usize, count: usize) -> Id {
    path(numbers(at, count))
}
extern "C" fn path_of_two(_: Id, _: Sel, item: usize, section: usize) -> Id {
    path([section, item].to_vec())
}
extern "C" fn length(object: Id, _: Sel) -> usize {
    kept::<Path>(object).0.borrow().len()
}
extern "C" fn at(object: Id, _: Sel, place: usize) -> usize {
    kept::<Path>(object).0.borrow().get(place).copied().unwrap_or(NOT_FOUND)
}
extern "C" fn at_place<const N: usize>(object: Id, _: Sel) -> usize {
    kept::<Path>(object).0.borrow().get(N).copied().unwrap_or(NOT_FOUND)
}
extern "C" fn give(object: Id, _: Sel, to: *mut usize) {
    for (n, step) in steps(object).into_iter().enumerate() {
        put(to.wrapping_add(n), step);
    }
}
extern "C" fn give_range(object: Id, name: Sel, to: *mut usize, range: super::Range) {
    let all = steps(object);
    let Some(part) = all.get(range.all()) else { out_of_bounds(object, name, range.end(), all.len()) };
    for (n, &step) in part.iter().enumerate() {
        put(to.wrapping_add(n), step);
    }
}
extern "C" fn longer(object: Id, _: Sel, step: usize) -> Id {
    let mut all = steps(object);
    all.push(step);
    path(all)
}
extern "C" fn shorter(object: Id, _: Sel) -> Id {
    let mut all = steps(object);
    all.pop();
    path(all)
}
extern "C" fn path_compare(object: Id, _: Sel, other: Id) -> isize {
    steps(object).cmp(&steps(other)) as isize
}
extern "C" fn path_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSIndexPath")) && steps(object) == steps(other)
}
extern "C" fn path_hash(object: Id, _: Sel) -> usize {
    steps(object).into_iter().fold(0, |all, step| all.wrapping_mul(255).wrapping_add(step))
}
extern "C" fn path_shown(object: Id, _: Sel) -> Id {
    let steps: Vec<String> = steps(object).into_iter().map(|step| format!("{step}")).collect();
    text::make(&format!("{{length = {}, path = {}}}", steps.len(), steps.join(" - ")))
}

// Units.

extern "C" fn same_value(_: Id, _: Sel, value: f64) -> f64 {
    value
}
extern "C" fn line_init(object: Id, name: Sel, times: f64) -> Id {
    line_init_two(object, name, times, 0.)
}
extern "C" fn line_init_two(object: Id, _: Sel, times: f64, more: f64) -> Id {
    kept::<Line>(object).0.set(times);
    kept::<Line>(object).1.set(more);
    object
}
extern "C" fn times(object: Id, _: Sel) -> f64 {
    kept::<Line>(object).0.get()
}
extern "C" fn more(object: Id, _: Sel) -> f64 {
    kept::<Line>(object).1.get()
}
extern "C" fn to_first(object: Id, name: Sel, value: f64) -> f64 {
    value * times(object, name) + more(object, name)
}
extern "C" fn from_first(object: Id, name: Sel, value: f64) -> f64 {
    (value - more(object, name)) / times(object, name)
}
extern "C" fn line_equal(object: Id, name: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSUnitConverterLinear")) && times(object, name) == times(other, name) && more(object, name) == more(other, name)
}
extern "C" fn line_hash(object: Id, name: Sel) -> usize {
    times(object, name).to_bits() as usize >> 3
}
extern "C" fn unit_init(object: Id, _: Sel, sign: Id) -> Id {
    kept::<Unit>(object).sign.set_copy(sign);
    object
}
extern "C" fn unit_init_by(object: Id, _: Sel, sign: Id, by: Id) -> Id {
    kept::<Unit>(object).sign.set_copy(sign);
    kept::<Unit>(object).by.set(by);
    object
}
extern "C" fn sign(object: Id, _: Sel) -> Id {
    kept::<Unit>(object).sign.get()
}
extern "C" fn by(object: Id, _: Sel) -> Id {
    kept::<Unit>(object).by.get()
}
extern "C" fn unit_equal(object: Id, name: Sel, other: Id) -> bool {
    object == other
        || !other.is_null() && objc::class_of(object) == objc::class_of(other) && alike(sign(object, name), sign(other, name)) && alike(by(object, name), by(other, name))
}
extern "C" fn unit_hash(object: Id, name: Sel) -> usize {
    let sign = sign(object, name);
    if sign.is_null() { 0 } else { send!(sign, "hash"; usize) }
}
/// Each is made once, when it is first asked for.
static KNOWN: Shared<BTreeMap<(usize, usize), usize>> = Shared::new(BTreeMap::new());
fn unit_of(class: Id, (_, all, _): &(&str, &[Known], &str), which: &str) -> Id {
    let Some(n) = all.iter().position(|one| one.0 == which) else { return null_mut() };
    if let Some(&unit) = KNOWN.take().get(&(all.as_ptr() as usize, n)) {
        return unit as Id;
    }
    let (_, sign, times, more) = all[n];
    let name = core::ptr::null();
    let line = objc::autorelease(line_init_two(objc::new("NSUnitConverterLinear"), name, times, more));
    let new = unit_init_by(send!(send!(class, "alloc"), "init"), name, text::make(sign), line);
    *KNOWN.take().entry((all.as_ptr() as usize, n)).or_insert(new as usize) as Id
}
extern "C" fn known(class: Id, name: Sel) -> Id {
    let kind = KINDS.iter().find(|kind| objc::is_below(class.cast(), objc::class(kind.0)));
    kind.map_or(null_mut(), |kind| unit_of(class, kind, &objc::shown(name)))
}
extern "C" fn first(class: Id, _: Sel) -> Id {
    match KINDS.iter().find(|kind| objc::is_below(class.cast(), objc::class(kind.0))) {
        Some(kind) => unit_of(class, kind, kind.2),
        None => raise("NSInvalidArgumentException", "*** You must override baseUnit in your class to define its base unit."),
    }
}

// Measures.

fn measure(value: f64, unit: Id) -> Id {
    objc::autorelease(measure_init(objc::new("NSMeasurement"), core::ptr::null(), value, unit))
}
extern "C" fn measure_init(object: Id, _: Sel, value: f64, unit: Id) -> Id {
    kept::<Measure>(object).value.set(value);
    kept::<Measure>(object).unit.set(unit);
    object
}
extern "C" fn amount(object: Id, _: Sel) -> f64 {
    kept::<Measure>(object).value.get()
}
extern "C" fn measured_in(object: Id, _: Sel) -> Id {
    kept::<Measure>(object).unit.get()
}
/// The kind of measure a unit is of: its class right below `NSDimension`.
fn kind(unit: Id) -> Id {
    if unit.is_null() || !objc::is_kind(unit, class("NSDimension")) { null_mut() } else { send!(objc::class_of(unit).cast(), "baseUnit") }
}
extern "C" fn can_be(object: Id, name: Sel, unit: Id) -> bool {
    let own = measured_in(object, name);
    alike(own, unit) || !kind(own).is_null() && alike(kind(own), kind(unit))
}
fn value_in(object: Id, unit: Id) -> f64 {
    let own = kept::<Measure>(object).unit.get();
    let value = kept::<Measure>(object).value.get();
    if alike(own, unit) {
        return value;
    }
    if !can_be(object, core::ptr::null(), unit) {
        raise("NSInvalidArgumentException", "Cannot convert measurements of differing unit types!");
    }
    let first = send!(send!(own, "converter"), "baseUnitValueFromValue:", value; f64);
    send!(send!(unit, "converter"), "valueFromBaseUnitValue:", first; f64)
}
extern "C" fn turned(object: Id, _: Sel, unit: Id) -> Id {
    measure(value_in(object, unit), unit)
}
fn sum(object: Id, other: Id, sign: f64) -> Id {
    let name = core::ptr::null();
    let own = measured_in(object, name);
    // Two of different units are added in the first of their kind.
    let unit = if alike(own, measured_in(other, name)) || kind(own).is_null() { own } else { kind(own) };
    measure(value_in(object, unit) + sign * value_in(other, unit), unit)
}
extern "C" fn plus(object: Id, _: Sel, other: Id) -> Id {
    sum(object, other, 1.)
}
extern "C" fn minus(object: Id, _: Sel, other: Id) -> Id {
    sum(object, other, -1.)
}
extern "C" fn measure_equal(object: Id, name: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSMeasurement")) && can_be(object, name, measured_in(other, name)) && value_in(object, measured_in(other, name)) == amount(other, name)
}
extern "C" fn measure_hash(object: Id, name: Sel) -> usize {
    let unit = measured_in(object, name);
    let first = kind(unit);
    (if first.is_null() { amount(object, name) } else { value_in(object, first) }).to_bits() as usize >> 3
}
extern "C" fn measure_shown(object: Id, name: Sel) -> Id {
    text::make(&format!("{} {}", number::written(amount(object, name)), text::shown(sign(measured_in(object, name), name))))
}
