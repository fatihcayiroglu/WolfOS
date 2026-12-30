//! `Map`, `Set`, and their weak ones, which here hold as strongly.
use alloc::vec::Vec;

use crate::heap::*;
use crate::own::at;
use crate::run::{Engine, Got};

fn pairs<'e>(engine: &'e mut Engine, this: &Value) -> Got<&'e mut Pairs> {
    let is = matches!(this, Value::Object(object) if matches!(engine.heap.object(*object).kind, Kind::Map(_) | Kind::Set(_)));
    if let Value::Object(object) = this
        && is
        && let Kind::Map(pairs) | Kind::Set(pairs) = &mut engine.heap.object_mut(*object).kind
    {
        return Ok(pairs);
    }
    engine.wrong("this is neither a Map nor a Set")
}

fn set(engine: &mut Engine, this: &Value, key: &Value, value: &Value) -> Got<()> {
    engine.heap.taken += 120;
    let key = if matches!(key, Value::Number(number) if *number == 0.0) { Value::Number(0.0) } else { key.clone() };
    pairs(engine, this)?.set(key, value.clone());
    Ok(())
}

fn new(engine: &mut Engine, given: &[Value], maps: bool, parent: Ref) -> Got<Value> {
    let target = core::mem::take(&mut engine.target);
    if let Value::Undefined = target {
        return engine.wrong("this needs new");
    }
    let parent = engine.parent_for(&target, parent)?;
    let made = engine.with(parent, if maps { Kind::Map(Pairs::default()) } else { Kind::Set(Pairs::default()) });
    if !matches!(at(given, 0), Value::Undefined | Value::Null) {
        for one in engine.all(at(given, 0))? {
            if maps {
                if !matches!(one, Value::Object(_)) {
                    return engine.wrong("each is to be a list of key and value");
                }
                let (key, value) = (engine.get(&one, Key::index(0))?, engine.get(&one, Key::index(1))?);
                set(engine, &made, &key, &value)?;
            } else {
                set(engine, &made, &one, &one)?;
            }
        }
    }
    Ok(made)
}

fn goes_through(engine: &mut Engine, this: &Value, what: What) -> Got<Value> {
    pairs(engine, this)?;
    let Value::Object(object) = this else { return Ok(Value::Undefined) };
    Ok(engine.with(engine.parents.each, Kind::Each(Each::Pairs(*object, 0, what))))
}

const BOTH: crate::own::Natives = &[
    ("has", 1, |engine, this, given| Ok(Value::Bool(pairs(engine, this)?.get(at(given, 0)).is_some()))),
    ("delete", 1, |engine, this, given| Ok(Value::Bool(pairs(engine, this)?.remove(at(given, 0))))),
];
const ALL_OF: crate::own::Natives = &[
    ("clear", 0, |engine, this, _| {
        pairs(engine, this)?.clear();
        Ok(Value::Undefined)
    }),
    ("get size", 0, |engine, this, _| Ok(Value::Number(pairs(engine, this)?.len() as f64))),
    ("values", 0, |engine, this, _| goes_through(engine, this, What::Values)),
    ("entries", 0, |engine, this, _| goes_through(engine, this, What::Both)),
    ("keys", 0, |engine, this, _| goes_through(engine, this, What::Keys)),
];
const OF_MAP: crate::own::Natives = &[
    ("get", 1, |engine, this, given| Ok(pairs(engine, this)?.get(at(given, 0)).cloned().unwrap_or_default())),
    ("set", 2, |engine, this, given| {
        set(engine, this, at(given, 0), at(given, 1))?;
        Ok(this.clone())
    }),
];
const OF_SET: crate::own::Natives = &[("add", 1, |engine, this, given| {
    set(engine, this, at(given, 0), at(given, 0))?;
    Ok(this.clone())
})];

impl Engine {
    pub(crate) fn pairs(&mut self) {
        let parents = self.parents;
        self.class("Map", 0, |engine, _, given| new(engine, given, true, engine.parents.map), parents.map, &[]);
        self.class("Set", 0, |engine, _, given| new(engine, given, false, engine.parents.set), parents.set, &[]);
        for natives in [BOTH, ALL_OF, OF_MAP, &[("@iterator", 0, |engine, this, _| goes_through(engine, this, What::Both))]] {
            self.give(parents.map, natives);
        }
        for natives in [BOTH, ALL_OF, OF_SET, &[("@iterator", 0, |engine, this, _| goes_through(engine, this, What::Values))]] {
            self.give(parents.set, natives);
        }
        let (map, set) = (self.object(), self.object());
        self.class("WeakMap", 0, |engine, _, given| new(engine, given, true, engine.parents.map), map, &[]);
        self.class("WeakSet", 0, |engine, _, given| new(engine, given, false, engine.parents.set), set, &[]);
        for (object, natives, name) in [(parents.map, OF_MAP, "Map"), (parents.set, OF_SET, "Set"), (map, OF_MAP, "WeakMap"), (set, OF_SET, "WeakSet")] {
            self.give(object, BOTH);
            self.give(object, natives);
            self.tag(object, name);
        }
        let weak = self.object();
        self.class("WeakRef", 1, |engine, _, given| {
            let target = core::mem::take(&mut engine.target);
            let parent = engine.parent_for(&target, engine.parents.object)?;
            Ok(engine.with(parent, Kind::Set({
                let mut pairs = Pairs::default();
                pairs.set(at(given, 0).clone(), Value::Undefined);
                pairs
            })))
        }, weak, &[]);
        self.give(weak, &[("deref", 0, |engine, this, _| Ok(pairs(engine, this)?.list.iter().flatten().map(|(key, _)| key.clone()).collect::<Vec<Value>>().pop().unwrap_or_default()))]);
    }
}
