//! What lists can do without calling a script; the rest is in `prelude.js`.
use alloc::vec::Vec;

use crate::heap::*;
use crate::names;
use crate::own::at;
use crate::run::{Engine, Got};
use crate::values;

impl Engine {
    pub(crate) fn lists(&mut self) {
        let list = self.parents.list;
        self.class("Array", 1, new_list, list, &[
            ("isArray", 1, |engine, _, given| Ok(Value::Bool(engine.is_list(at(given, 0))))),
            ("of", 0, |engine, _, given| Ok(engine.list(given.to_vec()))),
        ]);
        self.give(list, &[
            ("push", 1, |engine, this, given| engine.change(this, |values| {
                values.extend_from_slice(given);
                Value::Number(values.len() as f64)
            })),
            ("pop", 0, |engine, this, _| engine.change(this, |values| there(values.pop().unwrap_or_default()))),
            ("shift", 0, |engine, this, _| engine.change(this, |values| if values.is_empty() { Value::Undefined } else { there(values.remove(0)) })),
            ("unshift", 1, |engine, this, given| engine.change(this, |values| {
                values.splice(0..0, given.iter().cloned());
                Value::Number(values.len() as f64)
            })),
            ("reverse", 0, |engine, this, _| {
                engine.change(this, |values| {
                    values.reverse();
                    Value::Undefined
                })?;
                Ok(this.clone())
            }),
            ("splice", 2, splice), ("slice", 2, slice), ("concat", 1, concat), ("join", 1, join), ("toString", 0, |engine, this, _| join(engine, this, &[])),
            ("toLocaleString", 0, |engine, this, _| join(engine, this, &[])),
            ("indexOf", 1, |engine, this, given| find(engine, this, given, false, values::same)), ("lastIndexOf", 1, |engine, this, given| find(engine, this, given, true, values::same)),
            ("includes", 1, |engine, this, given| {
                let place = find(engine, this, given, false, |left, right| values::is(left, right) || values::same(left, right))?;
                Ok(Value::Bool(!matches!(place, Value::Number(-1.0))))
            }),
            ("fill", 1, |engine, this, given| {
                let length = engine.items(this)?.len();
                let (from, to) = (engine.place(given.get(1), length, 0)?, engine.place(given.get(2), length, length)?);
                engine.change(this, |values| {
                    if let Some(all) = values.get_mut(from..to) {
                        all.fill(at(given, 0).clone());
                    }
                    Value::Undefined
                })?;
                Ok(this.clone())
            }),
            ("at", 1, |engine, this, given| {
                let (values, place) = (engine.items(this)?, engine.integer(at(given, 0))?);
                let place = if place < 0.0 { place + values.len() as f64 } else { place };
                Ok(if place < 0.0 { Value::Undefined } else { at(&values, place as usize).clone() })
            }),
            ("flat", 0, |engine, this, given| {
                let depth = if given.is_empty() { 1.0 } else { engine.integer(at(given, 0))? };
                let mut all = Vec::new();
                let values = engine.items(this)?;
                engine.flatten(values, depth, &mut all)?;
                Ok(engine.list(all))
            }),
            ("keys", 0, |engine, this, _| engine.goes_through(this, What::Keys)), ("values", 0, |engine, this, _| engine.goes_through(this, What::Values)),
            ("entries", 0, |engine, this, _| engine.goes_through(this, What::Both)), ("@iterator", 0, |engine, this, _| engine.goes_through(this, What::Values)),
            ("copyWithin", 2, |engine, this, given| {
                let length = engine.items(this)?.len();
                let (to, from, end) = (engine.place(given.first(), length, 0)?, engine.place(given.get(1), length, 0)?, engine.place(given.get(2), length, length)?);
                engine.change(this, |values| {
                    let part: Vec<Value> = values.get(from..end).unwrap_or(&[]).to_vec();
                    values.iter_mut().skip(to).zip(part).for_each(|(place, value)| *place = value);
                    Value::Undefined
                })?;
                Ok(this.clone())
            }),
            ("with", 2, |engine, this, given| {
                let (mut values, place) = (engine.items(this)?, engine.integer(at(given, 0))?);
                let place = if place < 0.0 { place + values.len() as f64 } else { place };
                if place < 0.0 || place >= values.len() as f64 {
                    return engine.fail("RangeError", "no such place in the list");
                }
                values[place as usize] = at(given, 1).clone();
                Ok(engine.list(values))
            }),
            ("toReversed", 0, |engine, this, _| {
                let mut values = engine.items(this)?;
                values.reverse();
                Ok(engine.list(values))
            }),
            ("toSpliced", 2, |engine, this, given| {
                let values = engine.items(this)?;
                let list = engine.list(values);
                splice(engine, &list, given)?;
                Ok(list)
            }),
        ]);
        let each = self.parents.each;
        self.give(each, &[
            ("next", 0, |engine, this, _| {
                if !matches!(this, Value::Object(object) if matches!(engine.heap.object(*object).kind, Kind::Each(_))) {
                    return engine.wrong("this cannot be gone through");
                }
                let next = engine.advance(this);
                let done = next.is_none();
                Ok(engine.answer(next.unwrap_or_default(), done))
            }),
            ("@iterator", 0, |_, this, _| Ok(this.clone())),
        ]);
        self.tag(each, "Iterator");
    }

    pub fn is_list(&self, value: &Value) -> bool {
        match value {
            Value::Object(object) => match self.heap.object(*object).kind {
                Kind::List(_) => true,
                Kind::Proxy { target, .. } => self.is_list(&Value::Object(target)),
                _ => false,
            },
            _ => false,
        }
    }

    fn goes_through(&mut self, this: &Value, what: What) -> Got<Value> {
        let object = self.to_object(this)?;
        Ok(self.with(self.parents.each, Kind::Each(Each::List(object, 0, what))))
    }

    /// Change what is in a list.
    fn change(&mut self, this: &Value, change: impl FnOnce(&mut Vec<Value>) -> Value) -> Got<Value> {
        if let Value::Object(object) = this {
            let object = self.heap.object_mut(*object);
            if object.closed && matches!(object.kind, Kind::List(_)) {
                return self.wrong("the list cannot be changed");
            }
            if let Kind::List(values) = &mut object.kind {
                let before = values.len();
                let done = change(values);
                self.heap.taken += values.len().saturating_sub(before) * size_of::<Value>();
                return Ok(done);
            }
        }
        if !matches!(this, Value::Object(_)) {
            return self.wrong("this is no list");
        }
        // What only looks like one, or is behind a proxy.
        let mut values = self.items(this)?;
        let done = change(&mut values);
        let length = values.len();
        for (value, at) in values.into_iter().zip(0..) {
            self.set(this, Key::index(at), value, true)?;
        }
        self.set(this, names::LENGTH, Value::Number(length as f64), true)?;
        Ok(done)
    }

    fn flatten(&mut self, values: Vec<Value>, depth: f64, all: &mut Vec<Value>) -> Got<()> {
        self.spend(values.len())?;
        for value in values {
            if depth >= 1.0 && self.is_list(&value) {
                if all.len() > 1_000_000 {
                    return self.fail("RangeError", "the list would be too long");
                }
                // Deeper than this it stays as it is, as one in itself has no end.
                let values = self.items(&value)?;
                self.flatten(values, (depth - 1.0).min(100.0), all)?;
            } else {
                all.push(value);
            }
        }
        Ok(())
    }
}

/// What a script sees where a list has nothing.
fn there(value: Value) -> Value {
    if let Value::Empty = value { Value::Undefined } else { value }
}

fn new_list(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    let target = core::mem::take(&mut engine.target);
    let parent = engine.parent_for(&target, engine.parents.list)?;
    let list = engine.with(parent, Kind::List(Vec::new()));
    match (given, &list) {
        ([Value::Number(length)], Value::Object(object)) => engine.set_length(*object, *length)?,
        _ => _ = engine.change(&list, |values| {
            values.extend_from_slice(given);
            Value::Undefined
        })?,
    }
    Ok(list)
}

fn splice(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let length = match this {
        Value::Object(object) => if let Kind::List(values) = &engine.heap.object(*object).kind { values.len() } else { engine.items(this)?.len() },
        _ => 0,
    };
    let from = engine.place(given.first(), length, if given.is_empty() { length } else { 0 })?;
    let count = if given.len() < 2 { length - from } else { engine.integer(&given[1])?.clamp(0.0, (length - from) as f64) as usize };
    let mut out = Vec::new();
    engine.change(this, |values| {
        out = values.splice(from..from + count, given.iter().skip(2).cloned()).collect();
        Value::Undefined
    })?;
    Ok(engine.list(out))
}

fn slice(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let mut values = engine.items(this)?;
    let (from, to) = (engine.place(given.first(), values.len(), 0)?, engine.place(given.get(1), values.len(), values.len())?);
    values.truncate(to);
    values.drain(..from.min(to));
    Ok(engine.list(values))
}

fn concat(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let mut all = engine.items(this)?;
    for more in given {
        if engine.is_list(more) { all.extend(engine.items(more)?) } else { all.push(more.clone()) }
    }
    engine.spend(all.len() / 16)?;
    Ok(engine.list(all))
}

fn join(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let between = if let Value::Undefined = at(given, 0) { ",".into() } else { engine.text(at(given, 0))? };
    let mut units = Vec::new();
    for (place, value) in engine.items(this)?.into_iter().enumerate() {
        if place > 0 {
            units.extend_from_slice(between.units());
        }
        if !matches!(value, Value::Undefined | Value::Null) {
            // One in itself ends where calls may not go deeper.
            units.extend_from_slice(engine.text(&value)?.units());
        }
        engine.spend(1)?;
        if units.len() > engine.room {
            return engine.fail("RangeError", "the text would be too long");
        }
    }
    Ok(engine.words(units))
}

fn find(engine: &mut Engine, this: &Value, given: &[Value], back: bool, same: fn(&Value, &Value) -> bool) -> Got<Value> {
    let values = engine.items(this)?;
    let is = |(_, value): &(usize, &Value)| same(value, at(given, 0));
    let mut all = values.iter().enumerate();
    let found = if back {
        let upto = given.get(1).map_or(Ok(values.len()), |upto| engine.place(Some(upto), values.len(), values.len()).map(|at| at + 1))?;
        all.take(upto).filter(is).last()
    } else {
        let from = engine.place(given.get(1), values.len(), 0)?;
        all.by_ref().skip(from).find(is)
    };
    engine.spend(values.len() / 16)?;
    Ok(Value::Number(found.map_or(-1.0, |(at, _)| at as f64)))
}
