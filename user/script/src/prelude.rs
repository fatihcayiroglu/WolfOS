//! What the language brings along that calls what scripts give it: that is a script
//! too, so that it goes no deeper into the machine's stack.
use alloc::vec::Vec;

use crate::heap::*;
use crate::own::at;
use crate::run::{Engine, Stop};
use crate::values;

const PRELUDE: &str = include_str!("prelude.js");

impl Engine {
    pub(crate) fn prelude(&mut self) {
        let own = self.object();
        self.give(own, &[
            ("give", 2, |engine, _, given| {
                if let (Value::Object(object), Value::Object(from)) = (at(given, 0), at(given, 1)) {
                    for key in engine.keys(*from) {
                        if let Some(property) = engine.own(*from, key) {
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
            ("tell", 2, |engine, _, given| {
                let what = engine.text(at(given, 0))?.string();
                let told: Vec<crate::run::Data> = given[1..].iter().map(|value| crate::run::Data::Text(engine.described(value))).collect();
                if let Some(host) = &mut engine.host
                    && let Err(why) = host.ask(&what, &told)
                {
                    return Err(Stop::Throw(engine.error("Error", &why)));
                }
                Ok(Value::Undefined)
            }),
        ]);
        let resume = self.with(self.parents.function, Kind::Special(Special::Resume));
        let key = self.names.of("resume");
        self.define(own, key, resume, ALL);
        self.fuel = u64::MAX;
        let made = self.evaluate("prelude", PRELUDE);
        let made = made.and_then(|function| self.call(&function, Value::Undefined, alloc::vec![Value::Object(own)]));
        self.fuel = 0;
        // It is the same every time, so a test sees it.
        debug_assert!(made.is_ok(), "{:?}", made.err().map(|stop| self.why(&stop)));
    }
}
