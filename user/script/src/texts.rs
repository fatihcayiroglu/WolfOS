//! What texts and regular expressions can do. Replacing by what a function says is
//! in `prelude.js`.
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::heap::*;
use crate::names;
use crate::own::at;
use crate::regular::Regular;
use crate::run::{Engine, Got, Stop};
use crate::text::{Text, find, is_blank_unit};

/// Where the whole and each group of a match are.
type Groups = Vec<Option<(usize, usize)>>;
const LONGEST: usize = 1 << 25;

impl Engine {
    pub(crate) fn texts(&mut self) {
        self.class("String", 1, |engine, _, given| {
            let target = core::mem::take(&mut engine.target);
            let text = match given.first() {
                None => Value::Text("".into()),
                Some(symbol @ Value::Symbol(_)) => engine.told_of(symbol).into(),
                Some(value) => Value::Text(engine.text(value)?),
            };
            if let Value::Undefined = target {
                return Ok(text);
            }
            let parent = engine.parent_for(&target, engine.parents.text)?;
            Ok(engine.with(parent, Kind::Boxed(text)))
        }, self.parents.text, &[
            ("fromCharCode", 1, |engine, _, given| {
                let units = given.iter().map(|unit| engine.number(unit).map(|unit| crate::values::whole(unit) as u16)).collect::<Got<Vec<u16>>>()?;
                Ok(engine.words(units))
            }),
            ("fromCodePoint", 1, |engine, _, given| {
                let mut units = Vec::new();
                for one in given {
                    let one = engine.number(one)?;
                    match char::from_u32(one as u32) {
                        Some(c) if f64::from(one as u32) == one => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
                        None if (55296.0..57344.0).contains(&one) => units.push(one as u16),
                        _ => return engine.fail("RangeError", "this is no letter"),
                    }
                }
                Ok(engine.words(units))
            }),
            ("raw", 1, |engine, _, given| {
                let raws = engine.get(at(given, 0), names::RAW)?;
                let mut units = Vec::new();
                let raws = engine.items(&raws)?;
                for (place, raw) in raws.iter().enumerate() {
                    units.extend_from_slice(engine.text(raw)?.units());
                    if place + 1 < raws.len() && place + 1 < given.len() {
                        units.extend_from_slice(engine.text(&given[place + 1])?.units());
                    }
                }
                Ok(engine.words(units))
            }),
        ]);
        self.give(self.parents.text, &[
            ("toString", 0, |engine, this, _| own_text(engine, this)), ("valueOf", 0, |engine, this, _| own_text(engine, this)),
            ("charAt", 1, |engine, this, given| {
                let (text, place) = (this_text(engine, this)?, engine.integer(at(given, 0))?);
                Ok(unit_at(&text, place).map_or_else(|| "".into(), |unit| Value::Text([unit][..].into())))
            }),
            ("at", 1, |engine, this, given| {
                let (text, place) = (this_text(engine, this)?, engine.integer(at(given, 0))?);
                Ok(unit_at(&text, if place < 0.0 { place + text.len() as f64 } else { place }).map_or(Value::Undefined, |unit| Value::Text([unit][..].into())))
            }),
            ("charCodeAt", 1, |engine, this, given| {
                let (text, place) = (this_text(engine, this)?, engine.integer(at(given, 0))?);
                Ok(Value::Number(unit_at(&text, place).map_or(f64::NAN, f64::from)))
            }),
            ("codePointAt", 1, |engine, this, given| {
                let (text, place) = (this_text(engine, this)?, engine.integer(at(given, 0))?);
                if unit_at(&text, place).is_none() {
                    return Ok(Value::Undefined);
                }
                let first = char::decode_utf16(text.units()[place as usize..].iter().copied()).next();
                Ok(first.map_or(Value::Undefined, |c| Value::Number(c.map_or_else(|unit| unit.unpaired_surrogate().into(), |c| f64::from(c as u32)))))
            }),
            ("indexOf", 1, |engine, this, given| {
                let (text, wanted) = (this_text(engine, this)?, engine.text(at(given, 0))?);
                let from = engine.place(given.get(1), text.len(), 0)?;
                engine.spend(text.len() / 64)?;
                Ok(Value::Number(text.find(wanted.units(), from).map_or(-1.0, |at| at as f64)))
            }),
            ("lastIndexOf", 1, |engine, this, given| {
                let (text, wanted) = (this_text(engine, this)?, engine.text(at(given, 0))?);
                let from = match given.get(1) {
                    Some(from) => engine.number(from)?,
                    None => f64::NAN,
                };
                let last = if from.is_nan() { text.len() } else { from.clamp(0.0, text.len() as f64) as usize };
                engine.spend(text.len() / 16)?;
                Ok(Value::Number((0..=last).rev().find(|at| text.units()[*at..].starts_with(wanted.units())).map_or(-1.0, |at| at as f64)))
            }),
            ("includes", 1, |engine, this, given| {
                let (text, wanted) = (this_text(engine, this)?, no_regular(engine, at(given, 0))?);
                let from = engine.place(given.get(1), text.len(), 0)?;
                engine.spend(text.len() / 64)?;
                Ok(Value::Bool(text.find(wanted.units(), from).is_some()))
            }),
            ("startsWith", 1, |engine, this, given| {
                let (text, wanted) = (this_text(engine, this)?, no_regular(engine, at(given, 0))?);
                let from = engine.place(given.get(1), text.len(), 0)?;
                Ok(Value::Bool(text.units()[from..].starts_with(wanted.units())))
            }),
            ("endsWith", 1, |engine, this, given| {
                let (text, wanted) = (this_text(engine, this)?, no_regular(engine, at(given, 0))?);
                let to = engine.place(given.get(1), text.len(), text.len())?;
                Ok(Value::Bool(text.units()[..to].ends_with(wanted.units())))
            }),
            ("slice", 2, |engine, this, given| {
                let text = this_text(engine, this)?;
                let (from, to) = (engine.place(given.first(), text.len(), 0)?, engine.place(given.get(1), text.len(), text.len())?);
                Ok(engine.words(text.units().get(from..to).unwrap_or(&[])))
            }),
            ("substring", 2, |engine, this, given| {
                let text = this_text(engine, this)?;
                let mut end = |value: &Value, or: f64| Ok(if let Value::Undefined = value { or } else { engine.integer(value)?.clamp(0.0, text.len() as f64) } as usize);
                let (from, to) = (end(at(given, 0), 0.0)?, end(at(given, 1), text.len() as f64)?);
                Ok(engine.words(&text.units()[from.min(to)..from.max(to)]))
            }),
            ("substr", 2, |engine, this, given| {
                let text = this_text(engine, this)?;
                let from = engine.place(given.first(), text.len(), 0)?;
                let count = if given.len() < 2 { f64::INFINITY } else { engine.integer(&given[1])? };
                let to = from + count.clamp(0.0, (text.len() - from) as f64) as usize;
                Ok(engine.words(&text.units()[from..to]))
            }),
            ("toUpperCase", 0, |engine, this, _| Ok(this_text(engine, this)?.string().to_uppercase().into())), ("toLowerCase", 0, |engine, this, _| Ok(this_text(engine, this)?.string().to_lowercase().into())),
            ("toLocaleUpperCase", 0, |engine, this, given| {
                let text = this_text(engine, this)?.string();
                let turkish = is_turkish(engine, at(given, 0))?;
                Ok(if turkish { text.replace('i', "İ") } else { text }.to_uppercase().into())
            }),
            ("toLocaleLowerCase", 0, |engine, this, given| {
                let text = this_text(engine, this)?.string();
                let turkish = is_turkish(engine, at(given, 0))?;
                Ok(if turkish { text.replace('I', "ı").replace('İ', "i") } else { text }.to_lowercase().into())
            }),
            ("trim", 0, |engine, this, _| trim(engine, this, true, true)), ("trimStart", 0, |engine, this, _| trim(engine, this, true, false)), ("trimEnd", 0, |engine, this, _| trim(engine, this, false, true)),
            ("padStart", 2, |engine, this, given| pad(engine, this, given, true)), ("padEnd", 2, |engine, this, given| pad(engine, this, given, false)),
            ("repeat", 1, |engine, this, given| {
                let (text, count) = (this_text(engine, this)?, engine.integer(at(given, 0))?);
                if count < 0.0 || count * text.len() as f64 > LONGEST as f64 {
                    return engine.fail("RangeError", "no such count");
                }
                engine.spend(count as usize * text.len() / 64)?;
                Ok(engine.words(text.units().repeat(count as usize)))
            }),
            ("concat", 1, |engine, this, given| {
                let mut units = this_text(engine, this)?.units().to_vec();
                for more in given {
                    units.extend_from_slice(engine.text(more)?.units());
                }
                Ok(engine.words(units))
            }),
            ("localeCompare", 1, |engine, this, given| {
                let (left, right) = (this_text(engine, this)?.string(), engine.text(at(given, 0))?.string());
                Ok(Value::Number(f64::from(ordered(&left).cmp(&ordered(&right)).then_with(|| right.cmp(&left)) as i8)))
            }),
            ("split", 2, split),
            ("match", 1, |engine, this, given| {
                let (text, regular) = (this_text(engine, this)?, engine.to_regular(at(given, 0), "")?);
                if !engine.known_regular(&regular)?.global {
                    return engine.execute(&regular, &text);
                }
                let all: Vec<Value> = engine.matches(&regular, &text)?.iter().map(|groups| part(&text, groups[0])).collect();
                Ok(if all.is_empty() { Value::Null } else { engine.list(all) })
            }),
            ("matchAll", 1, |engine, this, given| {
                let (text, regular) = (this_text(engine, this)?, engine.to_regular(at(given, 0), "g")?);
                let known = engine.known_regular(&regular)?;
                if !known.global {
                    return engine.wrong("matchAll needs the flag g");
                }
                let mut all = Vec::new();
                for groups in engine.matches(&regular, &text)? {
                    all.push(engine.told_match(&known, &text, &groups));
                }
                Ok(engine.with(engine.parents.each, Kind::Each(Each::Fixed(all, 0))))
            }),
            ("search", 1, |engine, this, given| {
                let (text, regular) = (this_text(engine, this)?, engine.to_regular(at(given, 0), "")?);
                let known = engine.known_regular(&regular)?;
                Ok(Value::Number(engine.try_at(&known, &text, 0)?.and_then(|groups| groups[0]).map_or(-1.0, |(from, _)| from as f64)))
            }),
            ("@iterator", 0, |engine, this, _| {
                let text = this_text(engine, this)?;
                Ok(engine.with(engine.parents.each, Kind::Each(Each::Text(text, 0))))
            }),
        ]);
        self.class("RegExp", 2, |engine, _, given| {
            engine.target = Value::Undefined;
            if let Some(known) = engine.is_regular(at(given, 0)) {
                let flags = if let Value::Undefined = at(given, 1) { known.flags.clone() } else { engine.text(at(given, 1))? };
                return engine.regular(&known.source, &flags);
            }
            let source = if let Value::Undefined = at(given, 0) { "".into() } else { engine.text(at(given, 0))? };
            let flags = if let Value::Undefined = at(given, 1) { "".into() } else { engine.text(at(given, 1))? };
            engine.regular(&if source.is_empty() { "(?:)".into() } else { source }, &flags)
        }, self.parents.regular, &[]);
        self.give(self.parents.regular, &[
            ("exec", 1, |engine, this, given| {
                let text = engine.text(at(given, 0))?;
                engine.execute(this, &text)
            }),
            ("test", 1, |engine, this, given| {
                let text = engine.text(at(given, 0))?;
                Ok(Value::Bool(!matches!(engine.execute(this, &text)?, Value::Null)))
            }),
            ("toString", 0, |engine, this, _| {
                let known = engine.known_regular(this)?;
                Ok(alloc::format!("/{}/{}", known.source.string(), known.flags.string()).into())
            }),
            ("get source", 0, |engine, this, _| engine.known_regular(this).map(|known| Value::Text(known.source.clone()))),
            ("get flags", 0, |engine, this, _| engine.known_regular(this).map(|known| Value::Text(known.flags.clone()))),
            ("get global", 0, |engine, this, _| has_flag(engine, this, b'g')), ("get ignoreCase", 0, |engine, this, _| has_flag(engine, this, b'i')), ("get multiline", 0, |engine, this, _| has_flag(engine, this, b'm')),
            ("get sticky", 0, |engine, this, _| has_flag(engine, this, b'y')), ("get unicode", 0, |engine, this, _| has_flag(engine, this, b'u')), ("get dotAll", 0, |engine, this, _| has_flag(engine, this, b's')),
        ]);
    }

    pub(crate) fn regular(&mut self, source: &Text, flags: &Text) -> Got<Value> {
        match Regular::new(source, flags) {
            Ok(regular) => {
                self.heap.taken += source.len() * 60;
                let regular = self.with(self.parents.regular, Kind::Regular(Rc::new(regular)));
                if let Value::Object(object) = regular {
                    self.define(object, names::LAST_INDEX, Value::Number(0.0), WRITE);
                }
                Ok(regular)
            }
            Err(why) => self.fail("SyntaxError", alloc::format!("/{}/: {why}", source.string())),
        }
    }

    pub(crate) fn is_regular(&self, value: &Value) -> Option<Rc<Regular>> {
        let Value::Object(object) = value else { return None };
        if let Kind::Regular(regular) = &self.heap.object(*object).kind { Some(regular.clone()) } else { None }
    }

    fn known_regular(&mut self, value: &Value) -> Got<Rc<Regular>> {
        match self.is_regular(value) {
            Some(regular) => Ok(regular),
            None => self.wrong("this is no regular expression"),
        }
    }

    fn to_regular(&mut self, value: &Value, flags: &str) -> Got<Value> {
        if self.is_regular(value).is_some() {
            return Ok(value.clone());
        }
        let source = if let Value::Undefined = value { "(?:)".into() } else { self.text(value)? };
        self.regular(&source, &flags.into())
    }

    fn try_at(&mut self, regular: &Regular, text: &Text, from: usize) -> Got<Option<Groups>> {
        self.spend(16 + (text.len() - from.min(text.len())) / 32)?;
        if from > text.len() {
            return Ok(None);
        }
        match regular.find(text.units(), from) {
            Some(found) => Ok(found),
            None => Err(Stop::End("a regular expression took too long")),
        }
    }

    /// `exec`, minding `lastIndex`.
    fn execute(&mut self, this: &Value, text: &Text) -> Got<Value> {
        let regular = self.known_regular(this)?;
        let goes_on = regular.global || regular.sticky;
        let from = if goes_on {
            let last = self.get(this, names::LAST_INDEX)?;
            self.integer(&last)?.max(0.0) as usize
        } else {
            0
        };
        let found = self.try_at(&regular, text, from)?;
        if goes_on {
            let end = found.as_ref().and_then(|groups| groups[0]).map_or(0, |(_, end)| end);
            self.set(this, names::LAST_INDEX, Value::Number(end as f64), true)?;
        }
        Ok(match found {
            Some(groups) => self.told_match(&regular, text, &groups),
            None => Value::Null,
        })
    }

    /// Every match, or the first if it is not global.
    fn matches(&mut self, this: &Value, text: &Text) -> Got<Vec<Groups>> {
        let regular = self.known_regular(this)?;
        let (mut all, mut from) = (Vec::new(), 0);
        if regular.sticky && !regular.global {
            let last = self.get(this, names::LAST_INDEX)?;
            from = self.integer(&last)?.max(0.0) as usize;
        }
        while let Some(groups) = self.try_at(&regular, text, from)? {
            let Some((start, end)) = groups[0] else { break };
            from = if end == start { next_letter(text, end) } else { end };
            all.push(groups);
            if !regular.global {
                break;
            }
        }
        if regular.global {
            self.set(this, names::LAST_INDEX, Value::Number(0.0), true)?;
        }
        Ok(all)
    }

    fn named(&mut self, regular: &Regular, text: &Text, groups: &Groups) -> Value {
        if regular.names.is_empty() {
            return Value::Undefined;
        }
        let named = self.object();
        self.heap.object_mut(named).parent = None;
        for (name, number) in &regular.names {
            let name = self.names.of(name);
            self.define(named, name, part(text, groups[*number]), ALL);
        }
        Value::Object(named)
    }

    fn told_match(&mut self, regular: &Regular, text: &Text, groups: &Groups) -> Value {
        let list = self.list(groups.iter().map(|group| part(text, *group)).collect());
        let named = self.named(regular, text, groups);
        if let Value::Object(object) = list {
            self.define(object, names::INDEX, Value::Number(groups[0].map_or(0, |(from, _)| from) as f64), ALL);
            self.define(object, names::INPUT, Value::Text(text.clone()), ALL);
            self.define(object, names::GROUPS, named, ALL);
        }
        list
    }

    /// `(text, pattern, by, all)`: replaced, if `by` is a text; else a list of where
    /// each match begins and ends and what the function is to be given.
    pub(crate) fn replace(&mut self, given: &[Value]) -> Got<Value> {
        let text = self.text(at(given, 0))?;
        let all = self.truth(at(given, 3));
        let regular = self.is_regular(at(given, 1));
        let found = if let Some(regular) = &regular {
            if all && !regular.global {
                return self.wrong("replaceAll needs the flag g");
            }
            self.matches(at(given, 1), &text)?
        } else {
            let wanted = self.text(at(given, 1))?;
            let (mut found, mut from) = (Vec::new(), 0);
            while let Some(at) = text.find(wanted.units(), from) {
                found.push(alloc::vec![Some((at, at + wanted.len()))]);
                from = at + wanted.len().max(1);
                if !all || from > text.len() {
                    break;
                }
            }
            found
        };
        self.spend(text.len() / 32 + found.len())?;
        if self.is_function(at(given, 2)) {
            let mut told = Vec::new();
            for groups in &found {
                let (from, to) = groups[0].unwrap_or_default();
                let mut values: Vec<Value> = groups.iter().map(|group| part(&text, *group)).collect();
                values.push(Value::Number(from as f64));
                values.push(Value::Text(text.clone()));
                if let Some(regular) = regular.as_ref().filter(|regular| !regular.names.is_empty()) {
                    values.push(self.named(regular, &text, groups));
                }
                let values = self.list(values);
                told.push(self.list(alloc::vec![Value::Number(from as f64), Value::Number(to as f64), values]));
            }
            return Ok(self.list(told));
        }
        let by = self.text(at(given, 2))?;
        let (mut units, mut last) = (Vec::with_capacity(text.len()), 0);
        for groups in &found {
            let (from, to) = groups[0].unwrap_or_default();
            units.extend_from_slice(&text.units()[last..from]);
            filled(&mut units, by.units(), &text, groups, regular.as_deref());
            last = to;
            if units.len() > LONGEST {
                return self.fail("RangeError", "the text would be too long");
            }
        }
        units.extend_from_slice(&text.units()[last..]);
        Ok(self.words(units))
    }
}

/// `by` with what `$1` and the like stand for.
fn filled(units: &mut Vec<u16>, by: &[u16], text: &Text, groups: &Groups, regular: Option<&Regular>) {
    let (from, to) = groups[0].unwrap_or_default();
    let digit = |at: usize| by.get(at).and_then(|unit| char::from_u32((*unit).into())).and_then(|c| c.to_digit(10)).map(|digit| digit as usize);
    let mut at = 0;
    while at < by.len() {
        if by[at] != u16::from(b'$') || at + 1 == by.len() {
            units.push(by[at]);
            at += 1;
            continue;
        }
        let mut group = |number: usize| if let Some((from, to)) = groups[number] { units.extend_from_slice(&text.units()[from..to]) };
        let one = digit(at + 1).filter(|one| *one > 0 && *one < groups.len());
        let two = digit(at + 1).zip(digit(at + 2)).map(|(one, two)| one * 10 + two).filter(|two| *two > 0 && *two < groups.len());
        at += match (by[at + 1], one, two) {
            (_, _, Some(number)) => {
                group(number);
                3
            }
            (_, Some(number), None) => {
                group(number);
                2
            }
            (36, ..) => {
                units.push(36);
                2
            }
            (38, ..) => {
                group(0);
                2
            }
            (96, ..) => {
                units.extend_from_slice(&text.units()[..from]);
                2
            }
            (39, ..) => {
                units.extend_from_slice(&text.units()[to..]);
                2
            }
            (60, ..) if regular.is_some_and(|regular| !regular.names.is_empty()) && by[at..].contains(&62) => {
                let end = by[at..].iter().position(|unit| *unit == 62).unwrap_or(2);
                let name = String::from_utf16_lossy(&by[at + 2..at + end]);
                if let Some((_, number)) = regular.and_then(|regular| regular.names.iter().find(|(known, _)| *known == name)) {
                    group(*number);
                }
                end + 1
            }
            _ => {
                units.push(36);
                1
            }
        };
    }
}

fn part(text: &Text, group: Option<(usize, usize)>) -> Value {
    group.map_or(Value::Undefined, |(from, to)| Value::Text(text.units()[from..to].into()))
}

fn next_letter(text: &Text, at: usize) -> usize {
    let pair = matches!(text.units().get(at..at + 2), Some([0xd800..0xdc00, 0xdc00..0xe000]));
    at + if pair { 2 } else { 1 }
}

fn this_text(engine: &mut Engine, this: &Value) -> Got<Text> {
    if let Value::Undefined | Value::Null = this {
        return engine.wrong("nothing is no text");
    }
    engine.text(this)
}

fn own_text(engine: &mut Engine, this: &Value) -> Got<Value> {
    match this {
        Value::Text(_) => return Ok(this.clone()),
        Value::Object(object) => if let Kind::Boxed(text @ Value::Text(_)) = &engine.heap.object(*object).kind {
            return Ok(text.clone());
        },
        _ => {}
    }
    engine.wrong("this is no text")
}

fn no_regular(engine: &mut Engine, value: &Value) -> Got<Text> {
    if engine.is_regular(value).is_some() { engine.wrong("a text is wanted, no regular expression") } else { engine.text(value) }
}

fn unit_at(text: &Text, place: f64) -> Option<u16> {
    if place < 0.0 { None } else { text.units().get(place as usize).copied() }
}

fn has_flag(engine: &mut Engine, this: &Value, flag: u8) -> Got<Value> {
    Ok(Value::Bool(engine.known_regular(this)?.flags.units().contains(&flag.into())))
}

pub(crate) fn is_turkish(engine: &mut Engine, language: &Value) -> Got<bool> {
    let language = if engine.is_list(language) { engine.get(language, Key::index(0))? } else { language.clone() };
    Ok(matches!(language, Value::Text(language) if language.string().starts_with("tr") || language.string().starts_with("az")))
}

fn trim(engine: &mut Engine, this: &Value, start: bool, end: bool) -> Got<Value> {
    let text = this_text(engine, this)?;
    let mut units = text.units();
    while let Some((first, rest)) = units.split_first().filter(|(first, _)| start && is_blank_unit(**first)) {
        _ = first;
        units = rest;
    }
    while let Some((_, rest)) = units.split_last().filter(|(last, _)| end && is_blank_unit(**last)) {
        units = rest;
    }
    Ok(if units.len() == text.len() { Value::Text(text) } else { engine.words(units) })
}

fn pad(engine: &mut Engine, this: &Value, given: &[Value], start: bool) -> Got<Value> {
    let (text, length) = (this_text(engine, this)?, engine.integer(at(given, 0))?);
    let by = if let Value::Undefined = at(given, 1) { " ".into() } else { engine.text(at(given, 1))? };
    if length <= text.len() as f64 || by.is_empty() {
        return Ok(Value::Text(text));
    }
    if length > LONGEST as f64 {
        return engine.fail("RangeError", "the text would be too long");
    }
    let count = length as usize - text.len();
    engine.spend(count / 16)?;
    let mut units: Vec<u16> = if start { Vec::new() } else { text.units().to_vec() };
    units.extend(by.units().iter().cycle().take(count));
    if start {
        units.extend_from_slice(text.units());
    }
    Ok(engine.words(units))
}

fn split(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let text = this_text(engine, this)?;
    let most = if let Value::Undefined = at(given, 1) { usize::MAX } else { engine.integer(at(given, 1))?.clamp(0.0, 4e9) as usize };
    if let Value::Undefined = at(given, 0) {
        return Ok(engine.list(alloc::vec![Value::Text(text)]));
    }
    let units = text.units();
    let (mut all, mut last) = (Vec::new(), 0);
    if let Some(regular) = engine.is_regular(at(given, 0)) {
        let mut from = 0;
        while from < units.len() && all.len() < most {
            let Some(groups) = engine.try_at(&regular, &text, from)? else { break };
            let Some((start, end)) = groups[0] else { break };
            if start >= units.len() {
                break;
            }
            if end == start && start == last {
                // Nothing is no border right behind the last one.
                from = start + 1;
                if start > last || from >= units.len() {
                    continue;
                }
                if let Some(next) = engine.try_at(&regular, &text, from)? && next[0] == Some((from, from)) {
                    all.push(part(&text, Some((last, from))));
                    all.extend(next[1..].iter().map(|group| part(&text, *group)));
                    last = from;
                }
                continue;
            }
            all.push(part(&text, Some((last, start))));
            all.extend(groups[1..].iter().map(|group| part(&text, *group)));
            (last, from) = (end, if end == start { end + 1 } else { end });
        }
        if units.is_empty() && engine.try_at(&regular, &text, 0)?.is_some() {
            return Ok(engine.list(Vec::new()));
        }
    } else {
        let by = engine.text(at(given, 0))?;
        engine.spend(units.len() / 32)?;
        if by.is_empty() {
            let all = units.iter().take(most).map(|unit| Value::Text([*unit][..].into())).collect();
            engine.spend(units.len())?;
            return Ok(engine.list(all));
        }
        while let Some(at) = find(units, by.units(), last).filter(|_| all.len() < most) {
            all.push(part(&text, Some((last, at))));
            last = at + by.len();
        }
    }
    all.push(part(&text, Some((last, units.len()))));
    all.truncate(most);
    engine.heap.taken += units.len() * 2 + all.len() * 32;
    engine.spend(all.len())?;
    Ok(engine.list(all))
}

/// A text as it is put in order: letters by where they are in the alphabet, Turkish
/// ones right behind those they look like, big ones as small ones.
fn ordered(text: &str) -> Vec<(u32, u8)> {
    text.chars().flat_map(|c| if c == 'I' || c == 'İ' { c.to_lowercase().next() } else { None }.into_iter().chain(c.to_lowercase().filter(move |_| c != 'I' && c != 'İ'))).map(|c| match c {
        'ç' => ('c', 1),
        'ğ' => ('g', 1),
        'ı' => ('h', 1),
        'ö' => ('o', 1),
        'ş' => ('s', 1),
        'ü' => ('u', 1),
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => ('a', 2),
        'è' | 'é' | 'ê' | 'ë' => ('e', 2),
        'ì' | 'í' | 'î' | 'ï' => ('i', 2),
        'ñ' => ('n', 2),
        'ò' | 'ó' | 'ô' | 'õ' => ('o', 2),
        'ù' | 'ú' | 'û' => ('u', 2),
        c => (c, 0),
    }).map(|(c, more)| (if c.is_alphanumeric() { c as u32 + 0x20_0000 } else { c as u32 }, more)).collect()
}
