//! What the language brings along that calls what scripts give it: that is a script
//! too, so that it goes no deeper into the machine's stack.
use alloc::vec::Vec;

use crate::heap::*;
use crate::own::at;
use crate::run::{Data, Engine, Got};
use crate::values;

const PRELUDE: &str = include_str!("prelude.js");
const DEEPEST: u32 = 8;

impl Engine {
    pub(crate) fn prelude(&mut self) {
        let own = self.object();
        self.give(own, &[
            ("give", 2, |engine, _, given| {
                if let (Value::Object(object), Value::Object(from)) = (at(given, 0), at(given, 1)) {
                    for key in engine.keys(*from)? {
                        if let Some(property) = engine.own(*from, key)? {
                            let flags = if let Held::Value(_) = property.held { QUIET } else { CHANGE };
                            engine.heap.object_mut(*object).properties.set(key, Property { held: property.held, flags });
                        }
                    }
                }
                Ok(Value::Undefined)
            }),
            ("job", 1, |engine, _, given| {
                engine.jobs.push_back((at(given, 0).clone(), given[1.min(given.len())..].to_vec()));
                Ok(Value::Undefined)
            }),
            ("hooks", 4, |engine, _, given| {
                for (hook, function) in engine.hooks.iter_mut().zip(given) {
                    *hook = function.clone();
                }
                Ok(Value::Undefined)
            }),
            ("replace", 4, |engine, _, given| engine.replace(given)),
            ("isRegular", 1, |engine, _, given| Ok(Value::Bool(engine.is_regular(at(given, 0)).is_some()))),
            ("less", 2, |engine, _, given| {
                let (left, right) = (engine.text(at(given, 0))?, engine.text(at(given, 1))?);
                Ok(Value::Bool(left <= right))
            }),
            ("same", 2, |_, _, given| Ok(Value::Bool(values::same(at(given, 0), at(given, 1))))),
            ("wrong", 1, |engine, _, given| {
                let why = engine.text(at(given, 0))?.string();
                engine.wrong(why)
            }),
            ("ask", 1, |engine, _, given| {
                let what = engine.text(at(given, 0))?.string();
                let told = given[1.min(given.len())..].iter().map(|value| engine.to_data(value)).collect::<Got<Vec<Data>>>()?;
                match engine.host.as_mut().map_or(Ok(Data::None), |host| host.ask(&what, &told)) {
                    Ok(data) => Ok(engine.data(data)),
                    Err(why) => engine.fail("Error", why),
                }
            }),
            ("described", 1, |engine, _, given| Ok(engine.described(at(given, 0)).into())),
            // Parts of the page: what one is for scripts, a new one, and its number.
            ("node", 1, |engine, _, given| Ok(match at(given, 0) {
                Value::Number(part) => engine.nodes.get(&(*part as u32)).map_or(Value::Undefined, |at| Value::Object(*at)),
                _ => Value::Undefined,
            })),
            ("make", 2, |engine, _, given| {
                let (Value::Number(part), Value::Object(parent)) = (at(given, 0), at(given, 1)) else { return engine.wrong("no part of the page") };
                let made = engine.heap.add(Object::new(Some(*parent), Kind::Node(*part as u32)));
                engine.nodes.insert(*part as u32, made);
                // What the part itself takes in the page.
                engine.heap.taken += 1500;
                Ok(Value::Object(made))
            }),
            ("id", 1, |engine, _, given| Ok(match at(given, 0) {
                Value::Object(object) => if let Kind::Node(part) = engine.heap.object(*object).kind { Value::Number(part.into()) } else { Value::Undefined },
                _ => Value::Undefined,
            })),
            // What an attribute says is done at an event.
            ("handler", 2, |engine, _, given| {
                let (name, text) = (engine.text(at(given, 0))?.string(), engine.text(at(given, 1))?.string());
                engine.evaluate(&name, &alloc::format!("(function {name}(event) {{{text}\n}})"))
            }),
        ]);
        let resume = self.with(self.parents.function, Kind::Special(Special::Resume));
        let key = self.names.of("resume");
        self.define(own, key, resume, ALL);
        self.fuel = u64::MAX;
        let made = self.extend("prelude", PRELUDE, own);
        self.kept.push(Value::Object(own));
        self.fuel = 0;
        // It is the same every time, so a test sees it.
        debug_assert!(made.is_ok(), "{:?}", made.err().map(|stop| self.why(&stop)));
    }
    /// Run a script that is a function of what the engine's own scripts may do.
    fn extend(&mut self, name: &str, text: &str, own: Ref) -> Got<Value> {
        let function = self.evaluate(name, text)?;
        self.call(&function, Value::Undefined, alloc::vec![Value::Object(own)])
    }

    /// The same for one the host brings; what it returns is kept as the last of
    /// `kept`.
    pub fn bring(&mut self, name: &str, text: &str) -> Got<()> {
        let Some(Value::Object(own)) = self.kept.first().cloned() else { return Ok(()) };
        let made = self.extend(name, text, own)?;
        self.kept.push(made);
        Ok(())
    }

    /// A value for the host: no objects but lists.
    pub fn to_data(&mut self, value: &Value) -> Got<Data> {
        self.to_data_in(value, 0)
    }

    fn to_data_in(&mut self, value: &Value, depth: u32) -> Got<Data> {
        Ok(match value {
            Value::Undefined | Value::Empty | Value::Null => Data::None,
            Value::Bool(value) => Data::Bool(*value),
            Value::Number(value) => Data::Number(*value),
            Value::Object(_) if depth < DEEPEST && self.is_list(value) => Data::List(self.items(value)?.iter().map(|value| self.to_data_in(value, depth + 1)).collect::<Got<Vec<Data>>>()?),
            value => Data::Text(self.text(value)?.string()),
        })
    }

    pub fn data(&mut self, data: Data) -> Value {
        match data {
            Data::None => Value::Undefined,
            Data::Bool(value) => Value::Bool(value),
            Data::Number(value) => Value::Number(value),
            Data::Text(text) => self.words(text),
            Data::List(all) => {
                let all = all.into_iter().map(|data| self.data(data)).collect();
                self.list(all)
            }
        }
    }
}
