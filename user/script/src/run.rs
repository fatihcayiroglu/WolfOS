//! What runs the steps.
//!
//! A script's calls do not go deeper into the machine's stack: each has a frame in
//! a list. Only what the engine's own functions call does (a getter, a comparison
//! for `sort`), and that no deeper than [`MOST_NESTED`]. Nothing is given back while such a
//! one runs, as they hold values no list knows of.
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::code::{Code, Op};
use crate::heap::*;
use crate::names::{self, Names};
use crate::text::Text;
use crate::tree::Sort;

/// Why something did not end by itself.
#[derive(Clone, Debug)]
pub enum Stop {
    /// A script can catch it.
    Throw(Value),
    /// It cannot catch this: a limit was reached, or the person had enough.
    End(&'static str),
}

pub type Got<T> = Result<T, Stop>;

const MOST_FRAMES: usize = 2500;
pub const MOST_NESTED: usize = 24;
/// So many bytes may be taken before a search is worth it.
const LEAST_TAKEN: usize = 1 << 20;
/// So often the host is asked whether to go on.
const TURN: u32 = 20_000;

/// Who called a generator wants to know what in which way.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wants {
    /// `{value, done}`
    Answer,
    /// `[how it paused, value]`, for the engine's own script.
    Raw,
}

pub struct Frame {
    pub code: Rc<Code>,
    at: usize,
    /// The places, and on them the pile.
    pub values: Vec<Value>,
    pub caught: Rc<[Ref]>,
    pub given: Vec<Value>,
    pub this: Value,
    pub target: Value,
    pub itself: Option<Ref>,
    /// Where errors go, and how high the pile is there.
    tries: Vec<(u32, u32)>,
    pub generator: Option<Ref>,
    wants: Wants,
    /// `new` made `this`, and gets it unless another object is returned.
    builds: bool,
    /// Thrown before it goes on.
    raise: Option<Value>,
}

/// What a call came to.
pub enum Began {
    Value(Value),
    Frame(Box<Frame>),
}

enum Flow {
    Enter(Box<Frame>),
    Leave(Value),
    /// At a `yield`, or an `await`.
    Pause(Value, bool),
}

/// What scripts and the page around them say to each other.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    None,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Data>),
}

/// Who has the page.
pub trait Host {
    fn ask(&mut self, what: &str, given: &[Data]) -> Result<Data, String>;
    /// Asked now and then: whether the script may go on.
    fn goes_on(&mut self) -> bool {
        true
    }
    /// The outermost part that a part of the page is in; 0 is the page itself.
    fn top(&self, _part: u32) -> u32 {
        0
    }
    /// Only these outermost parts, and the page, are still known to scripts.
    fn sweep(&mut self, _tops: &BTreeSet<u32>) {}
}

/// The objects the language is made of.
#[derive(Clone, Copy)]
pub struct Parents {
    pub object: Ref,
    pub function: Ref,
    pub list: Ref,
    pub text: Ref,
    pub number: Ref,
    pub bool: Ref,
    pub symbol: Ref,
    pub error: Ref,
    pub regular: Ref,
    pub date: Ref,
    pub map: Ref,
    pub set: Ref,
    pub each: Ref,
    pub generator: Ref,
}

pub struct Engine {
    pub heap: Heap,
    pub names: Names,
    pub parents: Parents,
    pub global: Ref,
    /// The parents of `TypeError` and the like.
    pub(crate) errors: BTreeMap<&'static str, Ref>,
    frames: Vec<Frame>,
    depth: usize,
    pub(crate) jobs: VecDeque<(Value, Vec<Value>)>,
    /// How many steps are left.
    pub fuel: u64,
    turn: u32,
    /// How many bytes may be kept.
    pub room: usize,
    /// What `new` was used on, for the engine's own constructors.
    pub(crate) target: Value,
    pub host: Option<Box<dyn Host>>,
    templates: BTreeMap<(usize, u32), (Rc<Code>, Ref)>,
    /// What runs async functions, makes async generators, tells of promises that
    /// failed with nobody told, and waits for each of what is not async itself.
    pub(crate) hooks: [Value; 4],
    /// The symbols of `Symbol.for`.
    pub(crate) shared: BTreeMap<Text, Key>,
    pub(crate) seed: u64,
    /// Whether there ever was a `Proxy`.
    pub(crate) proxies: bool,
    /// What parts of the host's page are for scripts, by their numbers there. They
    /// are kept as long as the part is in the page, or a script has it or another in
    /// the same tree.
    pub(crate) nodes: BTreeMap<u32, Ref>,
    /// Values the host keeps.
    pub kept: Vec<Value>,
    /// Minutes the clock on the wall is ahead of UTC.
    pub ahead: i32,
}

impl Engine {
    pub(crate) fn bare(room: usize) -> Self {
        let mut heap = Heap::default();
        let object = heap.add(Object::new(None, Kind::Plain));
        let mut plain = |kind| heap.add(Object::new(Some(object), kind));
        let parents = Parents {
            object, function: plain(Kind::Plain), list: plain(Kind::List(Vec::new())), text: plain(Kind::Boxed(Value::Text("".into()))), number: plain(Kind::Boxed(Value::Number(0.0))),
            bool: plain(Kind::Boxed(Value::Bool(false))), symbol: plain(Kind::Plain), error: plain(Kind::Plain), regular: plain(Kind::Plain), date: plain(Kind::Plain), map: plain(Kind::Plain),
            set: plain(Kind::Plain), each: plain(Kind::Plain), generator: plain(Kind::Plain),
        };
        let global = plain(Kind::Plain);
        Self {
            heap, names: Names::new(), parents, global, errors: BTreeMap::new(), frames: Vec::new(), depth: 0, jobs: VecDeque::new(), fuel: 0, turn: TURN, room, target: Value::Undefined, host: None,
            templates: BTreeMap::new(), hooks: Default::default(), shared: BTreeMap::new(), seed: 0x9e37_79b9_7f4a_7c15, proxies: false, nodes: BTreeMap::new(), kept: Vec::new(), ahead: 0,
        }
    }

    // Making.

    pub fn words(&mut self, text: impl Into<Text>) -> Value {
        let text = text.into();
        self.heap.taken += text.len() * 2 + 16;
        Value::Text(text)
    }

    pub fn list(&mut self, values: Vec<Value>) -> Value {
        self.heap.taken += values.len() * size_of::<Value>();
        Value::Object(self.heap.add(Object::new(Some(self.parents.list), Kind::List(values))))
    }

    pub fn object(&mut self) -> Ref {
        self.heap.add(Object::new(Some(self.parents.object), Kind::Plain))
    }

    pub fn with(&mut self, parent: Ref, kind: Kind) -> Value {
        Value::Object(self.heap.add(Object::new(Some(parent), kind)))
    }

    /// `{value, done}`
    pub fn answer(&mut self, value: Value, done: bool) -> Value {
        let object = self.object();
        self.define(object, names::VALUE, value, ALL);
        self.define(object, names::DONE, Value::Bool(done), ALL);
        Value::Object(object)
    }

    pub fn error(&mut self, kind: &'static str, why: &str) -> Value {
        let parent = self.errors.get(kind).copied().unwrap_or(self.parents.error);
        let error = self.heap.add(Object::new(Some(parent), Kind::Error));
        let why = self.words(why);
        self.define(error, names::MESSAGE, why, QUIET);
        Value::Object(error)
    }

    pub fn fail<T>(&mut self, kind: &'static str, why: impl AsRef<str>) -> Got<T> {
        Err(Stop::Throw(self.error(kind, why.as_ref())))
    }

    pub fn wrong<T>(&mut self, why: impl AsRef<str>) -> Got<T> {
        self.fail("TypeError", why)
    }

    // Properties.

    pub fn define(&mut self, object: Ref, key: Key, value: Value, flags: u8) {
        self.heap.taken += size_of::<(Key, Property)>();
        let object = self.heap.object_mut(object);
        if let (Kind::List(values), Some(at)) = (&mut object.kind, key.as_index()) {
            let at = at as usize;
            if at < values.len() {
                values[at] = value;
                return;
            }
            if at == values.len() {
                return values.push(value);
            }
        }
        object.properties.set(key, Property { held: Held::Value(value), flags });
    }

    /// What an object has itself.
    pub fn own(&mut self, object: Ref, key: Key) -> Got<Option<Property>> {
        let Kind::Proxy { target, .. } = self.heap.object(object).kind else { return Ok(self.own_plain(object, key)) };
        let Some(mut property) = self.own(target, key)? else { return Ok(None) };
        property.held = Held::Value(self.get(&Value::Object(object), key)?);
        Ok(Some(property))
    }

    fn own_plain(&mut self, object: Ref, key: Key) -> Option<Property> {
        let it = self.heap.object(object);
        let plain = |value, flags| Some(Property { held: Held::Value(value), flags });
        match &it.kind {
            Kind::List(values) => {
                let flags = if it.frozen { SEEN } else { ALL };
                if let Some(at) = key.as_index()
                    && let Some(value) = values.get(at as usize)
                {
                    return if let Value::Empty = value { None } else { plain(value.clone(), flags) };
                }
                if key == names::LENGTH {
                    return plain(Value::Number(values.len() as f64), if it.frozen { 0 } else { WRITE });
                }
            }
            Kind::Boxed(Value::Text(text)) => {
                if let Some(unit) = key.as_index().and_then(|at| text.units().get(at as usize)) {
                    return plain(Value::Text([*unit][..].into()), SEEN);
                }
                if key == names::LENGTH {
                    return plain(Value::Number(text.len() as f64), 0);
                }
            }
            Kind::Function { code, .. } if it.properties.get(key).is_none() => match key {
                names::NAME => return plain(Value::Text(code.name.clone()), CHANGE),
                names::LENGTH => return plain(Value::Number(code.length.into()), CHANGE),
                names::PROTOTYPE if code.generates || matches!(code.sort, Sort::Plain) && !code.waits => {
                    let generates = code.generates;
                    let prototype = self.object();
                    if generates {
                        self.heap.object_mut(prototype).parent = Some(self.parents.generator);
                    } else {
                        self.define(prototype, names::CONSTRUCTOR, Value::Object(object), QUIET);
                    }
                    self.define(object, key, Value::Object(prototype), WRITE);
                }
                _ => return None,
            },
            Kind::Native { name, length, .. } if it.properties.get(key).is_none() => match key {
                names::NAME => return plain(Value::Text(self.names.text(*name)), CHANGE),
                names::LENGTH => return plain(Value::Number((*length).into()), CHANGE),
                _ => return None,
            },
            _ => {}
        }
        self.heap.object(object).properties.get(key).cloned()
    }

    /// The parent of what is no object, for its properties.
    fn parent_of(&self, value: &Value) -> Option<Ref> {
        Some(match value {
            Value::Object(object) => *object,
            Value::Text(_) => self.parents.text,
            Value::Number(_) => self.parents.number,
            Value::Bool(_) => self.parents.bool,
            Value::Symbol(_) => self.parents.symbol,
            Value::Undefined | Value::Null | Value::Empty => return None,
        })
    }

    pub fn shown(&self, key: Key) -> String {
        let text = self.names.text(key).string();
        text.split_once('#').filter(|_| self.names.is_private(key)).map(|(_, name)| format!("#{name}")).unwrap_or(text)
    }

    pub fn get(&mut self, of: &Value, key: Key) -> Got<Value> {
        if let Value::Text(text) = of {
            if key == names::LENGTH {
                return Ok(Value::Number(text.len() as f64));
            }
            if let Some(at) = key.as_index() {
                return Ok(text.units().get(at as usize).map_or(Value::Undefined, |unit| Value::Text([*unit][..].into())));
            }
        }
        let Some(from) = self.parent_of(of) else {
            let (name, what) = (self.shown(key), if matches!(of, Value::Null) { "null" } else { "undefined" });
            return self.wrong(format!("cannot read {name} of {what}"));
        };
        self.get_from(from, key, of)
    }

    pub fn get_from(&mut self, from: Ref, key: Key, this: &Value) -> Got<Value> {
        let mut at = Some(from);
        while let Some(object) = at {
            if let Kind::Proxy { target, .. } = self.heap.object(object).kind {
                return match self.trap(object, names::GET)? {
                    Some((trap, handler)) => {
                        let key = self.key_value(key);
                        self.call(&trap, handler, alloc::vec![Value::Object(target), key, this.clone()])
                    }
                    None => self.get_from(target, key, this),
                };
            }
            match self.own_plain(object, key).map(|property| property.held) {
                Some(Held::Value(value)) => return Ok(value),
                Some(Held::Asked(Value::Undefined, _)) => return Ok(Value::Undefined),
                Some(Held::Asked(get, _)) => return self.call(&get, this.clone(), Vec::new()),
                None => at = self.heap.object(object).parent,
            }
        }
        Ok(Value::Undefined)
    }

    pub fn has(&mut self, object: Ref, key: Key) -> Got<bool> {
        let mut at = Some(object);
        while let Some(object) = at {
            if let Kind::Proxy { target, .. } = self.heap.object(object).kind {
                return match self.trap(object, names::HAS)? {
                    Some((trap, handler)) => {
                        let key = self.key_value(key);
                        self.call(&trap, handler, alloc::vec![Value::Object(target), key]).map(|has| self.truth(&has))
                    }
                    None => self.has(target, key),
                };
            }
            if self.own_plain(object, key).is_some() {
                return Ok(true);
            }
            at = self.heap.object(object).parent;
        }
        Ok(false)
    }

    /// What a proxy does instead of its target, if it says so.
    fn trap(&mut self, proxy: Ref, name: Key) -> Got<Option<(Value, Value)>> {
        let Kind::Proxy { handler, .. } = self.heap.object(proxy).kind else { return Ok(None) };
        let trap = self.get(&Value::Object(handler), name)?;
        Ok(if let Value::Undefined | Value::Null = trap { None } else { Some((trap, Value::Object(handler))) })
    }

    fn refused(&mut self, strict: bool, key: Key, why: &str) -> Got<()> {
        if !strict {
            return Ok(());
        }
        let name = self.shown(key);
        self.wrong(format!("{name} {why}"))
    }

    pub fn set(&mut self, of: &Value, key: Key, value: Value, strict: bool) -> Got<()> {
        let Value::Object(object) = of else {
            let Some(_) = self.parent_of(of) else {
                let (name, what) = (self.shown(key), if matches!(of, Value::Null) { "null" } else { "undefined" });
                return self.wrong(format!("cannot set {name} of {what}"));
            };
            return self.refused(strict, key, "cannot be set here");
        };
        self.set_on(*object, *object, key, value, strict)
    }

    /// Set what `start` and its parents know as `key`, on `object`.
    pub fn set_on(&mut self, start: Ref, object: Ref, key: Key, value: Value, strict: bool) -> Got<()> {
        if start == object {
            let it = self.heap.object_mut(object);
            if let Kind::List(values) = &mut it.kind {
                if let Some(at) = key.as_index() {
                    let at = at as usize;
                    if it.frozen || (it.closed && at >= values.len()) {
                        return self.refused(strict, key, "cannot be changed");
                    }
                    if at < values.len() {
                        values[at] = value;
                        return Ok(());
                    }
                    let more = at + 1 - values.len();
                    if more > 5_000_000 {
                        return self.fail("RangeError", "the list would be too long");
                    }
                    values.resize(at, Value::Empty);
                    values.push(value);
                    self.heap.taken += more * size_of::<Value>();
                    return self.is_room();
                }
                if key == names::LENGTH {
                    let length = self.number(&value)?;
                    return self.set_length(object, length);
                }
            }
            if let Some(Property { held: Held::Value(had), flags }) = self.heap.object_mut(object).properties.get_mut(key)
                && *flags & WRITE != 0
            {
                *had = value;
                return Ok(());
            }
        }
        let mut at = Some(start);
        while let Some(place) = at {
            if let Kind::Proxy { target, .. } = self.heap.object(place).kind {
                return match self.trap(place, names::SET)? {
                    Some((trap, handler)) => {
                        let name = self.key_value(key);
                        let done = self.call(&trap, handler, alloc::vec![Value::Object(target), name, value, Value::Object(object)])?;
                        if self.truth(&done) { Ok(()) } else { self.refused(strict, key, "was not taken") }
                    }
                    None => self.set_on(target, if object == place { target } else { object }, key, value, strict),
                };
            }
            match self.own_plain(place, key) {
                Some(Property { held: Held::Asked(_, Value::Undefined), .. }) => return self.refused(strict, key, "can only be read"),
                Some(Property { held: Held::Asked(_, set), .. }) => return self.call(&set, Value::Object(object), alloc::vec![value]).map(drop),
                Some(Property { flags, .. }) if flags & WRITE == 0 => return self.refused(strict, key, "cannot be changed"),
                Some(_) => break,
                None => at = self.heap.object(place).parent,
            }
        }
        if let Kind::Proxy { target, .. } = self.heap.object(object).kind {
            return self.set_on(target, target, key, value, strict);
        }
        let it = self.heap.object_mut(object);
        if let Some(had) = it.properties.get_mut(key) {
            had.held = Held::Value(value);
            return Ok(());
        }
        if it.closed {
            return self.refused(strict, key, "cannot be added");
        }
        let flags = if self.names.is_private(key) { QUIET } else { ALL };
        self.define(object, key, value, flags);
        Ok(())
    }

    pub fn set_length(&mut self, object: Ref, length: f64) -> Got<()> {
        if !(0.0..=5_000_000.0).contains(&length) || length != libm::trunc(length) {
            return self.fail("RangeError", "no length for a list");
        }
        let it = self.heap.object_mut(object);
        if it.frozen {
            return self.wrong("length cannot be changed");
        }
        if let Kind::List(values) = &mut it.kind {
            let more = (length as usize).saturating_sub(values.len());
            values.resize(length as usize, Value::Empty);
            self.heap.taken += more * size_of::<Value>();
        }
        self.is_room()
    }

    /// Whether it went.
    pub fn delete(&mut self, object: Ref, key: Key) -> Got<bool> {
        if let Kind::Proxy { target, .. } = self.heap.object(object).kind {
            return match self.trap(object, names::DELETE)? {
                Some((trap, handler)) => {
                    let key = self.key_value(key);
                    self.call(&trap, handler, alloc::vec![Value::Object(target), key]).map(|gone| self.truth(&gone))
                }
                None => self.delete(target, key),
            };
        }
        Ok(match self.own_plain(object, key) {
            None => true,
            Some(property) if property.flags & CHANGE == 0 => false,
            Some(_) => {
                let it = self.heap.object_mut(object);
                match (&mut it.kind, key.as_index()) {
                    (Kind::List(values), Some(at)) if (at as usize) < values.len() => values[at as usize] = Value::Empty,
                    _ => it.properties.remove(key),
                }
                true
            }
        })
    }

    /// All keys of its own, whole numbers first; no private ones.
    pub fn keys(&mut self, object: Ref) -> Got<Vec<Key>> {
        if let Kind::Proxy { target, .. } = self.heap.object(object).kind {
            return match self.trap(object, names::OWN_KEYS)? {
                Some((trap, handler)) => {
                    let keys = self.call(&trap, handler, alloc::vec![Value::Object(target)])?;
                    self.items(&keys)?.iter().map(|key| self.key(key)).collect()
                }
                None => self.keys(target),
            };
        }
        Ok(self.keys_plain(object))
    }

    fn keys_plain(&self, object: Ref) -> Vec<Key> {
        let it = self.heap.object(object);
        let mut keys: Vec<Key> = match &it.kind {
            Kind::List(values) => (0..).zip(values).filter(|(_, value)| !matches!(value, Value::Empty)).map(|(at, _)| Key::index(at)).collect(),
            Kind::Boxed(Value::Text(text)) => (0..text.len() as u32).map(Key::index).collect(),
            _ => Vec::new(),
        };
        let first = keys.len();
        keys.extend(it.properties.iter().map(|(key, _)| key).filter(|key| key.as_index().is_some()));
        keys[first..].sort();
        keys.extend(it.properties.iter().map(|(key, _)| key).filter(|key| key.as_index().is_none() && !key.is_symbol() && !self.names.is_private(*key)));
        keys.extend(it.properties.iter().map(|(key, _)| key).filter(|key| key.is_symbol()));
        keys
    }

    /// Those that `Object.keys` tells of.
    pub fn seen_keys(&mut self, object: Ref) -> Got<Vec<Key>> {
        let mut seen = self.keys(object)?;
        seen.retain(|key| !key.is_symbol());
        if let Kind::Proxy { target, .. } = self.heap.object(object).kind {
            let mut kept = Vec::new();
            for key in seen {
                if self.own(target, key)?.is_some_and(|property| property.flags & SEEN != 0) {
                    kept.push(key);
                }
            }
            return Ok(kept);
        }
        seen.retain(|key| self.own_plain(object, *key).is_some_and(|property| property.flags & SEEN != 0));
        Ok(seen)
    }

    pub fn is_function(&self, value: &Value) -> bool {
        matches!(value, Value::Object(object) if self.heap.object(*object).can_be_called())
    }

    // Calling.

    /// Call `function` and wait for what it returns.
    pub fn call(&mut self, function: &Value, this: Value, given: Vec<Value>) -> Got<Value> {
        self.nested(|engine| engine.begin(function.clone(), this, given))
    }

    pub fn construct(&mut self, function: &Value, given: Vec<Value>) -> Got<Value> {
        self.nested(|engine| engine.build(function.clone(), given, function.clone()))
    }

    pub(crate) fn nested(&mut self, begin: impl FnOnce(&mut Self) -> Got<Began>) -> Got<Value> {
        if self.depth >= MOST_NESTED {
            return self.fail("RangeError", "too much recursion");
        }
        self.depth += 1;
        let done = match begin(self) {
            Ok(Began::Value(value)) => Ok(value),
            Ok(Began::Frame(frame)) => self.run(*frame),
            Err(stop) => Err(stop),
        };
        self.depth -= 1;
        done
    }

    fn frame(&self, code: Rc<Code>, caught: Rc<[Ref]>, itself: Option<Ref>, this: Value, given: Vec<Value>, target: Value) -> Box<Frame> {
        let mut values = Vec::with_capacity(code.places as usize + 8);
        values.resize(code.places as usize, Value::Undefined);
        Box::new(Frame { code, at: 0, values, caught, given, this, target, itself, tries: Vec::new(), generator: None, wants: Wants::Answer, builds: false, raise: None })
    }

    pub(crate) fn begin(&mut self, mut function: Value, mut this: Value, mut given: Vec<Value>) -> Got<Began> {
        loop {
            let Value::Object(object) = function else { return self.wrong("this is not a function") };
            match &self.heap.object(object).kind {
                Kind::Function { code, caught, .. } => {
                    let (code, caught) = (code.clone(), caught.clone());
                    if matches!(code.sort, Sort::Constructor | Sort::Derived) {
                        let name = code.name.string();
                        return self.wrong(format!("class {name} needs new"));
                    }
                    if !code.strict && matches!(this, Value::Undefined | Value::Null) {
                        this = Value::Object(self.global);
                    }
                    let (waits, generates) = (code.waits, code.generates);
                    let frame = self.frame(code, caught, Some(object), this, given, Value::Undefined);
                    if !waits && !generates {
                        return Ok(Began::Frame(frame));
                    }
                    let parent = if waits { Value::Undefined } else { self.get(&function, names::PROTOTYPE)? };
                    let parent = if let Value::Object(parent) = parent { parent } else { self.parents.generator };
                    self.heap.taken += frame.values.len() * size_of::<Value>() + size_of::<Frame>();
                    let made = self.with(parent, Kind::Generator(Generator::Waiting(frame)));
                    if !waits {
                        return Ok(Began::Value(made));
                    }
                    function = self.hooks[usize::from(generates)].clone();
                    this = Value::Undefined;
                    given = alloc::vec![made];
                }
                Kind::Native { run, .. } => {
                    let run = *run;
                    self.target = Value::Undefined;
                    return run(self, &this, &given).map(Began::Value);
                }
                Kind::Special(special) => match special {
                    Special::Call | Special::Apply => {
                        let apply = *special == Special::Apply;
                        function = this;
                        this = if given.is_empty() { Value::Undefined } else { given.remove(0) };
                        if apply {
                            given = match given.into_iter().next() {
                                None | Some(Value::Undefined | Value::Null) => Vec::new(),
                                Some(all) => self.items(&all)?,
                            };
                        }
                    }
                    Special::Next | Special::Throw | Special::Return => {
                        let special = *special;
                        return self.resume(&this, special, given.into_iter().next().unwrap_or_default(), Wants::Answer);
                    }
                    Special::Resume => {
                        let mut given = given.into_iter();
                        let mut next = || given.next().unwrap_or_default();
                        let (generator, throws, value) = (next(), next(), next());
                        let how = if self.truth(&throws) { Special::Throw } else { Special::Next };
                        return self.resume(&generator, how, value, Wants::Raw);
                    }
                },
                Kind::Proxy { target, .. } => {
                    let target = Value::Object(*target);
                    match self.trap(object, names::APPLY)? {
                        Some((trap, handler)) => {
                            let list = self.list(given);
                            given = alloc::vec![target, this, list];
                            (function, this) = (trap, handler);
                        }
                        None => function = target,
                    }
                }
                Kind::Bound { of, this: own, given: first } => {
                    given.splice(0..0, first.iter().cloned());
                    this = own.clone();
                    function = Value::Object(*of);
                }
                _ => return self.wrong("this is not a function"),
            }
        }
    }

    /// What `new function(...given)` does, for `target`.
    pub(crate) fn build(&mut self, function: Value, mut given: Vec<Value>, target: Value) -> Got<Began> {
        let Value::Object(object) = function else { return self.wrong("this is no constructor") };
        match &self.heap.object(object).kind {
            Kind::Function { code, caught, .. } if !code.waits && !code.generates && !matches!(code.sort, Sort::Arrow | Sort::Method) => {
                let (code, caught) = (code.clone(), caught.clone());
                if code.sort == Sort::Derived {
                    return Ok(Began::Frame(self.frame(code, caught, Some(object), Value::Empty, given, target)));
                }
                let parent = self.parent_for(&target, self.parents.object)?;
                let this = self.with(parent, Kind::Plain);
                let mut frame = self.frame(code, caught, Some(object), this, given, target);
                frame.builds = true;
                Ok(Began::Frame(frame))
            }
            Kind::Native { run, builds: true, .. } => {
                let run = *run;
                self.target = target;
                let made = run(self, &Value::Undefined, &given);
                self.target = Value::Undefined;
                made.map(Began::Value)
            }
            Kind::Proxy { target: of, .. } => {
                let of = Value::Object(*of);
                match self.trap(object, names::CONSTRUCT)? {
                    Some((trap, handler)) => {
                        let list = self.list(given);
                        self.begin(trap, handler, alloc::vec![of, list, target])
                    }
                    None => self.build(of, given, target),
                }
            }
            Kind::Bound { of, given: first, .. } => {
                given.splice(0..0, first.iter().cloned());
                let of = Value::Object(*of);
                let target = if matches!(target, Value::Object(target) if target == object) { of.clone() } else { target };
                self.build(of, given, target)
            }
            _ => self.wrong("this is no constructor"),
        }
    }

    /// The parent of what `new` makes for `target`.
    pub fn parent_for(&mut self, target: &Value, or: Ref) -> Got<Ref> {
        if let Value::Object(_) = target
            && let Value::Object(parent) = self.get(target, names::PROTOTYPE)?
        {
            return Ok(parent);
        }
        Ok(or)
    }

    fn resume(&mut self, generator: &Value, how: Special, value: Value, wants: Wants) -> Got<Began> {
        let state = match generator {
            Value::Object(object) => match &mut self.heap.object_mut(*object).kind {
                Kind::Generator(state) => core::mem::replace(state, Generator::Running),
                _ => return self.wrong("this is no generator"),
            },
            _ => return self.wrong("this is no generator"),
        };
        let Value::Object(object) = *generator else { return self.wrong("this is no generator") };
        match state {
            Generator::Running => self.wrong("the generator is running"),
            Generator::Waiting(mut frame) if how != Special::Return && (how != Special::Throw || frame.at > 0) => {
                if how == Special::Throw {
                    frame.raise = Some(value);
                } else if frame.at > 0 {
                    frame.values.push(value);
                }
                frame.generator = Some(object);
                frame.wants = wants;
                Ok(Began::Frame(frame))
            }
            _ => {
                self.heap.object_mut(object).kind = Kind::Generator(Generator::Over);
                match how {
                    Special::Throw => Err(Stop::Throw(value)),
                    Special::Return => Ok(Began::Value(self.answer(value, true))),
                    _ => Ok(Began::Value(self.answer(Value::Undefined, true))),
                }
            }
        }
    }

    /// Run a script's own steps.
    pub(crate) fn run_code(&mut self, code: Rc<Code>) -> Got<Value> {
        let this = Value::Object(self.global);
        self.nested(|engine| Ok(Began::Frame(engine.frame(code, Rc::new([]), None, this, Vec::new(), Value::Undefined))))
    }

    /// What is left to do once a script ended: what promises lead to.
    pub fn settle(&mut self) -> Got<()> {
        while let Some((function, given)) = self.jobs.pop_front() {
            self.call(&function, Value::Undefined, given)?;
        }
        let told = self.hooks[2].clone();
        self.call(&told, Value::Undefined, Vec::new()).map(drop)
    }

    // Running.

    fn run(&mut self, mut frame: Frame) -> Got<Value> {
        let base = self.frames.len();
        loop {
            let flow = match self.steps(&mut frame) {
                Ok(flow) => flow,
                Err(Stop::Throw(value)) => {
                    self.note(&value, &frame);
                    loop {
                        if let Some((to, height)) = frame.tries.pop() {
                            frame.values.truncate(height as usize);
                            frame.values.push(value);
                            frame.at = to as usize;
                            break;
                        }
                        self.is_over(&frame);
                        if self.frames.len() == base {
                            return Err(Stop::Throw(value));
                        }
                        let Some(next) = self.frames.pop() else { return Err(Stop::Throw(value)) };
                        frame = next;
                    }
                    continue;
                }
                Err(stop) => {
                    self.is_over(&frame);
                    while self.frames.len() > base {
                        if let Some(frame) = self.frames.pop() {
                            self.is_over(&frame);
                        }
                    }
                    return Err(stop);
                }
            };
            let value = match flow {
                Flow::Enter(next) => {
                    if self.frames.len() >= MOST_FRAMES {
                        frame.raise = Some(self.error("RangeError", "too much recursion"));
                    } else {
                        self.frames.push(core::mem::replace(&mut frame, *next));
                    }
                    continue;
                }
                Flow::Leave(value) => {
                    if frame.generator.is_some() {
                        self.is_over(&frame);
                        self.told(value, 1, frame.wants)
                    } else if frame.builds && !matches!(value, Value::Object(_)) {
                        frame.this.clone()
                    } else {
                        value
                    }
                }
                Flow::Pause(value, waits) => {
                    let wants = frame.wants;
                    let next = if self.frames.len() == base { None } else { self.frames.pop() };
                    let returns = next.is_none();
                    let paused = match next {
                        Some(next) => core::mem::replace(&mut frame, next),
                        None => {
                            let empty = self.frame(frame.code.clone(), Rc::new([]), None, Value::Undefined, Vec::new(), Value::Undefined);
                            core::mem::replace(&mut frame, *empty)
                        }
                    };
                    self.heap.taken += paused.values.len() * size_of::<Value>();
                    if let Some(generator) = paused.generator {
                        self.heap.object_mut(generator).kind = Kind::Generator(Generator::Waiting(Box::new(paused)));
                    }
                    let value = self.told(value, if waits { 2 } else { 0 }, wants);
                    if returns {
                        return Ok(value);
                    }
                    frame.values.push(value);
                    continue;
                }
            };
            if self.frames.len() == base {
                return Ok(value);
            }
            let Some(next) = self.frames.pop() else { return Ok(value) };
            frame = next;
            frame.values.push(value);
        }
    }

    fn is_over(&mut self, frame: &Frame) {
        if let Some(generator) = frame.generator {
            self.heap.object_mut(generator).kind = Kind::Generator(Generator::Over);
        }
    }

    fn told(&mut self, value: Value, how: u8, wants: Wants) -> Value {
        match wants {
            Wants::Answer => self.answer(value, how == 1),
            Wants::Raw => self.list(alloc::vec![Value::Number(how.into()), value]),
        }
    }

    /// Say in an error where it was thrown.
    fn note(&mut self, value: &Value, frame: &Frame) {
        let Value::Object(object) = value else { return };
        let it = self.heap.object(*object);
        if !matches!(it.kind, Kind::Error) || it.properties.get(names::STACK).is_some() {
            return;
        }
        let mut text = self.told_of(value);
        for frame in core::iter::once(frame).chain(self.frames.iter().rev()).take(12) {
            let name = frame.code.name.string();
            let name = if name.is_empty() { "the script" } else { &name };
            text += &format!("\n    at {name} ({}:{})", frame.code.source.name, frame.code.line(frame.at.saturating_sub(1)));
        }
        let text = self.words(text);
        self.define(*object, names::STACK, text, QUIET);
    }

    /// A value in words, without running anything of the script.
    pub fn told_of(&mut self, value: &Value) -> String {
        match value {
            Value::Object(object) if matches!(self.heap.object(*object).kind, Kind::Error) => {
                let mut find = |key| {
                    let mut at = Some(*object);
                    while let Some(object) = at {
                        if let Some(Property { held: Held::Value(Value::Text(text)), .. }) = self.own_plain(object, key) {
                            return text.string();
                        }
                        at = self.heap.object(object).parent;
                    }
                    String::new()
                };
                let (name, message) = (find(names::NAME), find(names::MESSAGE));
                if message.is_empty() { name } else { format!("{name}: {message}") }
            }
            Value::Object(object) if self.heap.object(*object).can_be_called() => "a function".into(),
            Value::Object(object) => match &self.heap.object(*object).kind {
                Kind::List(values) => format!("a list of {}", values.len()),
                _ => "an object".into(),
            },
            Value::Symbol(key) => format!("Symbol({})", self.names.text(*key).string()),
            value => self.text(value).map(|text| text.string()).unwrap_or_default(),
        }
    }

    /// Whether there is still room, without looking for what can be given back.
    pub fn is_room(&self) -> Got<()> {
        if self.heap.kept + self.heap.taken + self.names.size > self.room * 2 { Err(Stop::End("the script wants too much memory")) } else { Ok(()) }
    }

    /// At calls and at the end of each turn of a loop, with all that is still needed
    /// on the pile.
    fn rest(&mut self, frame: &Frame) -> Got<()> {
        self.turn -= 1;
        if self.turn == 0 {
            self.turn = TURN;
            if self.host.as_mut().is_some_and(|host| !host.goes_on()) {
                return Err(Stop::End("the script was stopped"));
            }
        }
        if self.heap.taken < LEAST_TAKEN.max(self.heap.kept / 2) {
            return Ok(());
        }
        if self.depth > 1 {
            return self.is_room();
        }
        self.search(Some(frame));
        if self.heap.kept + self.names.size > self.room { Err(Stop::End("the script wants too much memory")) } else { Ok(()) }
    }

    /// Give back what nothing leads to.
    pub fn search(&mut self, frame: Option<&Frame>) {
        let Self { heap, parents, global, errors, frames, jobs, target, templates, hooks, kept, nodes, host, .. } = self;
        let top = |part: u32| host.as_ref().map_or(0, |host| host.top(part));
        let roots = |marks: &mut Marks| {
            let Parents { object, function, list, text, number, bool, symbol, error, regular, date, map, set, each, generator } = *parents;
            [object, function, list, text, number, bool, symbol, error, regular, date, map, set, each, generator, *global].into_iter().for_each(|at| marks.one(at));
            errors.values().chain(templates.values().map(|(_, list)| list)).for_each(|at| marks.one(*at));
            frames.iter().chain(frame).for_each(|frame| marks.frame(frame));
            hooks.iter().chain([&*target]).chain(&*kept).for_each(|value| marks.value(value));
            for (function, given) in jobs {
                marks.value(function);
                marks.values(given);
            }
        };
        let mut tops = BTreeSet::new();
        heap.search(roots, |marks| {
            tops = nodes.iter().filter(|(_, at)| marks.has(**at)).map(|(part, _)| top(*part)).chain([0]).collect();
            nodes.iter().filter(|(part, at)| !marks.has(**at) && tops.contains(&top(**part))).map(|(_, at)| *at).collect()
        });
        nodes.retain(|_, at| heap.is_there(*at));
        if let Some(host) = host {
            host.sweep(&tops);
        }
    }

    fn unreached<T>(&mut self, key: Option<Key>) -> Got<T> {
        let name = key.map_or_else(|| "this".into(), |key| self.shown(key));
        let why = if name == "this" { "this is not there before super()".into() } else { format!("{name} is not there yet") };
        self.fail("ReferenceError", why)
    }

    /// Whether what goes through `each` is one of the engine's own.
    fn is_quick(&self, each: &Value) -> bool {
        matches!(each, Value::Object(object) if matches!(self.heap.object(*object).kind, Kind::Each(_)))
    }

    /// `[each next]` for all in `all`.
    pub fn each(&mut self, all: &Value, waits: bool) -> Got<(Value, Value)> {
        let mut begin = Value::Undefined;
        if waits {
            begin = self.get(all, names::ASYNC_ITERATOR)?;
            if matches!(begin, Value::Undefined | Value::Null) {
                let hook = self.hooks[3].clone();
                let each = self.call(&hook, Value::Undefined, alloc::vec![all.clone()])?;
                let next = self.get(&each, names::NEXT)?;
                return Ok((each, next));
            }
        }
        if matches!(begin, Value::Undefined | Value::Null) {
            begin = if self.parent_of(all).is_some() { self.get(all, names::ITERATOR)? } else { Value::Undefined };
        }
        if !self.is_function(&begin) {
            let what = self.told_of(all);
            return self.wrong(format!("{} cannot be gone through", what.chars().take(40).collect::<String>()));
        }
        let each = self.call(&begin, all.clone(), Vec::new())?;
        if self.is_quick(&each) {
            return Ok((each, Value::Empty));
        }
        let next = self.get(&each, names::NEXT)?;
        Ok((each, next))
    }

    /// The next of one of the engine's own.
    pub fn advance(&mut self, each: &Value) -> Option<Value> {
        let Value::Object(object) = each else { return None };
        let Kind::Each(each) = &mut self.heap.object_mut(*object).kind else { return None };
        match each {
            Each::Fixed(values, at) => {
                *at += 1;
                values.get(*at - 1).cloned()
            }
            Each::Text(text, at) => {
                let units = text.units().get(*at..).filter(|units| !units.is_empty())?;
                let pair = units.len() > 1 && (0xd800..0xdc00).contains(&units[0]) && (0xdc00..0xe000).contains(&units[1]);
                let one: Text = units[..if pair { 2 } else { 1 }].into();
                *at += one.len();
                Some(self.words(one))
            }
            Each::List(list, at, what) => {
                let (list, now, what) = (*list, *at, *what);
                *at += 1;
                let length = match &self.heap.object(list).kind {
                    Kind::List(values) => values.len(),
                    _ => {
                        let length = self.get(&Value::Object(list), names::LENGTH).ok()?;
                        self.number(&length).ok()? as usize
                    }
                };
                if now >= length {
                    if let Kind::Each(Each::List(_, at, _)) = &mut self.heap.object_mut(*object).kind {
                        *at = usize::MAX / 2;
                    }
                    return None;
                }
                let key = Value::Number(now as f64);
                if what == What::Keys {
                    return Some(key);
                }
                let value = match &self.heap.object(list).kind {
                    Kind::List(values) if !matches!(values[now], Value::Empty) => values[now].clone(),
                    _ => self.get(&Value::Object(list), Key::index(now as u32)).ok()?,
                };
                Some(if what == What::Both { self.list(alloc::vec![key, value]) } else { value })
            }
            Each::Pairs(pairs, at, what) => {
                let (pairs, mut now, what) = (*pairs, *at, *what);
                let found = loop {
                    let (Kind::Map(all) | Kind::Set(all)) = &self.heap.object(pairs).kind else { return None };
                    match all.list.get(now) {
                        None => break None,
                        Some(None) => now += 1,
                        Some(Some(pair)) => break Some(pair.clone()),
                    }
                };
                if let Kind::Each(Each::Pairs(_, at, _)) = &mut self.heap.object_mut(*object).kind {
                    *at = now + 1;
                }
                let (key, value) = found?;
                Some(match what {
                    What::Keys => key,
                    What::Values => value,
                    What::Both => self.list(alloc::vec![key, value]),
                })
            }
        }
    }

    /// The next of any, or none.
    pub fn next(&mut self, each: &Value, next: &Value) -> Got<Option<Value>> {
        if let Value::Empty = next {
            return Ok(self.advance(each));
        }
        let answer = self.call(next, each.clone(), Vec::new())?;
        self.is_next(&answer)
    }

    /// The value of a `{value, done}`, if it was not the last.
    fn is_next(&mut self, answer: &Value) -> Got<Option<Value>> {
        if !matches!(answer, Value::Object(_)) {
            return self.wrong("next() gave no object");
        }
        let done = self.get(answer, names::DONE)?;
        if self.truth(&done) { Ok(None) } else { self.get(answer, names::VALUE).map(Some) }
    }

    /// All that is in it, one after the other.
    pub fn all(&mut self, of: &Value) -> Got<Vec<Value>> {
        let (each, next) = self.each(of, false)?;
        self.all_left(&each, &next)
    }

    fn all_left(&mut self, each: &Value, next: &Value) -> Got<Vec<Value>> {
        let mut all = Vec::new();
        while let Some(value) = self.next(each, next)? {
            all.push(value);
            self.spend(1)?;
        }
        self.heap.taken += all.len() * size_of::<Value>();
        self.is_room()?;
        Ok(all)
    }

    /// Those of a list, or of what looks like one.
    pub fn items(&mut self, of: &Value) -> Got<Vec<Value>> {
        let Value::Object(object) = of else {
            return if let Value::Text(_) = of { self.all(of) } else { Ok(Vec::new()) };
        };
        if let Kind::List(values) = &self.heap.object(*object).kind {
            return Ok(values.iter().map(|value| if let Value::Empty = value { Value::Undefined } else { value.clone() }).collect());
        }
        let length = self.get(of, names::LENGTH)?;
        let length = self.number(&length)?;
        if length > 1e6 {
            return self.fail("RangeError", "the list is too long");
        }
        (0..length as u32).map(|at| self.get(of, Key::index(at))).collect()
    }

    /// Work that takes longer than a step.
    pub fn spend(&mut self, steps: usize) -> Got<()> {
        self.fuel = self.fuel.saturating_sub(steps as u64);
        if self.fuel == 0 { Err(Stop::End("the script took too long")) } else { Ok(()) }
    }

    fn global_value(&mut self, key: Key) -> Got<Option<Value>> {
        match self.heap.object(self.global).properties.get(key).map(|property| property.held.clone()) {
            Some(Held::Value(Value::Empty)) => self.unreached(Some(key)),
            Some(Held::Value(value)) => Ok(Some(value)),
            None if !self.has(self.global, key)? => Ok(None),
            _ => self.get(&Value::Object(self.global), key).map(Some),
        }
    }

    fn steps(&mut self, frame: &mut Frame) -> Got<Flow> {
        if let Some(value) = frame.raise.take() {
            return Err(Stop::Throw(value));
        }
        let code = frame.code.clone();
        macro_rules! push {
            ($value:expr) => {{
                let value = $value;
                frame.values.push(value);
            }};
        }
        macro_rules! pop {
            () => {
                frame.values.pop().unwrap_or_default()
            };
        }
        macro_rules! top {
            ($at:expr) => {{
                let at = frame.values.len() - $at;
                &frame.values[at]
            }};
        }
        macro_rules! began {
            ($began:expr) => {
                match $began {
                    Began::Value(value) => push!(value),
                    Began::Frame(next) => return Ok(Flow::Enter(next)),
                }
            };
        }
        macro_rules! take {
            ($count:expr) => {{
                let from = frame.values.len() - $count as usize;
                frame.values.split_off(from)
            }};
        }
        loop {
            self.fuel = self.fuel.saturating_sub(1);
            if self.fuel == 0 {
                return Err(Stop::End("the script took too long"));
            }
            let op = code.ops[frame.at];
            frame.at += 1;
            match op {
                Op::Text(at) => push!(Value::Text(code.texts[at as usize].clone())),
                Op::Number(value) => push!(Value::Number(value)),
                Op::Int(value) => push!(Value::Number(value.into())),
                Op::Undefined => push!(Value::Undefined),
                Op::Empty => push!(Value::Empty),
                Op::Null => push!(Value::Null),
                Op::Bool(value) => push!(Value::Bool(value)),
                Op::Load(place) => {
                    let value = frame.values[place as usize].clone();
                    if let Value::Empty = value {
                        let name = code.names.iter().rev().find(|(known, _)| *known == place).map(|(_, name)| *name);
                        return self.unreached(name);
                    }
                    push!(value);
                }
                Op::LoadHeld(place) => {
                    let Value::Object(at) = frame.values[place as usize] else { return self.unreached(None) };
                    let value = self.heap.held(at).clone();
                    if let Value::Empty = value {
                        let name = code.names.iter().rev().find(|(known, _)| *known == place).map(|(_, name)| *name);
                        return self.unreached(name);
                    }
                    push!(value);
                }
                Op::LoadOuter(at) => {
                    let value = self.heap.held(frame.caught[at as usize]).clone();
                    if let Value::Empty = value {
                        return self.unreached(Some(code.outer_names[at as usize]));
                    }
                    push!(value);
                }
                Op::Store(place) => frame.values[place as usize] = pop!(),
                Op::StoreHeld(place) => {
                    let value = pop!();
                    if let Value::Object(at) = frame.values[place as usize] {
                        self.heap.hold(at, value);
                    }
                }
                Op::StoreOuter(at) => {
                    let value = pop!();
                    self.heap.hold(frame.caught[at as usize], value);
                }
                Op::Hold(place, unreached) => frame.values[place as usize] = Value::Object(self.heap.variable(if unreached { Value::Empty } else { Value::Undefined })),
                Op::HoldAgain(place) => {
                    if let Value::Object(at) = frame.values[place as usize] {
                        let value = self.heap.held(at).clone();
                        frame.values[place as usize] = Value::Object(self.heap.variable(value));
                    }
                }
                Op::Global(key) => match self.global_value(key)? {
                    Some(value) => push!(value),
                    None => {
                        let name = self.shown(key);
                        return self.fail("ReferenceError", format!("{name} is not there"));
                    }
                },
                Op::GlobalOrNot(key) => push!(self.global_value(key)?.unwrap_or_default()),
                Op::StoreGlobal(key) => {
                    let value = pop!();
                    match self.heap.object(self.global).properties.get(key) {
                        Some(Property { held: Held::Value(Value::Empty), .. }) => return self.unreached(Some(key)),
                        Some(property) if property.flags & CONSTANT != 0 => {
                            let name = self.shown(key);
                            return self.wrong(format!("{name} is constant"));
                        }
                        _ => {}
                    }
                    if code.strict && !self.has(self.global, key)? {
                        let name = self.shown(key);
                        return self.fail("ReferenceError", format!("{name} is not there"));
                    }
                    self.set(&Value::Object(self.global), key, value, code.strict)?;
                }
                Op::DeclareGlobal(key) => {
                    if self.own_plain(self.global, key).is_none() {
                        self.define(self.global, key, Value::Undefined, WRITE | SEEN);
                    }
                }
                Op::DeclareLater(key) => self.define(self.global, key, Value::Empty, WRITE),
                Op::DefineGlobal(key, constant) => {
                    let value = pop!();
                    self.define(self.global, key, value, if constant { CONSTANT } else { WRITE });
                }
                Op::Constant(key) => {
                    let name = self.shown(key);
                    return self.wrong(format!("{name} is constant"));
                }
                Op::Pop => _ = pop!(),
                Op::PopMany(count) => frame.values.truncate(frame.values.len() - count as usize),
                Op::Dup => push!(top!(1).clone()),
                Op::Dup2 => {
                    push!(top!(2).clone());
                    push!(top!(2).clone());
                }
                Op::Swap => {
                    let last = frame.values.len() - 1;
                    frame.values.swap(last, last - 1);
                }
                Op::Under2 | Op::Under3 => {
                    let from = frame.values.len() - if op == Op::Under2 { 3 } else { 4 };
                    frame.values[from..].rotate_right(1);
                }
                Op::Get(key) => {
                    let of = pop!();
                    push!(self.get(&of, key)?);
                }
                Op::GetToo(key) => {
                    let of = top!(1).clone();
                    push!(self.get(&of, key)?);
                }
                Op::At | Op::AtToo => {
                    let key = pop!();
                    let of = if op == Op::At { pop!() } else { top!(1).clone() };
                    push!(self.get_at(&of, &key)?);
                }
                Op::ToKey => {
                    if !matches!(top!(1), Value::Text(_) | Value::Number(_) | Value::Symbol(_)) {
                        let key = pop!();
                        let key = self.key(&key)?;
                        push!(self.key_value(key));
                    }
                }
                Op::Set(key) => {
                    let (value, of) = (pop!(), pop!());
                    self.set(&of, key, value.clone(), code.strict)?;
                    push!(value);
                }
                Op::SetAt => {
                    let (value, key, of) = (pop!(), pop!(), pop!());
                    let key = self.key(&key)?;
                    self.set(&of, key, value.clone(), code.strict)?;
                    push!(value);
                }
                Op::Delete(_) | Op::DeleteAt => {
                    let key = if let Op::Delete(key) = op {
                        key
                    } else {
                        let key = pop!();
                        self.key(&key)?
                    };
                    let of = pop!();
                    let gone = match of {
                        Value::Object(object) => self.delete(object, key)?,
                        Value::Undefined | Value::Null => return self.wrong("nothing has no properties"),
                        _ => true,
                    };
                    if !gone && code.strict {
                        self.refused(true, key, "cannot be deleted")?;
                    }
                    push!(Value::Bool(gone));
                }
                Op::Super => {
                    let (function, key) = (pop!(), pop!());
                    let key = self.key(&key)?;
                    let this = top!(1).clone();
                    let parent = self.above(&function);
                    push!(match parent {
                        Some(parent) => self.get_from(parent, key, &this)?,
                        None => Value::Undefined,
                    });
                }
                Op::SetSuper => {
                    let (value, key) = (pop!(), pop!());
                    let key = self.key(&key)?;
                    let this = frame.this.clone();
                    self.set(&this, key, value.clone(), code.strict)?;
                    push!(value);
                }
                Op::One(one) => {
                    let value = pop!();
                    push!(self.one(one, value)?);
                }
                Op::Step(by) => {
                    let value = pop!();
                    push!(Value::Number(self.number(&value)? + by));
                }
                Op::Two(two) => {
                    let (right, left) = (pop!(), pop!());
                    push!(self.two(two, left, right)?);
                }
                Op::HasPrivate(key) => {
                    let of = pop!();
                    let Value::Object(object) = of else { return self.wrong("in needs an object") };
                    push!(Value::Bool(self.has(object, key)?));
                }
                Op::Jump(to) => {
                    if (to as usize) < frame.at {
                        self.rest(frame)?;
                    }
                    frame.at = to as usize;
                }
                Op::JumpIf(is, to) => {
                    let value = pop!();
                    if self.truth(&value) == is {
                        if (to as usize) < frame.at {
                            self.rest(frame)?;
                        }
                        frame.at = to as usize;
                    }
                }
                Op::JumpKeep(is, to) => {
                    if self.truth(top!(1)) == is { frame.at = to as usize } else { _ = pop!() }
                }
                Op::JumpThere(to) => {
                    if matches!(top!(1), Value::Undefined | Value::Null) { _ = pop!() } else { frame.at = to as usize }
                }
                Op::JumpNone(to) | Op::JumpNone2(to) => {
                    if matches!(top!(1), Value::Undefined | Value::Null) {
                        _ = pop!();
                        if let Op::JumpNone2(_) = op {
                            _ = pop!();
                        }
                        push!(Value::Undefined);
                        frame.at = to as usize;
                    }
                }
                Op::NewObject => push!(Value::Object(self.object())),
                Op::NewList(count) => {
                    let values = take!(count);
                    push!(self.list(values));
                }
                Op::Push | Op::PushHole | Op::PushAll => {
                    let more = match op {
                        Op::PushHole => alloc::vec![Value::Empty],
                        Op::Push => alloc::vec![pop!()],
                        _ => {
                            let all = pop!();
                            self.all(&all)?
                        }
                    };
                    self.heap.taken += more.len() * size_of::<Value>();
                    if let Value::Object(list) = top!(1)
                        && let Kind::List(values) = &mut self.heap.object_mut(*list).kind
                    {
                        values.extend(more);
                    }
                }
                Op::Define(_) | Op::DefineAt | Op::DefineMethod => {
                    let value = pop!();
                    let key = if let Op::Define(key) = op {
                        key
                    } else {
                        let key = pop!();
                        self.key(&key)?
                    };
                    if let Value::Object(object) = *top!(1) {
                        self.settles(object, &value, if op == Op::Define(key) { None } else { Some((key, "")) });
                        let quiet = op == Op::DefineMethod || self.names.is_private(key);
                        self.define(object, key, value, if quiet { QUIET } else { ALL });
                    }
                }
                Op::DefineAsked(sets, seen) => {
                    let (function, key) = (pop!(), pop!());
                    let key = self.key(&key)?;
                    if let Value::Object(object) = *top!(1) {
                        self.settles(object, &function, Some((key, if sets { "set " } else { "get " })));
                        let had = self.heap.object(object).properties.get(key).map(|property| property.held.clone());
                        let (get, set) = if let Some(Held::Asked(get, set)) = had { (get, set) } else { Default::default() };
                        let held = if sets { Held::Asked(get, function) } else { Held::Asked(function, set) };
                        self.heap.object_mut(object).properties.set(key, Property { held, flags: if seen { SEEN | CHANGE } else { CHANGE } });
                    }
                }
                Op::DefineAll => {
                    let from = pop!();
                    if let Value::Object(object) = *top!(1) {
                        self.copy(object, &from, &[])?;
                    }
                }
                Op::Rest(count) => {
                    let without = take!(count).iter().map(|key| self.key(key)).collect::<Got<Vec<Key>>>()?;
                    let from = pop!();
                    let object = self.object();
                    self.copy(object, &from, &without)?;
                    push!(Value::Object(object));
                }
                Op::Function(at) => {
                    let made = code.functions[at as usize].clone();
                    let caught: Rc<[Ref]> = made.outer.iter().map(|outer| match (outer.own, frame.values.get(outer.place as usize)) {
                        (true, Some(Value::Object(at))) => *at,
                        // The parser knows all that are caught.
                        (true, _) => self.heap.variable(Value::Undefined),
                        (false, _) => frame.caught[outer.place as usize],
                    }).collect();
                    push!(self.with(self.parents.function, Kind::Function { code: made, caught, home: None, fields: None }));
                }
                Op::Class(derived) => {
                    let (constructor, parent) = (pop!(), pop!());
                    let prototype = self.object();
                    let Value::Object(object) = constructor else { return self.wrong("no constructor") };
                    if derived {
                        match &parent {
                            Value::Null => self.heap.object_mut(prototype).parent = None,
                            Value::Object(above) if self.builds(*above) => {
                                self.heap.object_mut(prototype).parent = match self.get(&parent, names::PROTOTYPE)? {
                                    Value::Object(above) => Some(above),
                                    Value::Null => None,
                                    _ => return self.wrong("the class it extends has no prototype"),
                                };
                                self.heap.object_mut(object).parent = Some(*above);
                            }
                            _ => return self.wrong("what it extends is no class"),
                        }
                    }
                    self.define(prototype, names::CONSTRUCTOR, constructor.clone(), QUIET);
                    self.define(object, names::PROTOTYPE, Value::Object(prototype), 0);
                    if let Kind::Function { home, .. } = &mut self.heap.object_mut(object).kind {
                        *home = Some(prototype);
                    }
                    push!(constructor);
                    push!(Value::Object(prototype));
                }
                Op::Fields => {
                    let function = pop!();
                    let Value::Object(prototype) = *top!(1) else { continue };
                    self.settles(prototype, &function, None);
                    if let (Value::Object(constructor), Value::Object(function)) = (top!(2), &function)
                        && let Kind::Function { fields, .. } = &mut self.heap.object_mut(*constructor).kind
                    {
                        *fields = Some(*function);
                    }
                }
                Op::Home => {
                    if let Value::Object(object) = *top!(2) {
                        let function = top!(1).clone();
                        self.settles(object, &function, None);
                    }
                }
                Op::Regular(at) => {
                    let (pattern, flags) = &code.regulars[at as usize];
                    push!(self.regular(pattern, flags)?);
                }
                Op::Texts(at) => {
                    let place = (Rc::as_ptr(&code) as usize, at);
                    let list = match self.templates.get(&place) {
                        Some((_, list)) => *list,
                        None => {
                            let (texts, raws) = &code.templates[at as usize];
                            let raws = self.list(raws.iter().cloned().map(Value::Text).collect());
                            let list = self.list(texts.iter().cloned().map(|text| text.map_or(Value::Undefined, Value::Text)).collect());
                            let Value::Object(list) = list else { continue };
                            self.define(list, names::RAW, raws, 0);
                            self.templates.insert(place, (code.clone(), list));
                            list
                        }
                    };
                    push!(Value::Object(list));
                }
                Op::Call(count) => {
                    self.rest(frame)?;
                    let given = take!(count);
                    let (function, this) = (pop!(), pop!());
                    if !self.is_function(&function) {
                        return self.no_function(&code, frame.at);
                    }
                    began!(self.begin(function, this, given)?);
                }
                Op::CallAll => {
                    self.rest(frame)?;
                    let list = pop!();
                    let given = self.items(&list)?;
                    let (function, this) = (pop!(), pop!());
                    began!(self.begin(function, this, given)?);
                }
                Op::New(count) => {
                    self.rest(frame)?;
                    let given = take!(count);
                    let function = pop!();
                    began!(self.build(function.clone(), given, function)?);
                }
                Op::NewAll => {
                    self.rest(frame)?;
                    let list = pop!();
                    let given = self.items(&list)?;
                    let function = pop!();
                    began!(self.build(function.clone(), given, function)?);
                }
                Op::CallSuper => {
                    self.rest(frame)?;
                    let list = pop!();
                    let given = self.items(&list)?;
                    let (target, function) = (pop!(), pop!());
                    let parent = if let Value::Object(function) = function { self.heap.object(function).parent } else { None };
                    let Some(parent) = parent else { return self.wrong("there is no class above") };
                    began!(self.build(Value::Object(parent), given, target)?);
                }
                Op::InitFields => {
                    let (constructor, this) = (pop!(), pop!());
                    let fields = match constructor {
                        Value::Object(object) => if let Kind::Function { fields, .. } = &self.heap.object(object).kind { *fields } else { None },
                        _ => None,
                    };
                    match fields {
                        Some(fields) => began!(self.begin(Value::Object(fields), this, Vec::new())?),
                        None => push!(Value::Undefined),
                    }
                }
                Op::Made => {
                    let (this, value) = (pop!(), pop!());
                    push!(if let Value::Object(_) = value { value } else { this });
                }
                Op::Join(count) => {
                    let all = take!(count);
                    let mut units = Vec::new();
                    for value in &all {
                        match value {
                            Value::Text(text) => units.extend_from_slice(text.units()),
                            value => units.extend_from_slice(self.text(value)?.units()),
                        }
                    }
                    push!(self.words(units));
                    self.is_room()?;
                }
                Op::Given(at) => push!(frame.given.get(at as usize).cloned().unwrap_or_default()),
                Op::GivenFrom(at) => push!(self.list(frame.given.get(at as usize..).unwrap_or(&[]).to_vec())),
                Op::GivenAll => push!(self.list(frame.given.clone())),
                Op::This => {
                    if let Value::Empty = frame.this {
                        return self.unreached(None);
                    }
                    push!(frame.this.clone());
                }
                Op::Itself => push!(frame.itself.map_or(Value::Undefined, Value::Object)),
                Op::Target => push!(frame.target.clone()),
                Op::Return => return Ok(Flow::Leave(pop!())),
                Op::Throw => return Err(Stop::Throw(pop!())),
                Op::Try(to) => frame.tries.push((to, frame.values.len() as u32)),
                Op::EndTry => _ = frame.tries.pop(),
                Op::Unless(kind, to) => {
                    if matches!(top!(1), Value::Number(value) if *value == f64::from(kind)) {
                        frame.values.truncate(frame.values.len() - 2);
                    } else {
                        frame.at = to as usize;
                    }
                }
                Op::EndFinally => {
                    let (kind, value) = (pop!(), pop!());
                    if matches!(kind, Value::Number(1.0)) {
                        return Err(Stop::Throw(value));
                    }
                }
                Op::Each(waits) => {
                    let all = pop!();
                    let (each, next) = self.each(&all, waits)?;
                    push!(each);
                    push!(next);
                }
                Op::EachKey => {
                    let of = pop!();
                    let keys = self.keys_of_all(&of)?;
                    push!(self.with(self.parents.each, Kind::Each(Each::Fixed(keys, 0))));
                    push!(Value::Empty);
                }
                Op::Next => {
                    let (next, each) = (top!(1).clone(), top!(2).clone());
                    if let Value::Empty = next {
                        push!(self.advance(&each).unwrap_or(Value::Empty));
                    } else {
                        began!(self.begin(next, each, Vec::new())?);
                    }
                }
                Op::NextOr(to) => {
                    let answer = pop!();
                    let next = match (top!(1), answer) {
                        (Value::Empty, Value::Empty) => None,
                        (Value::Empty, value) => Some(value),
                        (_, answer) => self.is_next(&answer)?,
                    };
                    match next {
                        Some(value) => push!(value),
                        None => frame.at = to as usize,
                    }
                }
                Op::NextOrNone => {
                    let (next, each) = (top!(1).clone(), top!(2).clone());
                    let value = if let Value::Undefined = next { None } else { self.next(&each, &next)? };
                    if value.is_none() {
                        *frame.values.last_mut().unwrap_or(&mut Value::Undefined) = Value::Undefined;
                    }
                    push!(value.unwrap_or_default());
                }
                Op::NextAll => {
                    let (next, each) = (top!(1).clone(), top!(2).clone());
                    let left = if let Value::Undefined = next { Vec::new() } else { self.all_left(&each, &next)? };
                    *frame.values.last_mut().unwrap_or(&mut Value::Undefined) = Value::Undefined;
                    push!(self.list(left));
                }
                Op::EndEach => {
                    let (next, each) = (pop!(), pop!());
                    if !matches!(next, Value::Empty | Value::Undefined) {
                        let end = self.get(&each, names::RETURN)?;
                        if self.is_function(&end) {
                            self.call(&end, each, Vec::new())?;
                        }
                    }
                }
                Op::Yield => return Ok(Flow::Pause(pop!(), false)),
                Op::Await => return Ok(Flow::Pause(pop!(), true)),
                Op::YieldAll => {
                    let sent = pop!();
                    let (next, each) = (top!(1).clone(), top!(2).clone());
                    let (value, done) = if let Value::Empty = next {
                        let value = self.advance(&each);
                        (value.clone().unwrap_or_default(), value.is_none())
                    } else {
                        let answer = self.call(&next, each, alloc::vec![sent])?;
                        let done = self.get(&answer, names::DONE)?;
                        (self.get(&answer, names::VALUE)?, self.truth(&done))
                    };
                    if !done {
                        frame.at -= 1;
                        return Ok(Flow::Pause(value, false));
                    }
                    frame.values.truncate(frame.values.len() - 2);
                    push!(value);
                }
            }
        }
    }

    fn builds(&self, object: Ref) -> bool {
        match &self.heap.object(object).kind {
            Kind::Function { code, .. } => !code.waits && !code.generates && !matches!(code.sort, Sort::Arrow | Sort::Method),
            Kind::Native { builds, .. } => *builds,
            Kind::Bound { of, .. } | Kind::Proxy { target: of, .. } => self.builds(*of),
            _ => false,
        }
    }

    /// The parent of where a function is at home.
    fn above(&self, function: &Value) -> Option<Ref> {
        let Value::Object(function) = function else { return None };
        let Kind::Function { home: Some(home), .. } = &self.heap.object(*function).kind else { return None };
        self.heap.object(*home).parent
    }

    /// A method is at home where it is first defined, and is called as it is there.
    fn settles(&mut self, object: Ref, function: &Value, name: Option<(Key, &str)>) {
        let Value::Object(function) = *function else { return };
        if let Kind::Function { code, home, .. } = &mut self.heap.object_mut(function).kind
            && home.is_none()
        {
            if code.sort == Sort::Method {
                *home = Some(object);
            }
            if let Some((key, before)) = name
                && (code.name.is_empty() || !before.is_empty())
                && !self.names.is_private(key)
            {
                let name = if key.is_symbol() { format!("[{}]", self.shown(key)) } else { self.shown(key) };
                let name = self.words(format!("{before}{name}"));
                self.define(function, names::NAME, name, CHANGE);
            }
        }
    }

    /// Say what was called that is none, by looking at what was read just before.
    fn no_function(&mut self, code: &Code, at: usize) -> Got<Flow> {
        let mut depth = 0;
        for op in code.ops[..at - 1].iter().rev().take(60) {
            match op {
                Op::GetToo(key) if depth == 0 => {
                    let name = self.shown(*key);
                    return self.wrong(format!("{name} is not a function"));
                }
                Op::Global(key) => {
                    let name = self.shown(*key);
                    return self.wrong(format!("{name} is not a function"));
                }
                Op::Call(_) => depth += 1,
                _ => {}
            }
        }
        self.wrong("this is not a function")
    }

    /// Give `object` all that is seen of `from`, but not `without`.
    pub fn copy(&mut self, object: Ref, from: &Value, without: &[Key]) -> Got<()> {
        let keys = match from {
            Value::Object(from) => self.keys(*from)?,
            Value::Text(text) => (0..text.len() as u32).map(Key::index).collect(),
            _ => Vec::new(),
        };
        for key in keys {
            if without.contains(&key) {
                continue;
            }
            if let Value::Object(from) = from
                && self.own(*from, key)?.is_none_or(|property| property.flags & SEEN == 0)
            {
                continue;
            }
            let value = self.get(from, key)?;
            self.define(object, key, value, ALL);
        }
        self.is_room()
    }

    /// What `for (key in of)` goes through.
    fn keys_of_all(&mut self, of: &Value) -> Got<Vec<Value>> {
        let mut all: Vec<Key> = Vec::new();
        let mut at = match of {
            Value::Undefined | Value::Null => None,
            of => Some(self.to_object(of)?),
        };
        while let Some(object) = at {
            let own = self.seen_keys(object)?;
            if all.is_empty() {
                all = own;
            } else {
                for key in own {
                    if !all.contains(&key) {
                        all.push(key);
                    }
                }
            }
            self.spend(all.len())?;
            at = self.heap.object(object).parent;
        }
        Ok(all.into_iter().map(|key| self.key_value(key)).collect())
    }

    /// A key as a text or symbol.
    pub fn key_value(&mut self, key: Key) -> Value {
        if key.is_symbol() { Value::Symbol(key) } else { Value::Text(self.names.text(key)) }
    }

    pub fn get_at(&mut self, of: &Value, key: &Value) -> Got<Value> {
        // Most often a list and a place in it.
        if let (Value::Object(object), Value::Number(at)) = (of, key)
            && let Kind::List(values) = &self.heap.object(*object).kind
            && let Some(value) = values.get(*at as usize).filter(|value| *at == f64::from(*at as u32) && !matches!(value, Value::Empty))
        {
            return Ok(value.clone());
        }
        // What nobody ever used as a name no object has, but a proxy may.
        if let Value::Text(text) = key
            && !self.proxies
            && !matches!(of, Value::Undefined | Value::Null)
            && self.names.known(text).is_none()
        {
            return Ok(Value::Undefined);
        }
        let key = self.key(key)?;
        self.get(of, key)
    }
}
