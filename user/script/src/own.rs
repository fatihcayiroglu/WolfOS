//! What the language brings along: objects, functions, symbols, errors.
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::heap::*;
use crate::names;
use crate::run::{Engine, Got, Stop};
use crate::values;

/// What was given at a place, or `undefined`.
pub fn at(given: &[Value], at: usize) -> &Value {
    given.get(at).unwrap_or(&Value::Undefined)
}

/// Name, how many it takes, and what it does. `get x` is asked for `x`; `@` is for
/// a symbol.
pub type Natives<'l> = &'l [(&'l str, u8, Native)];

const ERRORS: [(&str, Native); 7] = [
    ("Error", |engine, _, given| engine.new_error("Error", given)),
    ("TypeError", |engine, _, given| engine.new_error("TypeError", given)),
    ("RangeError", |engine, _, given| engine.new_error("RangeError", given)),
    ("SyntaxError", |engine, _, given| engine.new_error("SyntaxError", given)),
    ("ReferenceError", |engine, _, given| engine.new_error("ReferenceError", given)),
    ("EvalError", |engine, _, given| engine.new_error("EvalError", given)),
    ("URIError", |engine, _, given| engine.new_error("URIError", given)),
];

impl Engine {
    /// With all that the language has, and room for so many bytes.
    pub fn new(room: usize) -> Self {
        let mut engine = Self::bare(room);
        engine.objects();
        engine.lists();
        engine.texts();
        engine.numbers();
        engine.pairs();
        engine.prelude();
        engine
    }

    fn symbol_named(&mut self, name: &str) -> Key {
        match name {
            "@iterator" => names::ITERATOR,
            "@asyncIterator" => names::ASYNC_ITERATOR,
            "@toPrimitive" => names::TO_PRIMITIVE,
            _ => self.names.of(name),
        }
    }

    pub fn native(&mut self, name: &str, length: u8, run: Native, builds: bool) -> Ref {
        let name = self.names.of(name);
        self.heap.add(Object::new(Some(self.parents.function), Kind::Native { run, name, length, builds }))
    }

    pub fn give(&mut self, object: Ref, all: Natives) {
        for (name, length, run) in all {
            if let Some(asked) = name.strip_prefix("get ") {
                let (function, key) = (self.native(name, 0, *run, false), self.symbol_named(asked));
                self.heap.object_mut(object).properties.set(key, Property { held: Held::Asked(Value::Object(function), Value::Undefined), flags: CHANGE });
            } else {
                let (function, key) = (self.native(name, *length, *run, false), self.symbol_named(name));
                self.define(object, key, Value::Object(function), QUIET);
            }
        }
    }

    /// A class of the language's own, known everywhere.
    pub(crate) fn class(&mut self, name: &str, length: u8, run: Native, prototype: Ref, all: Natives) -> Ref {
        let class = self.native(name, length, run, true);
        self.define(class, names::PROTOTYPE, Value::Object(prototype), 0);
        self.define(prototype, names::CONSTRUCTOR, Value::Object(class), QUIET);
        self.give(class, all);
        self.known(name, Value::Object(class));
        class
    }

    pub(crate) fn known(&mut self, name: &str, value: Value) {
        let key = self.names.of(name);
        self.define(self.global, key, value, QUIET);
    }

    pub(crate) fn tag(&mut self, object: Ref, name: &str) {
        self.define(object, names::TO_STRING_TAG, Value::Text(name.into()), CHANGE);
    }

    fn special(&mut self, object: Ref, name: &str, special: Special) {
        let key = self.names.of(name);
        let function = self.with(self.parents.function, Kind::Special(special));
        self.define(object, key, function, QUIET);
    }

    fn new_error(&mut self, kind: &'static str, given: &[Value]) -> Got<Value> {
        let target = core::mem::take(&mut self.target);
        let parent = self.errors.get(kind).copied().unwrap_or(self.parents.error);
        let parent = self.parent_for(&target, parent)?;
        let error = self.heap.add(Object::new(Some(parent), Kind::Error));
        if !matches!(at(given, 0), Value::Undefined) {
            let message = Value::Text(self.text(at(given, 0))?);
            self.define(error, names::MESSAGE, message, QUIET);
        }
        if let Value::Object(more) = at(given, 1)
            && self.has(*more, names::CAUSE)?
        {
            let cause = self.get(at(given, 1), names::CAUSE)?;
            self.define(error, names::CAUSE, cause, QUIET);
        }
        Ok(Value::Object(error))
    }

    fn objects(&mut self) {
        let parents = self.parents;
        self.known("globalThis", Value::Object(self.global));
        for (name, value) in [("undefined", Value::Undefined), ("NaN", Value::Number(f64::NAN)), ("Infinity", Value::Number(f64::INFINITY))] {
            let key = self.names.of(name);
            self.define(self.global, key, value, 0);
        }
        self.class("Object", 1, new_object, parents.object, &[
            ("keys", 1, |engine, _, given| engine.told_pairs(given, What::Keys)),
            ("values", 1, |engine, _, given| engine.told_pairs(given, What::Values)),
            ("entries", 1, |engine, _, given| engine.told_pairs(given, What::Both)),
            ("assign", 2, assign), ("freeze", 1, |engine, _, given| Ok(engine.close(at(given, 0), true, true))), ("seal", 1, |engine, _, given| Ok(engine.close(at(given, 0), true, false))),
            ("preventExtensions", 1, |engine, _, given| Ok(engine.close(at(given, 0), false, false))),
            ("isFrozen", 1, |engine, _, given| Ok(engine.is_closed(at(given, 0), true, true))), ("isSealed", 1, |engine, _, given| Ok(engine.is_closed(at(given, 0), true, false))),
            ("isExtensible", 1, |engine, _, given| Ok(Value::Bool(matches!(engine.is_closed(at(given, 0), false, false), Value::Bool(false))))),
            ("create", 2, create), ("defineProperty", 3, define_property), ("defineProperties", 2, define_properties),
            ("getOwnPropertyNames", 1, |engine, _, given| engine.own_names(at(given, 0), false)), ("getOwnPropertySymbols", 1, |engine, _, given| engine.own_names(at(given, 0), true)),
            ("getOwnPropertyDescriptor", 2, descriptor), ("getOwnPropertyDescriptors", 1, descriptors),
            ("getPrototypeOf", 1, parent_of), ("setPrototypeOf", 2, |engine, _, given| engine.set_parent(at(given, 0), at(given, 1)).map(|_| at(given, 0).clone())),
            ("is", 2, |_, _, given| Ok(Value::Bool(values::is(at(given, 0), at(given, 1))))), ("fromEntries", 1, from_entries), ("hasOwn", 2, |engine, _, given| has_own(engine, at(given, 0), &given[given.len().min(1)..])),
        ]);
        self.give(parents.object, &[
            ("hasOwnProperty", 1, has_own), ("isPrototypeOf", 1, is_parent), ("propertyIsEnumerable", 1, |engine, this, given| {
                let (object, key) = (engine.to_object(this)?, engine.key(at(given, 0))?);
                Ok(Value::Bool(engine.own(object, key)?.is_some_and(|property| property.flags & SEEN != 0)))
            }),
            ("toString", 0, object_text), ("toLocaleString", 0, |engine, this, _| engine.text(this).map(Value::Text)), ("valueOf", 0, |engine, this, _| engine.to_object(this).map(Value::Object)),
        ]);
        let (get, set) = (self.native("get __proto__", 0, |engine, this, _| parent_of(engine, &Value::Undefined, core::slice::from_ref(this)), false), self.native("set __proto__", 1, |engine, this, given| {
            if matches!(at(given, 0), Value::Object(_) | Value::Null) && matches!(this, Value::Object(_)) {
                engine.set_parent(this, at(given, 0))?;
            }
            Ok(Value::Undefined)
        }, false));
        self.heap.object_mut(parents.object).properties.set(names::PROTO, Property { held: Held::Asked(Value::Object(get), Value::Object(set)), flags: CHANGE });

        let no_code: Native = |engine, _, _| engine.fail("EvalError", "WolfBrowser makes no code from text");
        self.class("Function", 1, no_code, parents.function, &[]);
        self.known("eval", Value::Undefined);
        let eval = self.native("eval", 1, no_code, false);
        self.known("eval", Value::Object(eval));
        self.special(parents.function, "call", Special::Call);
        self.special(parents.function, "apply", Special::Apply);
        self.give(parents.function, &[("bind", 1, bind), ("toString", 0, function_text)]);

        self.class("Symbol", 0, |engine, _, given| {
            if !matches!(core::mem::take(&mut engine.target), Value::Undefined) {
                return engine.wrong("Symbol is no constructor");
            }
            let text = if let Value::Undefined = at(given, 0) { "".into() } else { engine.text(at(given, 0))? };
            Ok(Value::Symbol(engine.names.symbol(text)))
        }, parents.symbol, &[
            ("for", 1, |engine, _, given| {
                let text = engine.text(at(given, 0))?;
                if let Some(key) = engine.shared.get(&text) {
                    return Ok(Value::Symbol(*key));
                }
                let key = engine.names.symbol(text.clone());
                engine.shared.insert(text, key);
                Ok(Value::Symbol(key))
            }),
            ("keyFor", 1, |engine, _, given| Ok(match at(given, 0) {
                Value::Symbol(key) => engine.shared.iter().find(|(_, known)| *known == key).map_or(Value::Undefined, |(text, _)| Value::Text(text.clone())),
                _ => Value::Undefined,
            })),
        ]);
        if let Value::Object(class) = self.heap.object(self.global).properties.get(self.names.known(&"Symbol".into()).unwrap_or(names::EMPTY)).map_or(Value::Undefined, |property| match &property.held {
            Held::Value(value) => value.clone(),
            Held::Asked(..) => Value::Undefined,
        }) {
            for (name, key) in [("iterator", names::ITERATOR), ("asyncIterator", names::ASYNC_ITERATOR), ("hasInstance", names::HAS_INSTANCE), ("toPrimitive", names::TO_PRIMITIVE), ("toStringTag", names::TO_STRING_TAG)] {
                let name = self.names.of(name);
                self.define(class, name, Value::Symbol(key), 0);
            }
        }
        fn symbol_of(engine: &mut Engine, this: &Value) -> Got<Key> {
            match this {
                Value::Symbol(key) => return Ok(*key),
                Value::Object(object) => if let Kind::Boxed(Value::Symbol(key)) = &engine.heap.object(*object).kind {
                    return Ok(*key);
                },
                _ => {}
            }
            engine.wrong("this is no symbol")
        }
        self.give(parents.symbol, &[
            ("toString", 0, |engine, this, _| {
                let key = symbol_of(engine, this)?;
                Ok(engine.told_of(&Value::Symbol(key)).into())
            }),
            ("valueOf", 0, |engine, this, _| symbol_of(engine, this).map(Value::Symbol)),
            ("get description", 0, |engine, this, _| {
                let key = symbol_of(engine, this)?;
                Ok(Value::Text(engine.names.text(key)))
            }),
        ]);
        self.tag(parents.symbol, "Symbol");

        for (kind, run) in ERRORS {
            let parent = if kind == "Error" { parents.error } else { self.heap.add(Object::new(Some(parents.error), Kind::Plain)) };
            let class = self.class(kind, 1, run, parent, &[]);
            self.define(parent, names::NAME, Value::Text(kind.into()), QUIET);
            self.define(parent, names::MESSAGE, Value::Text("".into()), QUIET);
            if kind == "Error" {
                self.define(parent, names::STACK, Value::Text("".into()), QUIET);
                self.give(class, &[("captureStackTrace", 1, |engine, _, given| {
                    if let Value::Object(object) = at(given, 0) {
                        engine.define(*object, names::STACK, "".into(), QUIET);
                    }
                    Ok(Value::Undefined)
                })]);
                self.give(parent, &[("toString", 0, |engine, this, _| {
                    let (name, message) = (engine.get(this, names::NAME)?, engine.get(this, names::MESSAGE)?);
                    let (name, message) = (engine.text(&name)?.string(), engine.text(&message)?.string());
                    Ok(if message.is_empty() { name } else if name.is_empty() { message } else { format!("{name}: {message}") }.into())
                })]);
            } else if let Value::Object(above) = self.heap.object(parents.error).properties.get(names::CONSTRUCTOR).map_or(Value::Undefined, |property| match &property.held {
                Held::Value(value) => value.clone(),
                Held::Asked(..) => Value::Undefined,
            }) {
                self.heap.object_mut(class).parent = Some(above);
            }
            self.errors.insert(kind, parent);
        }

        self.special(parents.generator, "next", Special::Next);
        self.special(parents.generator, "throw", Special::Throw);
        self.special(parents.generator, "return", Special::Return);
        self.give(parents.generator, &[("@iterator", 0, |_, this, _| Ok(this.clone()))]);
        self.tag(parents.generator, "Generator");

        let proxies = self.object();
        self.class("Proxy", 2, |engine, _, given| {
            engine.target = Value::Undefined;
            let (Value::Object(target), Value::Object(handler)) = (at(given, 0), at(given, 1)) else { return engine.wrong("Proxy needs an object and what it does instead") };
            engine.proxies = true;
            let kind = Kind::Proxy { target: *target, handler: *handler, runs: engine.heap.object(*target).can_be_called() };
            let parent = engine.heap.object(*target).parent.unwrap_or(engine.parents.object);
            Ok(engine.with(parent, kind))
        }, proxies, &[]);

        let reflect = self.object();
        self.known("Reflect", Value::Object(reflect));
        self.give(reflect, &[
            ("ownKeys", 1, |engine, _, given| {
                let object = engine.to_object(at(given, 0))?;
                let keys = engine.keys(object)?.into_iter().map(|key| engine.key_value(key)).collect();
                Ok(engine.list(keys))
            }),
            ("has", 2, |engine, _, given| {
                let (object, key) = (engine.to_object(at(given, 0))?, engine.key(at(given, 1))?);
                engine.has(object, key).map(Value::Bool)
            }),
            ("get", 2, |engine, _, given| {
                let (object, key) = (engine.to_object(at(given, 0))?, engine.key(at(given, 1))?);
                engine.get_from(object, key, given.get(2).unwrap_or(at(given, 0)))
            }),
            ("set", 3, |engine, _, given| {
                let (object, key) = (engine.to_object(at(given, 0))?, engine.key(at(given, 1))?);
                let on = if let Value::Object(on) = at(given, 3) { *on } else { object };
                refusal(engine.set_on(object, on, key, at(given, 2).clone(), true))
            }),
            ("deleteProperty", 2, |engine, _, given| {
                let (object, key) = (engine.to_object(at(given, 0))?, engine.key(at(given, 1))?);
                engine.delete(object, key).map(Value::Bool)
            }),
            ("defineProperty", 3, |engine, this, given| refusal(define_property(engine, this, given).map(drop))),
            ("getOwnPropertyDescriptor", 2, descriptor), ("getPrototypeOf", 1, parent_of),
            ("setPrototypeOf", 2, |engine, _, given| refusal(engine.set_parent(at(given, 0), at(given, 1)))),
            ("isExtensible", 1, |engine, _, given| Ok(Value::Bool(matches!(engine.is_closed(at(given, 0), false, false), Value::Bool(false))))),
            ("preventExtensions", 1, |engine, _, given| {
                engine.close(at(given, 0), false, false);
                Ok(Value::Bool(true))
            }),
            ("apply", 3, |engine, _, given| {
                let list = engine.items(at(given, 2))?;
                engine.call(at(given, 0), at(given, 1).clone(), list)
            }),
            ("construct", 2, |engine, _, given| {
                let list = engine.items(at(given, 1))?;
                let (function, target) = (at(given, 0).clone(), given.get(2).unwrap_or(at(given, 0)).clone());
                engine.nested(|engine| engine.build(function, list, target))
            }),
        ]);
        self.tag(reflect, "Reflect");
    }

    fn told_pairs(&mut self, given: &[Value], what: What) -> Got<Value> {
        let object = self.to_object(at(given, 0))?;
        let of = Value::Object(object);
        let mut all = Vec::new();
        for key in self.seen_keys(object)? {
            let name = self.key_value(key);
            all.push(match what {
                What::Keys => name,
                What::Values => self.get(&of, key)?,
                What::Both => {
                    let value = self.get(&of, key)?;
                    self.list(alloc::vec![name, value])
                }
            });
        }
        self.spend(all.len())?;
        Ok(self.list(all))
    }

    /// Let nothing be added, and nothing be taken away, or changed at all.
    fn close(&mut self, value: &Value, keeps: bool, freezes: bool) -> Value {
        if let Value::Object(object) = value {
            let object = self.heap.object_mut(*object);
            object.closed = true;
            object.frozen |= freezes;
            if keeps {
                for property in object.properties.iter_mut() {
                    property.flags &= if freezes && matches!(property.held, Held::Value(_)) { SEEN } else { SEEN | WRITE };
                }
            }
        }
        value.clone()
    }

    fn is_closed(&self, value: &Value, keeps: bool, frozen: bool) -> Value {
        let Value::Object(object) = value else { return Value::Bool(true) };
        let object = self.heap.object(*object);
        let has = matches!(&object.kind, Kind::List(values) if !values.is_empty());
        let mut all = object.properties.iter().map(|(_, property)| property);
        Value::Bool(object.closed && (!keeps || !has || object.frozen) && all.all(|property| (!keeps || property.flags & CHANGE == 0) && (!frozen || property.flags & WRITE == 0 || matches!(property.held, Held::Asked(..)))))
    }

    fn own_names(&mut self, value: &Value, symbols: bool) -> Got<Value> {
        let object = self.to_object(value)?;
        let mut keys: Vec<Key> = self.keys(object)?.into_iter().filter(|key| key.is_symbol() == symbols).collect();
        if !symbols && matches!(self.heap.object(object).kind, Kind::List(_) | Kind::Boxed(Value::Text(_))) {
            keys.push(names::LENGTH);
        }
        let keys = keys.into_iter().map(|key| self.key_value(key)).collect();
        Ok(self.list(keys))
    }

    fn set_parent(&mut self, value: &Value, parent: &Value) -> Got<()> {
        let parent = match parent {
            Value::Object(parent) => Some(*parent),
            Value::Null => None,
            _ => return self.wrong("a prototype is an object or null"),
        };
        let Value::Object(object) = value else { return Ok(()) };
        if self.heap.object(*object).parent == parent {
            return Ok(());
        }
        if self.heap.object(*object).closed {
            return self.wrong("the object is closed");
        }
        let mut above = parent;
        while let Some(at) = above {
            if at == *object {
                return self.wrong("prototypes in a circle");
            }
            above = self.heap.object(at).parent;
        }
        self.heap.object_mut(*object).parent = parent;
        Ok(())
    }
}

/// Whether it went, where a script asks rather than being thrown at.
fn refusal(done: Got<()>) -> Got<Value> {
    match done {
        Ok(()) => Ok(Value::Bool(true)),
        Err(Stop::Throw(_)) => Ok(Value::Bool(false)),
        Err(stop) => Err(stop),
    }
}

fn new_object(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    let target = core::mem::take(&mut engine.target);
    if matches!(at(given, 0), Value::Undefined | Value::Null) {
        let parent = engine.parent_for(&target, engine.parents.object)?;
        return Ok(engine.with(parent, Kind::Plain));
    }
    engine.to_object(at(given, 0)).map(Value::Object)
}

fn assign(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    let object = Value::Object(engine.to_object(at(given, 0))?);
    for from in given.iter().skip(1).filter(|from| !matches!(from, Value::Undefined | Value::Null)) {
        let from = engine.to_object(from)?;
        for key in engine.keys(from)? {
            if engine.own(from, key)?.is_some_and(|property| property.flags & SEEN != 0) {
                let value = engine.get(&Value::Object(from), key)?;
                engine.set(&object, key, value, true)?;
            }
        }
    }
    Ok(object)
}

fn create(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    if !matches!(at(given, 0), Value::Object(_) | Value::Null) {
        return engine.wrong("a prototype is an object or null");
    }
    let object = Value::Object(engine.object());
    engine.set_parent(&object, at(given, 0))?;
    if let Value::Undefined = at(given, 1) {
        return Ok(object);
    }
    define_properties(engine, this, &[object, at(given, 1).clone()])
}

fn define_property(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    if let Value::Object(object) = at(given, 0)
        && let Kind::Proxy { target, .. } = engine.heap.object(*object).kind
    {
        define_property(engine, &Value::Undefined, &[Value::Object(target), at(given, 1).clone(), at(given, 2).clone()])?;
        return Ok(at(given, 0).clone());
    }
    let (Value::Object(object), Value::Object(told)) = (at(given, 0), at(given, 2)) else { return engine.wrong("defineProperty needs an object and what it is") };
    let key = engine.key(at(given, 1))?;
    let had = engine.own(*object, key)?;
    let from = at(given, 2);
    let mut flags = 0;
    for (name, flag) in [(names::WRITABLE, WRITE), (names::ENUMERABLE, SEEN), (names::CONFIGURABLE, CHANGE)] {
        let is = if engine.has(*told, name)? {
            let is = engine.get(from, name)?;
            engine.truth(&is)
        } else {
            had.as_ref().is_some_and(|had| had.flags & flag != 0)
        };
        flags |= if is { flag } else { 0 };
    }
    let asked = engine.has(*told, names::GET)? || engine.has(*told, names::SET)?;
    let held = if asked {
        if engine.has(*told, names::VALUE)? || engine.has(*told, names::WRITABLE)? {
            return engine.wrong("a property has a value or is asked for, not both");
        }
        let (mut get, mut set) = if let Some(Property { held: Held::Asked(get, set), .. }) = &had { (get.clone(), set.clone()) } else { Default::default() };
        for (name, function) in [(names::GET, &mut get), (names::SET, &mut set)] {
            if engine.has(*told, name)? {
                *function = engine.get(from, name)?;
                if !matches!(function, Value::Undefined) && !engine.is_function(function) {
                    return engine.wrong("this is not a function");
                }
            }
        }
        flags &= !WRITE;
        Held::Asked(get, set)
    } else if engine.has(*told, names::VALUE)? {
        Held::Value(engine.get(from, names::VALUE)?)
    } else {
        had.as_ref().map_or(Held::Value(Value::Undefined), |had| had.held.clone())
    };
    match &had {
        None if engine.heap.object(*object).closed => return engine.wrong("nothing can be added to the object"),
        Some(had) if had.flags & CHANGE == 0 => {
            let as_it_is = match (&had.held, &held) {
                (Held::Value(had), Held::Value(held)) => values::is(had, held),
                (Held::Asked(get, set), Held::Asked(new_get, new_set)) => values::same(get, new_get) && values::same(set, new_set),
                _ => false,
            };
            if flags & (CHANGE | SEEN) != had.flags & SEEN || (had.flags & WRITE == 0 && (!as_it_is || flags & WRITE != 0)) {
                let name = engine.shown(key);
                return engine.wrong(format!("{name} cannot be defined again"));
            }
        }
        _ => {}
    }
    match held {
        Held::Value(value) if matches!(engine.heap.object(*object).kind, Kind::List(_)) && key == names::LENGTH => {
            let length = engine.number(&value)?;
            engine.set_length(*object, length)?;
        }
        Held::Value(value) => engine.define(*object, key, value, flags),
        held => engine.heap.object_mut(*object).properties.set(key, Property { held, flags }),
    }
    Ok(at(given, 0).clone())
}

fn define_properties(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let from = engine.to_object(at(given, 1))?;
    for key in engine.keys(from)? {
        if engine.own(from, key)?.is_some_and(|property| property.flags & SEEN != 0) {
            let told = engine.get(at(given, 1), key)?;
            let key = engine.key_value(key);
            define_property(engine, this, &[at(given, 0).clone(), key, told])?;
        }
    }
    Ok(at(given, 0).clone())
}

fn descriptor(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    let (object, key) = (engine.to_object(at(given, 0))?, engine.key(at(given, 1))?);
    let Some(property) = engine.own(object, key)? else { return Ok(Value::Undefined) };
    let told = engine.object();
    match property.held {
        Held::Value(value) => {
            engine.define(told, names::VALUE, value, ALL);
            engine.define(told, names::WRITABLE, Value::Bool(property.flags & WRITE != 0), ALL);
        }
        Held::Asked(get, set) => {
            engine.define(told, names::GET, get, ALL);
            engine.define(told, names::SET, set, ALL);
        }
    }
    engine.define(told, names::ENUMERABLE, Value::Bool(property.flags & SEEN != 0), ALL);
    engine.define(told, names::CONFIGURABLE, Value::Bool(property.flags & CHANGE != 0), ALL);
    Ok(Value::Object(told))
}

fn descriptors(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let object = engine.to_object(at(given, 0))?;
    let all = engine.object();
    for key in engine.keys(object)? {
        let name = engine.key_value(key);
        let told = descriptor(engine, this, &[Value::Object(object), name])?;
        engine.define(all, key, told, ALL);
    }
    Ok(Value::Object(all))
}

fn parent_of(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    let object = engine.to_object(at(given, 0))?;
    if let Kind::Proxy { target, .. } = engine.heap.object(object).kind {
        return parent_of(engine, &Value::Undefined, &[Value::Object(target)]);
    }
    Ok(engine.heap.object(object).parent.map_or(Value::Null, Value::Object))
}

fn from_entries(engine: &mut Engine, _: &Value, given: &[Value]) -> Got<Value> {
    let object = engine.object();
    for pair in engine.all(at(given, 0))? {
        let (key, value) = (engine.get(&pair, Key::index(0))?, engine.get(&pair, Key::index(1))?);
        let key = engine.key(&key)?;
        engine.define(object, key, value, ALL);
    }
    Ok(Value::Object(object))
}

fn has_own(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let (object, key) = (engine.to_object(this)?, engine.key(at(given, 0))?);
    Ok(Value::Bool(engine.own(object, key)?.is_some()))
}

fn is_parent(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let (Value::Object(parent), Value::Object(object)) = (this, at(given, 0)) else { return Ok(Value::Bool(false)) };
    let mut above = engine.heap.object(*object).parent;
    while let Some(at) = above {
        if at == *parent {
            return Ok(Value::Bool(true));
        }
        above = engine.heap.object(at).parent;
    }
    Ok(Value::Bool(false))
}

fn object_text(engine: &mut Engine, this: &Value, _: &[Value]) -> Got<Value> {
    let name: String = match this {
        Value::Undefined | Value::Empty => "Undefined".into(),
        Value::Null => "Null".into(),
        _ => {
            if let tag @ Value::Text(_) = engine.get(this, names::TO_STRING_TAG)? {
                engine.text(&tag)?.string()
            } else {
                let object = engine.to_object(this)?;
                match &engine.heap.object(object).kind {
                    Kind::List(_) => "Array",
                    Kind::Boxed(Value::Text(_)) => "String",
                    Kind::Boxed(Value::Number(_)) => "Number",
                    Kind::Boxed(Value::Bool(_)) => "Boolean",
                    Kind::Error => "Error",
                    Kind::Date(_) => "Date",
                    Kind::Regular(_) => "RegExp",
                    Kind::Function { .. } | Kind::Native { .. } | Kind::Special(_) | Kind::Bound { .. } => "Function",
                    _ => "Object",
                }.into()
            }
        }
    };
    Ok(format!("[object {name}]").into())
}

fn bind(engine: &mut Engine, this: &Value, given: &[Value]) -> Got<Value> {
    let Value::Object(of) = this else { return engine.wrong("this is not a function") };
    if !engine.is_function(this) {
        return engine.wrong("this is not a function");
    }
    let (name, length) = (engine.get(this, names::NAME)?, engine.get(this, names::LENGTH)?);
    let bound = Kind::Bound { of: *of, this: at(given, 0).clone(), given: given.get(1..).unwrap_or(&[]).to_vec() };
    let bound = engine.with(engine.parents.function, bound);
    if let Value::Object(object) = bound {
        let name = if let Value::Text(name) = name { name.string() } else { String::new() };
        engine.define(object, names::NAME, format!("bound {name}").into(), CHANGE);
        let length = engine.number(&length)?;
        engine.define(object, names::LENGTH, Value::Number((length - given.len().saturating_sub(1) as f64).max(0.0)), CHANGE);
    }
    Ok(bound)
}

fn function_text(engine: &mut Engine, this: &Value, _: &[Value]) -> Got<Value> {
    if let Value::Object(object) = this {
        match &engine.heap.object(*object).kind {
            Kind::Function { code, .. } => return Ok(code.source.text.get(code.from..code.to).unwrap_or("").into()),
            Kind::Native { name, .. } => return Ok(format!("function {}() {{ [native code] }}", engine.names.text(*name).string()).into()),
            Kind::Special(_) | Kind::Bound { .. } => return Ok("function () { [native code] }".into()),
            _ => {}
        }
    }
    engine.wrong("this is not a function")
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text.into())
    }
}
