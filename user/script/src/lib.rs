//! Scripts for WolfBrowser (ADR-0559), without the machine: JavaScript to a
//! tree, to steps, and those run.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod code;
pub mod compile;
pub mod heap;
pub mod lex;
mod lists;
pub mod names;
mod numbers;
pub mod own;
mod pairs;
pub mod parse;
mod prelude;
pub mod regular;
pub mod run;
pub mod text;
mod texts;
pub mod tree;
pub mod values;

use crate::heap::Value;
use crate::run::{Engine, Got, Stop};

impl Engine {
    /// Run a script: what its last statement came to.
    pub fn evaluate(&mut self, name: &str, text: &str) -> Got<Value> {
        match compile::compile(name, text, &mut self.names) {
            Ok(code) => self.run_code(code),
            Err((wrong, line)) => self.fail("SyntaxError", alloc::format!("{} ({name}:{line})", wrong.why)),
        }
    }

    /// What a page is told of why something ended.
    pub fn why(&mut self, stop: &Stop) -> alloc::string::String {
        match stop {
            Stop::Throw(value) => self.described(value),
            Stop::End(why) => (*why).into(),
        }
    }

    /// For the console: a value with what is in it, but never calling a script.
    pub fn described(&mut self, value: &Value) -> alloc::string::String {
        self.described_in(value, 0)
    }

    fn described_in(&mut self, value: &Value, depth: u32) -> alloc::string::String {
        use crate::heap::{Held, Kind};
        use alloc::{string::String, vec::Vec};
        let Value::Object(object) = value else {
            return if let Value::Text(text) = value && depth > 0 { alloc::format!("{:?}", text.string()) } else { self.told_of(value) };
        };
        let it = self.heap.object(*object);
        if matches!(it.kind, Kind::Error) {
            let stack = it.properties.get(names::STACK).map(|property| property.held.clone());
            return if let Some(Held::Value(Value::Text(stack))) = stack { stack.string() } else { self.told_of(value) };
        }
        if it.can_be_called() {
            return "function".into();
        }
        if depth > 2 {
            return "…".into();
        }
        let (list, mut all) = (matches!(it.kind, Kind::List(_)), String::new());
        // A proxy would have to be asked.
        let keys = if matches!(it.kind, Kind::Proxy { .. }) { Vec::new() } else { self.seen_keys(*object).unwrap_or_default() };
        for (at, key) in keys.into_iter().take(30).enumerate() {
            if at > 0 {
                all += ", ";
            }
            if !list {
                all += &self.shown(key);
                all += ": ";
            }
            let held = self.own(*object, key).ok().flatten().map(|property| property.held);
            all += &if let Some(Held::Value(value)) = held { self.described_in(&value, depth + 1) } else { "…".into() };
        }
        if list { alloc::format!("[{all}]") } else { alloc::format!("{{{all}}}") }
    }
}

#[cfg(test)]
mod tests;
