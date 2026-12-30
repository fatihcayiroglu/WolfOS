//! Numbers, `Math`, dates, `JSON`, and the functions that are of no object.
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::heap::*;
use crate::names;
use crate::own::at;
use crate::run::{Engine, Got};
use crate::text::{self, Text};
use crate::values::whole;

const DAY: f64 = 86_400_000.0;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

macro_rules! math {
    ($($name:literal $function:expr),* $(,)?) => {
        &[$(($name, 1, |engine, _, given| {
            let value = engine.number(at(given, 0))?;
            let function: fn(f64) -> f64 = $function;
            Ok(Value::Number(function(value)))
        })),*]
    };
}

impl Engine {
    pub(crate) fn numbers(&mut self) {
        let parents = self.parents;
        let class = self.class("Number", 1, |engine, _, given| {
            let target = core::mem::take(&mut engine.target);
            let value = Value::Number(if given.is_empty() { 0.0 } else { engine.number(&given[0])? });
            if let Value::Undefined = target {
                return Ok(value);
            }
            let parent = engine.parent_for(&target, engine.parents.number)?;
            Ok(engine.with(parent, Kind::Boxed(value)))
        }, parents.number, &[
            ("isInteger", 1, |_, _, given| Ok(Value::Bool(matches!(at(given, 0), Value::Number(value) if is_whole(*value))))),
            ("isSafeInteger", 1, |_, _, given| Ok(Value::Bool(matches!(at(given, 0), Value::Number(value) if is_whole(*value) && value.abs() <= 9_007_199_254_740_991.0)))),
            ("isFinite", 1, |_, _, given| Ok(Value::Bool(matches!(at(given, 0), Value::Number(value) if value.is_finite())))),
            ("isNaN", 1, |_, _, given| Ok(Value::Bool(matches!(at(given, 0), Value::Number(value) if value.is_nan())))),
            ("parseInt", 2, parse_int), ("parseFloat", 1, parse_float),
        ]);
        for (name, value) in [
            ("MAX_SAFE_INTEGER", 9_007_199_254_740_991.0), ("MIN_SAFE_INTEGER", -9_007_199_254_740_991.0), ("MAX_VALUE", f64::MAX), ("MIN_VALUE", 5e-324), ("EPSILON", f64::EPSILON),
            ("POSITIVE_INFINITY", f64::INFINITY), ("NEGATIVE_INFINITY", f64::NEG_INFINITY), ("NaN", f64::NAN),
        ] {
            let name = self.names.of(name);
            self.define(class, name, Value::Number(value), 0);
        }
        self.give(parents.number, &[
            ("toString", 1, |engine, this, given| {
                let value = own_number(engine, this)?;
                let base = if let Value::Undefined = at(given, 0) { 10.0 } else { engine.integer(at(given, 0))? };
                if !(2.0..=36.0).contains(&base) {
                    return engine.fail("RangeError", "a base is from 2 to 36");
                }
                Ok(if base == 10.0 { text::written(value) } else { text::based(value, base as u32) }.into())
            }),
            ("valueOf", 0, |engine, this, _| own_number(engine, this).map(Value::Number)),
            ("toFixed", 1, |engine, this, given| {
                let (value, places) = (own_number(engine, this)?, places(engine, given, 0.0)?);
                Ok(text::fixed(value, places).into())
            }),
            ("toPrecision", 1, |engine, this, given| {
                let value = own_number(engine, this)?;
                if let Value::Undefined = at(given, 0) {
                    return Ok(text::written(value).into());
                }
                let count = places(engine, given, 1.0)?;
                Ok(text::precise(value, count).into())
            }),
            ("toExponential", 1, |engine, this, given| {
                let value = own_number(engine, this)?;
                let places = if let Value::Undefined = at(given, 0) { None } else { Some(places(engine, given, 0.0)?) };
                Ok(text::exponential(value, places).into())
            }),
            ("toLocaleString", 0, |engine, this, given| {
                let value = own_number(engine, this)?;
                let turkish = crate::texts::is_turkish(engine, at(given, 0))?;
                let mut count = |name: &str, or: f64| -> Got<f64> {
                    let name = engine.names.of(name);
                    let Value::Object(_) = at(given, 1) else { return Ok(or) };
                    match engine.get(at(given, 1), name)? {
                        Value::Undefined => Ok(or),
                        value => Ok(engine.integer(&value)?.clamp(0.0, 20.0)),
                    }
                };
                let least = count("minimumFractionDigits", 0.0)?;
                let most = count("maximumFractionDigits", least.max(3.0))?.max(least);
                Ok(grouped(value, least as usize, most as usize, turkish).into())
            }),
        ]);
        self.class("Boolean", 1, |engine, _, given| {
            let target = core::mem::take(&mut engine.target);
            let value = Value::Bool(engine.truth(at(given, 0)));
            if let Value::Undefined = target {
                return Ok(value);
            }
            Ok(engine.with(engine.parents.bool, Kind::Boxed(value)))
        }, parents.bool, &[]);
        self.give(parents.bool, &[
            ("toString", 0, |engine, this, _| own_bool(engine, this).map(|is| if is { "true" } else { "false" }.into())), ("valueOf", 0, |engine, this, _| own_bool(engine, this).map(Value::Bool)),
        ]);

        let math = self.object();
        self.known("Math", Value::Object(math));
        self.tag(math, "Math");
        self.give(math, math!(
            "abs" f64::abs, "floor" libm::floor, "ceil" libm::ceil, "trunc" libm::trunc, "sqrt" libm::sqrt, "cbrt" libm::cbrt, "sin" libm::sin, "cos" libm::cos, "tan" libm::tan, "asin" libm::asin,
            "acos" libm::acos, "atan" libm::atan, "sinh" libm::sinh, "cosh" libm::cosh, "tanh" libm::tanh, "asinh" libm::asinh, "acosh" libm::acosh, "atanh" libm::atanh, "exp" libm::exp,
            "expm1" libm::expm1, "log" libm::log, "log2" libm::log2, "log10" libm::log10, "log1p" libm::log1p, "fround" |value| f64::from(value as f32),
            "round" |value| if value.abs() < 4.5e15 { libm::copysign(libm::floor(value + 0.5), value) } else { value },
            "sign" |value| if value == 0.0 || value.is_nan() { value } else { value.signum() }, "clz32" |value| f64::from((whole(value) as u32).leading_zeros()),
        ));
        self.give(math, &[
            ("max", 2, |engine, _, given| most(engine, given, true)), ("min", 2, |engine, _, given| most(engine, given, false)),
            ("pow", 2, |engine, _, given| engine.two(crate::code::Two::Pow, at(given, 0).clone(), at(given, 1).clone())),
            ("atan2", 2, |engine, _, given| Ok(Value::Number(libm::atan2(engine.number(at(given, 0))?, engine.number(at(given, 1))?)))),
            ("hypot", 2, |engine, _, given| {
                let mut all = 0.0;
                for value in given {
                    all = libm::hypot(all, engine.number(value)?);
                }
                Ok(Value::Number(all))
            }),
            ("imul", 2, |engine, _, given| Ok(Value::Number(whole(engine.number(at(given, 0))?).wrapping_mul(whole(engine.number(at(given, 1))?)).into()))),
            ("random", 0, |engine, _, _| {
                // Good for games; the page's `crypto` asks the system.
                engine.seed ^= engine.seed << 13;
                engine.seed ^= engine.seed >> 7;
                engine.seed ^= engine.seed << 17;
                Ok(Value::Number((engine.seed >> 11) as f64 / (1u64 << 53) as f64))
            }),
        ]);
        use core::f64::consts as c;
        for (name, value) in [("PI", c::PI), ("E", c::E), ("LN2", c::LN_2), ("LN10", c::LN_10), ("LOG2E", c::LOG2_E), ("LOG10E", c::LOG10_E), ("SQRT2", c::SQRT_2), ("SQRT1_2", c::FRAC_1_SQRT_2)] {
            let name = self.names.of(name);
            self.define(math, name, Value::Number(value), 0);
        }

        self.give(self.global, &[
            ("parseInt", 2, parse_int), ("parseFloat", 1, parse_float), ("isNaN", 1, |engine, _, given| Ok(Value::Bool(engine.number(at(given, 0))?.is_nan()))),
            ("isFinite", 1, |engine, _, given| Ok(Value::Bool(engine.number(at(given, 0))?.is_finite()))),
            ("encodeURIComponent", 1, |engine, _, given| encoded(engine, given, "-_.!~*'()")), ("encodeURI", 1, |engine, _, given| encoded(engine, given, "-_.!~*'();/?:@&=+$,#")),
            ("decodeURIComponent", 1, |engine, _, given| decoded(engine, given, "")), ("decodeURI", 1, |engine, _, given| decoded(engine, given, ";/?:@&=+$,#")),
        ]);

        let json = self.object();
        self.known("JSON", Value::Object(json));
        self.tag(json, "JSON");
        self.give(json, &[
            ("parse", 2, |engine, _, given| {
                let text = engine.text(at(given, 0))?.string();
                engine.spend(text.len() / 8)?;
                let mut reader = Reader { text: &text, at: 0 };
                let value = reader.value(engine, 0)?;
                reader.blank();
                if reader.at < text.len() {
                    return reader.wrong(engine);
                }
                if engine.is_function(at(given, 1)) {
                    let holder = engine.object();
                    engine.define(holder, names::EMPTY, value, ALL);
                    return revived(engine, holder, names::EMPTY, at(given, 1), 0);
                }
                Ok(value)
            }),
            ("stringify", 3, |engine, _, given| {
                let step = match at(given, 2) {
                    Value::Number(count) => " ".repeat(count.clamp(0.0, 10.0) as usize),
                    Value::Text(text) => text.string().chars().take(10).collect(),
                    _ => String::new(),
                };
                let only = if engine.is_list(at(given, 1)) {
                    let mut only = Vec::new();
                    for name in engine.items(at(given, 1))? {
                        only.push(engine.key(&name)?);
                    }
                    Some(only)
                } else {
                    None
                };
                let mut writer = Writer { all: String::new(), step, by: at(given, 1).clone(), only, above: Vec::new() };
                let holder = engine.object();
                engine.define(holder, names::EMPTY, at(given, 0).clone(), ALL);
                Ok(if writer.value(engine, holder, names::EMPTY)? { writer.all.into() } else { Value::Undefined })
            }),
        ]);
        self.dates();
    }

    /// Milliseconds since 1970, as the page's host says.
    pub fn now(&mut self) -> f64 {
        match self.host.as_mut().map(|host| host.ask("now", &[])) {
            Some(Ok(crate::run::Data::Number(now))) => now,
            _ => 0.0,
        }
    }

    fn dates(&mut self) {
        self.class("Date", 7, |engine, _, given| {
            let target = core::mem::take(&mut engine.target);
            let now = engine.now();
            if let Value::Undefined = target {
                return Ok(date_text(now, engine.ahead, true, true).into());
            }
            let time = match given {
                [] => now,
                [one] => {
                    let one = if let Value::Object(object) = one && let Kind::Date(time) = engine.heap.object(*object).kind { Value::Number(time) } else { engine.simple(one, "default")? };
                    if let Value::Text(text) = &one { read_date(&text.string(), engine.ahead) } else { engine.number(&one)? }
                }
                _ => made_date(engine, given)? - f64::from(engine.ahead) * 60_000.0,
            };
            let parent = engine.parent_for(&target, engine.parents.date)?;
            Ok(engine.with(parent, Kind::Date(clipped(time))))
        }, self.parents.date, &[
            ("now", 0, |engine, _, _| Ok(Value::Number(engine.now()))), ("UTC", 7, |engine, _, given| made_date(engine, given).map(|time| Value::Number(clipped(time)))),
            ("parse", 1, |engine, _, given| {
                let text = engine.text(at(given, 0))?.string();
                Ok(Value::Number(read_date(&text, engine.ahead)))
            }),
        ]);
        macro_rules! parts {
            ($($name:literal $utc:literal $set:literal $set_utc:literal $at:literal),* $(,)?) => {
                &[$(
                    (concat!("get", $name), 0, |engine, this, _| date_part(engine, this, $at, true)), ($utc, 0, |engine, this, _| date_part(engine, this, $at, false)),
                    ($set, 1, |engine, this, given| set_date(engine, this, given, $at, true)), ($set_utc, 1, |engine, this, given| set_date(engine, this, given, $at, false)),
                )*]
            };
        }
        self.give(self.parents.date, parts!(
            "FullYear" "getUTCFullYear" "setFullYear" "setUTCFullYear" 0, "Month" "getUTCMonth" "setMonth" "setUTCMonth" 1, "Date" "getUTCDate" "setDate" "setUTCDate" 2, "Hours" "getUTCHours" "setHours" "setUTCHours" 3,
            "Minutes" "getUTCMinutes" "setMinutes" "setUTCMinutes" 4, "Seconds" "getUTCSeconds" "setSeconds" "setUTCSeconds" 5, "Milliseconds" "getUTCMilliseconds" "setMilliseconds" "setUTCMilliseconds" 6,
        ));
        self.give(self.parents.date, &[
            ("getDay", 0, |engine, this, _| date_part(engine, this, 7, true)), ("getUTCDay", 0, |engine, this, _| date_part(engine, this, 7, false)),
            ("getTime", 0, |engine, this, _| time_of(engine, this).map(Value::Number)), ("valueOf", 0, |engine, this, _| time_of(engine, this).map(Value::Number)),
            ("getTimezoneOffset", 0, |engine, _, _| Ok(Value::Number(f64::from(-engine.ahead)))),
            ("setTime", 1, |engine, this, given| {
                time_of(engine, this)?;
                let time = engine.number(at(given, 0))?;
                hold_time(engine, this, time)
            }),
            ("toISOString", 0, |engine, this, _| {
                let time = time_of(engine, this)?;
                if time.is_nan() { engine.fail("RangeError", "no such date") } else { Ok(iso(time).into()) }
            }),
            ("toJSON", 1, |engine, this, _| time_of(engine, this).map(|time| if time.is_nan() { Value::Null } else { iso(time).into() })),
            ("toString", 0, |engine, this, _| time_of(engine, this).map(|time| date_text(time, engine.ahead, true, true).into())),
            ("toDateString", 0, |engine, this, _| time_of(engine, this).map(|time| date_text(time, engine.ahead, true, false).into())),
            ("toTimeString", 0, |engine, this, _| time_of(engine, this).map(|time| date_text(time, engine.ahead, false, true).into())),
            ("toUTCString", 0, |engine, this, _| time_of(engine, this).map(|time| {
                let [year, month, day, hour, minute, second, _, week] = split(time);
                if time.is_nan() { "Invalid Date".into() } else { format!("{}, {day:02} {} {year:04} {hour:02}:{minute:02}:{second:02} GMT", DAYS[week as usize], MONTHS[month as usize]).into() }
            })),
            ("toLocaleString", 0, |engine, this, given| local_date(engine, this, given, true, true)), ("toLocaleDateString", 0, |engine, this, given| local_date(engine, this, given, true, false)),
            ("toLocaleTimeString", 0, |engine, this, given| local_date(engine, this, given, false, true)),
        ]);
    }
}

fn is_whole(value: f64) -> bool {
    value.is_finite() && libm::trunc(value) == value
}

fn own_number(engine: &mut Engine, this: &Value) -> Got<f64> {
    match this {
        Value::Number(value) => return Ok(*value),
        Value::Object(object) => if let Kind::Boxed(Value::Number(value)) = engine.heap.object(*object).kind {
            return Ok(value);
        },
        _ => {}
    }
    engine.wrong("this is no number")
}

fn own_bool(engine: &mut Engine, this: &Value) -> Got<bool> {
    match this {
        Value::Bool(value) => return Ok(*value),
        Value::Object(object) => if let Kind::Boxed(Value::Bool(value)) = engine.heap.object(*object).kind {
            return Ok(value);
        },
        _ => {}
    }
    engine.wrong("this is neither true nor false")
}

fn places(engine: &mut Engine, given: &[Value], least: f64) -> Got<usize> {
    let count = engine.integer(at(given, 0))?;
    if (least..=100.0).contains(&count) { Ok(count as usize) } else { engine.fail("RangeError", "from 0 to 100 digits") }
}

fn most(engine: &mut Engine, given: &[Value], more: bool) -> Got<Value> {
    let mut all = if more { f64::NEG_INFINITY } else { f64::INFINITY };
    let mut none = false;
    for value in given {
        let value = engine.number(value)?;
        none |= value.is_nan();
        if (value > all) == more && value != all || (value == 0.0 && all == 0.0 && value.is_sign_negative() != more) {
            all = value;
        }
    }
    Ok(Value::Number(if none { f64::NAN } else { all }))
}

/// `1,234.5`, or `1.234,5` in Turkish.
fn grouped(value: f64, least: usize, most: usize, turkish: bool) -> String {
    if !value.is_finite() {
        return if value.is_nan() { "NaN".into() } else if value < 0.0 { "-∞".into() } else { "∞".into() };
    }
    let written = text::fixed(value.abs(), most);
    let (front, back) = written.split_once('.').unwrap_or((&written, ""));
    let mut back = String::from(back);
    while back.len() > least && back.ends_with('0') {
        back.pop();
    }
    let (thousands, point) = if turkish { ('.', ',') } else { (',', '.') };
    let mut all = String::new();
    if value < 0.0 && written.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
        all.push('-');
    }
    for (at, digit) in front.char_indices() {
        if at > 0 && (front.len() - at) % 3 == 0 {
            all.push(thousands);
        }
        all.push(digit);
    }
    if !back.is_empty() {
        all.push(point);
        all += &back;
    }
    all
}

fn parse_int(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    let (text, base) = (engine.text(at(given, 0))?.string(), whole(engine.number(at(given, 1))?));
    let text = text.trim_start_matches(text::is_blank);
    let (minus, text) = (text.starts_with('-'), text.strip_prefix(['-', '+']).unwrap_or(text));
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).filter(|_| base == 0 || base == 16);
    let (text, base) = if let Some(hex) = hex { (hex, 16) } else { (text, if base == 0 { 10 } else { base }) };
    let value = if (2..=36).contains(&base) { text::digits(text, base as u32) } else { None };
    Ok(Value::Number(value.map_or(f64::NAN, |(value, _)| if minus { -value } else { value })))
}

fn parse_float(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    let text = engine.text(at(given, 0))?.string();
    let text = text.trim_start_matches(text::is_blank);
    let (minus, text) = (text.starts_with('-'), text.strip_prefix(['-', '+']).unwrap_or(text));
    let value = if text.starts_with("Infinity") { f64::INFINITY } else { text::decimal(text).map_or(f64::NAN, |(value, _)| value) };
    Ok(Value::Number(if minus { -value } else { value }))
}

fn encoded(engine: &mut Engine, given: &[Value], keeps: &str) -> Got<Value> {
    let text = engine.text(at(given, 0))?;
    let mut all = String::new();
    for c in char::decode_utf16(text.units().iter().copied()) {
        let Ok(c) = c else { return engine.fail("URIError", "half a letter") };
        if c.is_ascii_alphanumeric() || keeps.contains(c) {
            all.push(c);
        } else {
            c.encode_utf8(&mut [0; 4]).bytes().for_each(|b| all += &format!("%{b:02X}"));
        }
    }
    Ok(all.into())
}

fn decoded(engine: &mut Engine, given: &[Value], keeps: &str) -> Got<Value> {
    let text = engine.text(at(given, 0))?.string();
    let (bytes, mut all, mut at) = (text.as_bytes(), Vec::new(), 0);
    while at < bytes.len() {
        if bytes[at] != b'%' {
            all.push(bytes[at]);
            at += 1;
            continue;
        }
        let Some(byte) = text.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok()) else { return engine.fail("URIError", "a wrong %") };
        if byte.is_ascii() && keeps.contains(char::from(byte)) { all.extend_from_slice(&bytes[at..at + 3]) } else { all.push(byte) }
        at += 3;
    }
    match String::from_utf8(all) {
        Ok(text) => Ok(text.into()),
        Err(_) => engine.fail("URIError", "this is no UTF-8"),
    }
}

// JSON.

const DEEPEST: u32 = 200;

struct Reader<'t> {
    text: &'t str,
    at: usize,
}

impl Reader<'_> {
    fn wrong<T>(&self, engine: &mut Engine) -> Got<T> {
        match self.text.get(self.at..).and_then(|rest| rest.chars().next()) {
            Some(c) => engine.fail("SyntaxError", format!("JSON: unexpected {c} at {}", self.at)),
            None => engine.fail("SyntaxError", "JSON: it ends too early"),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn blank(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        let is = self.peek() == Some(byte);
        self.at += usize::from(is);
        is
    }

    fn string(&mut self, engine: &mut Engine) -> Got<Text> {
        if !self.eat(b'"') {
            return self.wrong(engine);
        }
        let from = self.at;
        let end = self.text.as_bytes()[from..].iter().position(|b| matches!(b, b'"' | b'\\' | 0..32)).map_or(self.text.len(), |at| from + at);
        self.at = end;
        if self.eat(b'"') {
            return Ok(self.text[from..end].into());
        }
        let mut units: Vec<u16> = self.text[from..end].encode_utf16().collect();
        loop {
            let Some(c) = self.text[self.at..].chars().next().filter(|c| *c >= ' ') else { return self.wrong(engine) };
            self.at += c.len_utf8();
            match c {
                '"' => return Ok(units.into()),
                '\\' => {
                    let unit = match self.peek() {
                        Some(c @ (b'"' | b'\\' | b'/')) => c.into(),
                        Some(b'b') => 8,
                        Some(b'f') => 12,
                        Some(b'n') => 10,
                        Some(b'r') => 13,
                        Some(b't') => 9,
                        Some(b'u') => match self.text.get(self.at + 1..self.at + 5).filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|hex| u16::from_str_radix(hex, 16).ok()) {
                            Some(unit) => {
                                self.at += 4;
                                unit
                            }
                            None => return self.wrong(engine),
                        },
                        _ => return self.wrong(engine),
                    };
                    self.at += 1;
                    units.push(unit);
                }
                c => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
            }
        }
    }

    fn value(&mut self, engine: &mut Engine, depth: u32) -> Got<Value> {
        if depth > DEEPEST {
            return engine.fail("RangeError", "JSON: it is too deep");
        }
        self.blank();
        match self.peek() {
            Some(b'"') => {
                let text = self.string(engine)?;
                Ok(engine.words(text))
            }
            Some(b'[') => {
                self.at += 1;
                let mut values = Vec::new();
                self.blank();
                if !self.eat(b']') {
                    loop {
                        values.push(self.value(engine, depth + 1)?);
                        self.blank();
                        if self.eat(b']') {
                            break;
                        }
                        if !self.eat(b',') {
                            return self.wrong(engine);
                        }
                    }
                }
                engine.is_room()?;
                Ok(engine.list(values))
            }
            Some(b'{') => {
                self.at += 1;
                let object = engine.object();
                self.blank();
                if !self.eat(b'}') {
                    loop {
                        self.blank();
                        let name = self.string(engine)?;
                        self.blank();
                        if !self.eat(b':') {
                            return self.wrong(engine);
                        }
                        let value = self.value(engine, depth + 1)?;
                        let key = engine.names.key(&name);
                        engine.define(object, key, value, ALL);
                        self.blank();
                        if self.eat(b'}') {
                            break;
                        }
                        if !self.eat(b',') {
                            return self.wrong(engine);
                        }
                    }
                }
                engine.is_room()?;
                Ok(Value::Object(object))
            }
            Some(b'-' | b'0'..=b'9') => {
                let rest = &self.text[self.at..];
                let front = rest.strip_prefix('-').unwrap_or(rest);
                let end = rest.bytes().position(|b| !matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')).unwrap_or(rest.len());
                let bytes = front.as_bytes();
                let zero = bytes.first() == Some(&b'0') && bytes.get(1).is_some_and(u8::is_ascii_digit);
                match rest[..end].parse::<f64>() {
                    Ok(value) if !zero && !rest[..end].ends_with('.') && !rest[..end].contains(".e") && bytes.first().is_some_and(u8::is_ascii_digit) => {
                        self.at += end;
                        Ok(Value::Number(value))
                    }
                    _ => self.wrong(engine),
                }
            }
            _ => {
                for (word, value) in [("true", Value::Bool(true)), ("false", Value::Bool(false)), ("null", Value::Null)] {
                    if self.text[self.at..].starts_with(word) {
                        self.at += word.len();
                        return Ok(value);
                    }
                }
                self.wrong(engine)
            }
        }
    }
}

/// What a function makes of what was read, from the inside out.
fn revived(engine: &mut Engine, holder: Ref, key: Key, by: &Value, depth: u32) -> Got<Value> {
    let holder_value = Value::Object(holder);
    let value = engine.get(&holder_value, key)?;
    if let Value::Object(object) = value {
        if depth > DEEPEST {
            return engine.fail("RangeError", "JSON: it is too deep");
        }
        for key in engine.seen_keys(object)? {
            match revived(engine, object, key, by, depth + 1)? {
                Value::Undefined => _ = engine.delete(object, key)?,
                value => engine.set(&Value::Object(object), key, value, false)?,
            }
        }
    }
    let name = Value::Text(engine.names.text(key));
    engine.call(by, holder_value, alloc::vec![name, value])
}

struct Writer {
    all: String,
    step: String,
    /// A function that says what is written, if it is one.
    by: Value,
    only: Option<Vec<Key>>,
    above: Vec<Ref>,
}

impl Writer {
    fn line(&mut self) {
        if !self.step.is_empty() {
            self.all.push('\n');
            for _ in 0..self.above.len() {
                self.all += &self.step;
            }
        }
    }

    /// Whether there was something to write.
    fn value(&mut self, engine: &mut Engine, holder: Ref, key: Key) -> Got<bool> {
        engine.spend(1)?;
        let mut value = engine.get(&Value::Object(holder), key)?;
        if let Value::Object(_) = value {
            let own = engine.get(&value, names::TO_JSON)?;
            if engine.is_function(&own) {
                let name = Value::Text(engine.names.text(key));
                value = engine.call(&own, value, alloc::vec![name])?;
            }
        }
        if engine.is_function(&self.by) {
            let name = Value::Text(engine.names.text(key));
            value = engine.call(&self.by, Value::Object(holder), alloc::vec![name, value])?;
        }
        if let Value::Object(object) = value
            && let Kind::Boxed(inner) = &engine.heap.object(object).kind
        {
            value = inner.clone();
        }
        match value {
            Value::Undefined | Value::Empty | Value::Symbol(_) => return Ok(false),
            Value::Null => self.all += "null",
            Value::Bool(value) => self.all += if value { "true" } else { "false" },
            Value::Number(value) => self.all += &if value.is_finite() { text::written(value) } else { "null".into() },
            Value::Text(text) => quoted(&mut self.all, &text),
            Value::Object(object) => {
                if engine.heap.object(object).can_be_called() {
                    return Ok(false);
                }
                if self.above.contains(&object) {
                    return engine.wrong("JSON: an object is in itself");
                }
                if self.above.len() > DEEPEST as usize {
                    return engine.fail("RangeError", "JSON: it is too deep");
                }
                self.above.push(object);
                let mut any = false;
                let is_list = engine.is_list(&Value::Object(object));
                if is_list {
                    let count = engine.items(&Value::Object(object))?.len();
                    self.all.push('[');
                    for at in 0..count {
                        if at > 0 {
                            self.all.push(',');
                        }
                        self.line();
                        if !self.value(engine, object, Key::index(at as u32))? {
                            self.all += "null";
                        }
                        any = true;
                    }
                } else {
                    self.all.push('{');
                    let keys = match &self.only {
                        Some(only) => only.clone(),
                        None => engine.seen_keys(object)?,
                    };
                    for key in keys {
                        let before = self.all.len();
                        if any {
                            self.all.push(',');
                        }
                        self.line();
                        quoted(&mut self.all, &engine.names.text(key));
                        self.all += if self.step.is_empty() { ":" } else { ": " };
                        if self.value(engine, object, key)? { any = true } else { self.all.truncate(before) }
                    }
                }
                self.above.pop();
                if any {
                    self.line();
                }
                self.all.push(if is_list { ']' } else { '}' });
                if self.all.len() > engine.room {
                    return engine.fail("RangeError", "JSON: the text would be too long");
                }
            }
        }
        Ok(true)
    }
}

fn quoted(all: &mut String, text: &Text) {
    all.push('"');
    for c in char::decode_utf16(text.units().iter().copied()) {
        match c {
            Ok('"') => all.push_str("\\\""),
            Ok('\\') => all.push_str("\\\\"),
            Ok('\n') => all.push_str("\\n"),
            Ok('\r') => all.push_str("\\r"),
            Ok('\t') => all.push_str("\\t"),
            Ok('\u{8}') => all.push_str("\\b"),
            Ok('\u{c}') => all.push_str("\\f"),
            Ok(c) if c < ' ' => all.push_str(&format!("\\u{:04x}", c as u32)),
            Ok(c) => all.push(c),
            Err(half) => all.push_str(&format!("\\u{:04x}", half.unpaired_surrogate())),
        }
    }
    all.push('"');
}

// Dates.

/// Days since 1970 of the first of a month, counted from 0 and as far as wanted.
fn days(year: f64, month: f64) -> f64 {
    let year = year + libm::floor(month / 12.0);
    let month = month - libm::floor(month / 12.0) * 12.0;
    // Years that begin in March have their longer day last.
    let (year, month) = if month < 2.0 { (year - 1.0, month + 10.0) } else { (year, month - 2.0) };
    365.0 * year + libm::floor(year / 4.0) - libm::floor(year / 100.0) + libm::floor(year / 400.0) + libm::floor((153.0 * month + 2.0) / 5.0) - 719_468.0
}

/// Year, month, day, hour, minute, second, thousandths, and day of the week.
fn split(time: f64) -> [i64; 8] {
    if time.is_nan() {
        return [0; 8];
    }
    let day = libm::floor(time / DAY);
    let rest = (time - day * DAY) as i64;
    let mut year = 1970.0 + libm::floor(day / 365.2425);
    while days(year, 0.0) > day {
        year -= 1.0;
    }
    while days(year + 1.0, 0.0) <= day {
        year += 1.0;
    }
    let month = (0..12).rev().find(|month| days(year, f64::from(*month)) <= day).unwrap_or(0);
    let first = days(year, f64::from(month));
    [year as i64, month.into(), (day - first) as i64 + 1, rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000, (day as i64 + 4).rem_euclid(7)]
}

fn joined(parts: [f64; 7]) -> f64 {
    let [year, month, day, hour, minute, second, thousandths] = parts;
    (days(year, month) + day - 1.0) * DAY + hour * 3_600_000.0 + minute * 60_000.0 + second * 1000.0 + thousandths
}

fn clipped(time: f64) -> f64 {
    if time.abs() <= 8.64e15 { libm::trunc(time) + 0.0 } else { f64::NAN }
}

fn made_date(engine: &mut Engine, given: &[Value]) -> Got<f64> {
    let mut parts = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (part, value) in parts.iter_mut().zip(given) {
        *part = libm::trunc(engine.number(value)?);
    }
    if (0.0..100.0).contains(&parts[0]) {
        parts[0] += 1900.0;
    }
    Ok(joined(parts))
}

fn time_of(engine: &mut Engine, this: &Value) -> Got<f64> {
    if let Value::Object(object) = this
        && let Kind::Date(time) = engine.heap.object(*object).kind
    {
        return Ok(time);
    }
    engine.wrong("this is no Date")
}

fn hold_time(engine: &mut Engine, this: &Value, time: f64) -> Got<Value> {
    if let Value::Object(object) = this {
        engine.heap.object_mut(*object).kind = Kind::Date(clipped(time));
    }
    Ok(Value::Number(clipped(time)))
}

fn date_part(engine: &mut Engine, this: &Value, part: usize, local: bool) -> Got<Value> {
    let time = time_of(engine, this)? + if local { f64::from(engine.ahead) * 60_000.0 } else { 0.0 };
    Ok(Value::Number(if time.is_nan() { time } else { split(time)[part] as f64 }))
}

fn set_date(engine: &mut Engine, this: &Value, given: &[Value], from: usize, local: bool) -> Got<Value> {
    let ahead = if local { f64::from(engine.ahead) * 60_000.0 } else { 0.0 };
    let mut time = time_of(engine, this)? + ahead;
    if time.is_nan() && from == 0 {
        time = 0.0;
    }
    let mut parts = [0.0; 7];
    parts.iter_mut().zip(split(time)).for_each(|(part, value)| *part = value as f64);
    // A year may take month and day along, hours all up to thousandths.
    let last = if from < 3 { 3 } else { 7 };
    for (part, value) in parts[from..last].iter_mut().zip(given) {
        *part = libm::trunc(engine.number(value)?);
    }
    let made = if time.is_nan() || given.is_empty() { f64::NAN } else { joined(parts) - ahead };
    hold_time(engine, this, made)
}

fn iso(time: f64) -> String {
    let [year, month, day, hour, minute, second, thousandths, _] = split(time);
    let year = if (0..10_000).contains(&year) { format!("{year:04}") } else { format!("{}{:06}", if year < 0 { '-' } else { '+' }, year.abs()) };
    format!("{year}-{:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{thousandths:03}Z", month + 1)
}

fn date_text(time: f64, ahead: i32, date: bool, clock: bool) -> String {
    if time.is_nan() {
        return "Invalid Date".into();
    }
    let [year, month, day, hour, minute, second, _, week] = split(time + f64::from(ahead) * 60_000.0);
    let mut all = String::new();
    if date {
        all += &format!("{} {} {day:02} {year:04}", DAYS[week as usize], MONTHS[month as usize]);
    }
    if clock {
        all += &format!("{}{hour:02}:{minute:02}:{second:02} GMT{}{:02}{:02}", if date { " " } else { "" }, if ahead < 0 { '-' } else { '+' }, ahead.abs() / 60, ahead.abs() % 60);
    }
    all
}

/// `30.12.2026 14:05:09` in Turkish, else `12/30/2026, 2:05:09 PM`.
fn local_date(engine: &mut Engine, this: &Value, given: &[Value], date: bool, clock: bool) -> Got<Value> {
    let time = time_of(engine, this)?;
    if time.is_nan() {
        return Ok("Invalid Date".into());
    }
    let [year, month, day, hour, minute, second, ..] = split(time + f64::from(engine.ahead) * 60_000.0);
    let turkish = crate::texts::is_turkish(engine, at(given, 0))?;
    let mut all = String::new();
    if date {
        all += &if turkish { format!("{day:02}.{:02}.{year}", month + 1) } else { format!("{}/{day}/{year}", month + 1) };
    }
    if clock {
        if date {
            all += if turkish { " " } else { ", " };
        }
        all += &if turkish { format!("{hour:02}:{minute:02}:{second:02}") } else { format!("{}:{minute:02}:{second:02} {}", (hour + 11) % 12 + 1, if hour < 12 { "AM" } else { "PM" }) };
    }
    Ok(all.into())
}

/// `2026-12-30T14:05:09.123+03:00` in part or whole, or words such as
/// `30 Dec 2026 14:05 GMT`.
fn read_date(text: &str, ahead: i32) -> f64 {
    let text = text.trim();
    read_iso(text).or_else(|| read_words(text)).map_or(f64::NAN, |(time, zone)| clipped(time - f64::from(zone.unwrap_or(ahead)) * 60_000.0))
}

fn read_zone(text: &str) -> Option<i32> {
    let minus = text.starts_with('-');
    let digits: String = text.strip_prefix(['+', '-'])?.chars().filter(|c| *c != ':').collect();
    if !matches!(digits.len(), 2 | 4) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let minutes = digits[..2].parse::<i32>().ok()? * 60 + digits.get(2..4).and_then(|minutes| minutes.parse::<i32>().ok()).unwrap_or(0);
    Some(if minus { -minutes } else { minutes })
}

fn read_clock(text: &str) -> Option<[f64; 4]> {
    let mut parts = [0.0; 4];
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let mut count = 0;
    for (at, piece) in whole.split(':').enumerate() {
        if at > 2 || piece.is_empty() || piece.len() > 2 || !piece.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parts[at] = piece.parse().ok()?;
        count = at;
    }
    if !part.is_empty() {
        parts[3] = libm::floor(format!("0.{part}").parse::<f64>().ok()? * 1000.0 + 1e-6);
    }
    (count > 0 && parts[0] <= 24.0 && parts[1] < 60.0 && parts[2] < 60.0).then_some(parts)
}

fn read_iso(text: &str) -> Option<(f64, Option<i32>)> {
    let (date, clock) = text.split_once(['T', ' ']).map_or((text, None), |(date, clock)| (date, Some(clock)));
    let mut parts = [0.0, 1.0, 1.0];
    for (at, piece) in date.split('-').enumerate() {
        if at > 2 || piece.len() != if at == 0 { 4 } else { 2 } || !piece.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parts[at] = piece.parse().ok()?;
    }
    if !(1.0..=12.0).contains(&parts[1]) || !(1.0..=31.0).contains(&parts[2]) {
        return None;
    }
    // A day alone is by UTC, one with a clock by the clock on the wall.
    let (mut hours, mut zone) = ([0.0; 4], Some(0));
    if let Some(clock) = clock {
        let clock = clock.trim();
        let end = clock.find(['Z', 'z', '+', '-']).unwrap_or(clock.len());
        hours = read_clock(clock[..end].trim())?;
        zone = match &clock[end..] {
            "" => None,
            "Z" | "z" => Some(0),
            zone => Some(read_zone(zone)?),
        };
    }
    Some((joined([parts[0], parts[1] - 1.0, parts[2], hours[0], hours[1], hours[2], hours[3]]), zone))
}

fn read_words(text: &str) -> Option<(f64, Option<i32>)> {
    let (mut year, mut month, mut day, mut hours, mut zone) = (None, None, None, [0.0; 4], None);
    for word in text.split([' ', ',']).filter(|word| !word.is_empty() && !word.starts_with('(')) {
        let small = word.to_ascii_lowercase();
        if word.contains('/') {
            let mut pieces = word.split('/').map(|piece| piece.parse::<f64>().ok());
            (month, day, year) = (pieces.next()?.map(|month| month - 1.0), pieces.next()?, pieces.next()?);
        } else if word.contains(':') {
            hours = read_clock(word)?;
        } else if let Some(at) = MONTHS.iter().position(|month| small.len() >= 3 && small.starts_with(&month.to_ascii_lowercase())) {
            month = Some(at as f64);
        } else if small == "am" || small == "pm" {
            hours[0] = hours[0] % 12.0 + if small == "pm" { 12.0 } else { 0.0 };
        } else if let Some(rest) = small.strip_prefix("gmt").or_else(|| small.strip_prefix("utc")).or_else(|| (small == "z").then_some("")) {
            zone = Some(if rest.is_empty() { 0 } else { read_zone(rest)? });
        } else if small.starts_with(['+', '-']) {
            zone = Some(read_zone(&small)?);
        } else if let Ok(number) = small.parse::<f64>() {
            if day.is_none() && number <= 31.0 { day = Some(number) } else { year = Some(number) }
        } else if !DAYS.iter().any(|day| small.starts_with(&day.to_ascii_lowercase())) {
            return None;
        }
    }
    Some((joined([year?, month?, day.unwrap_or(1.0), hours[0], hours[1], hours[2], hours[3]]), zone))
}
