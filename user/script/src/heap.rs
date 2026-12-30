//! What a script makes: values, and objects in one list, by their place in it.
//! What nothing leads to any more is found by marking and given back.
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;

use crate::code::Code;
use crate::regular::Regular;
use crate::run::{Engine, Frame, Stop};
use crate::text::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ref(u32);

#[derive(Clone, Debug, Default)]
pub enum Value {
    #[default]
    Undefined,
    /// A variable that was not reached yet, or a place of a list with nothing in
    /// it. No script ever sees it.
    Empty,
    Null,
    Bool(bool),
    Number(f64),
    Text(Text),
    Symbol(Key),
    Object(Ref),
}

/// A property's name: a text by its number, a symbol, or a whole number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key(u32);

impl Key {
    const INDEX: u32 = 1 << 31;
    const SYMBOL: u32 = 1 << 30;
    pub const MOST: u32 = Self::INDEX - 1;
    /// None of any object.
    const GONE: Self = Self(Self::INDEX - 1);

    pub fn index(at: u32) -> Self {
        Self(at | Self::INDEX)
    }

    pub const fn word(number: u32) -> Self {
        Self(number)
    }

    pub const fn symbol(number: u32) -> Self {
        Self(number | Self::SYMBOL)
    }

    pub fn as_index(self) -> Option<u32> {
        (self.0 & Self::INDEX != 0).then_some(self.0 & !Self::INDEX)
    }

    pub fn is_symbol(self) -> bool {
        self.0 & (Self::INDEX | Self::SYMBOL) == Self::SYMBOL
    }

    /// Its place among the words, or the symbols.
    pub fn number(self) -> usize {
        (self.0 & (Self::SYMBOL - 1)) as usize
    }
}

pub const WRITE: u8 = 1;
pub const SEEN: u8 = 2;
pub const CHANGE: u8 = 4;
pub const ALL: u8 = WRITE | SEEN | CHANGE;
/// A `const` that all scripts of a page know.
pub const CONSTANT: u8 = 8;
/// As the language's own functions are.
pub const QUIET: u8 = WRITE | CHANGE;

#[derive(Clone, Debug)]
pub enum Held {
    Value(Value),
    /// What gives it and what takes it.
    Asked(Value, Value),
}

#[derive(Clone, Debug)]
pub struct Property {
    pub held: Held,
    pub flags: u8,
}

/// An object's properties in the order they came.
#[derive(Default)]
pub struct Properties {
    list: Vec<(Key, Property)>,
    /// Their places, once there are many.
    places: Option<BTreeMap<Key, u32>>,
    gone: usize,
}

const FEW: usize = 12;

impl Properties {
    fn place(&self, key: Key) -> Option<usize> {
        match &self.places {
            Some(places) => places.get(&key).map(|at| *at as usize),
            None => self.list.iter().position(|(known, _)| *known == key),
        }
    }

    pub fn get(&self, key: Key) -> Option<&Property> {
        self.place(key).map(|at| &self.list[at].1)
    }

    pub fn get_mut(&mut self, key: Key) -> Option<&mut Property> {
        self.place(key).map(|at| &mut self.list[at].1)
    }

    pub fn set(&mut self, key: Key, property: Property) {
        if let Some(had) = self.get_mut(key) {
            *had = property;
            return;
        }
        self.list.push((key, property));
        let last = self.list.len() as u32 - 1;
        match &mut self.places {
            Some(places) => _ = places.insert(key, last),
            None if self.list.len() > FEW => self.sort(),
            None => {}
        }
    }

    fn sort(&mut self) {
        self.list.retain(|(key, _)| *key != Key::GONE);
        self.gone = 0;
        self.places = (self.list.len() > FEW).then(|| self.list.iter().zip(0..).map(|((key, _), at)| (*key, at)).collect());
    }

    pub fn remove(&mut self, key: Key) {
        let Some(at) = self.place(key) else { return };
        if self.places.is_none() {
            self.list.remove(at);
            return;
        }
        self.list[at] = (Key::GONE, Property { held: Held::Value(Value::Undefined), flags: 0 });
        self.gone += 1;
        if self.gone * 2 > self.list.len() {
            return self.sort();
        }
        if let Some(places) = &mut self.places {
            places.remove(&key);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (Key, &Property)> {
        self.list.iter().filter(|(key, _)| *key != Key::GONE).map(|(key, property)| (*key, property))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Property> {
        self.list.iter_mut().filter(|(key, _)| *key != Key::GONE).map(|(_, property)| property)
    }
}

/// How `Map` and `Set` tell keys apart.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Same {
    Nothing(u8),
    Number(u64),
    Text(Text),
    Symbol(Key),
    Object(Ref),
}

impl Same {
    pub fn of(value: &Value) -> Self {
        match value {
            Value::Undefined | Value::Empty => Self::Nothing(0),
            Value::Null => Self::Nothing(1),
            Value::Bool(value) => Self::Nothing(2 + u8::from(*value)),
            Value::Number(value) if value.is_nan() => Self::Number(f64::NAN.to_bits()),
            // Both zeros are one.
            Value::Number(value) => Self::Number((value + 0.0).to_bits()),
            Value::Text(text) => Self::Text(text.clone()),
            Value::Symbol(key) => Self::Symbol(*key),
            Value::Object(object) => Self::Object(*object),
        }
    }
}

#[derive(Default)]
pub struct Pairs {
    /// Those that were taken out are left as holes for who goes through.
    pub list: Vec<Option<(Value, Value)>>,
    places: BTreeMap<Same, u32>,
}

impl Pairs {
    pub fn get(&self, key: &Value) -> Option<&Value> {
        let at = *self.places.get(&Same::of(key))?;
        self.list[at as usize].as_ref().map(|(_, value)| value)
    }

    pub fn set(&mut self, key: Value, value: Value) {
        let same = Same::of(&key);
        if let Some(at) = self.places.get(&same) {
            self.list[*at as usize] = Some((key, value));
            return;
        }
        self.places.insert(same, self.list.len() as u32);
        self.list.push(Some((key, value)));
    }

    pub fn remove(&mut self, key: &Value) -> bool {
        self.places.remove(&Same::of(key)).is_some_and(|at| self.list[at as usize].take().is_some())
    }

    pub fn clear(&mut self) {
        self.places.clear();
        self.list.iter_mut().for_each(|pair| *pair = None);
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }
}

pub type Native = fn(&mut Engine, &Value, &[Value]) -> Result<Value, Stop>;

/// Functions the engine does itself, as they run others or go on with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    Call,
    Apply,
    Next,
    Throw,
    Return,
    /// `(generator, throws, value)`, for the engine's own script.
    Resume,
}

/// What is gone through, one after the other.
pub enum Each {
    List(Ref, usize, What),
    Text(Text, usize),
    Pairs(Ref, usize, What),
    /// As it was at first.
    Fixed(Vec<Value>, usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum What {
    Keys,
    Values,
    Both,
}

pub enum Generator {
    /// Before it began, and at each `yield`.
    Waiting(Box<Frame>),
    Running,
    Over,
}

pub enum Kind {
    Plain,
    List(Vec<Value>),
    Function { code: Rc<Code>, caught: Rc<[Ref]>, home: Option<Ref>, fields: Option<Ref> },
    Native { run: Native, name: Key, length: u8, builds: bool },
    Special(Special),
    Bound { of: Ref, this: Value, given: Vec<Value> },
    Proxy { target: Ref, handler: Ref, runs: bool },
    /// A part of the host's page, by its number there.
    Node(u32),
    /// A number, text or the like that was made an object.
    Boxed(Value),
    Error,
    Date(f64),
    Regular(Rc<Regular>),
    Map(Pairs),
    Set(Pairs),
    Each(Each),
    Generator(Generator),
}

pub struct Object {
    pub parent: Option<Ref>,
    pub kind: Kind,
    pub properties: Properties,
    /// No property may be added; and a list's may not be changed.
    pub closed: bool,
    pub frozen: bool,
}

impl Object {
    pub fn new(parent: Option<Ref>, kind: Kind) -> Self {
        Self { parent, kind, properties: Properties::default(), closed: false, frozen: false }
    }

    pub fn can_be_called(&self) -> bool {
        matches!(self.kind, Kind::Function { .. } | Kind::Native { .. } | Kind::Special(_) | Kind::Bound { .. } | Kind::Proxy { runs: true, .. })
    }
}

enum Thing {
    Object(Box<Object>),
    /// A variable that a function took along.
    Variable(Value),
    Free,
}

#[derive(Default)]
pub struct Heap {
    things: Vec<Thing>,
    marks: Vec<bool>,
    free: Vec<u32>,
    /// About how many bytes were taken since the last search, and what was left then.
    pub taken: usize,
    pub kept: usize,
}

const OBJECT: usize = 220;
const VARIABLE: usize = 40;

impl Heap {
    fn put(&mut self, thing: Thing, size: usize) -> Ref {
        self.taken += size;
        if let Some(at) = self.free.pop() {
            self.things[at as usize] = thing;
            return Ref(at);
        }
        self.things.push(thing);
        Ref(self.things.len() as u32 - 1)
    }

    pub fn add(&mut self, object: Object) -> Ref {
        self.put(Thing::Object(Box::new(object)), OBJECT)
    }

    pub fn variable(&mut self, value: Value) -> Ref {
        self.put(Thing::Variable(value), VARIABLE)
    }

    /// Every `Ref` a script can reach is kept, so what it is there for is there.
    pub fn object(&self, at: Ref) -> &Object {
        match &self.things[at.0 as usize] {
            Thing::Object(object) => object,
            _ => unreachable!("no object"),
        }
    }

    pub fn object_mut(&mut self, at: Ref) -> &mut Object {
        match &mut self.things[at.0 as usize] {
            Thing::Object(object) => object,
            _ => unreachable!("no object"),
        }
    }

    pub fn held(&self, at: Ref) -> &Value {
        match &self.things[at.0 as usize] {
            Thing::Variable(value) => value,
            _ => unreachable!("no variable"),
        }
    }

    pub fn hold(&mut self, at: Ref, value: Value) {
        self.things[at.0 as usize] = Thing::Variable(value);
    }

    pub fn len(&self) -> usize {
        self.things.len() - self.free.len()
    }

    pub fn is_there(&self, at: Ref) -> bool {
        self.things.get(at.0 as usize).is_some_and(|thing| !matches!(thing, Thing::Free))
    }

    /// Give back what `roots` do not lead to, nor what `more` says is to be kept
    /// along with that, until it says nothing.
    pub fn search(&mut self, roots: impl FnOnce(&mut Marks), mut more: impl FnMut(&Marks) -> Vec<Ref>) {
        self.marks.clear();
        self.marks.resize(self.things.len(), false);
        let mut marks = Marks { marks: core::mem::take(&mut self.marks), left: Vec::new(), size: 0 };
        roots(&mut marks);
        loop {
            let Some(at) = marks.left.pop() else {
                more(&marks).into_iter().for_each(|at| marks.one(at));
                if marks.left.is_empty() {
                    break;
                }
                continue;
            };
            match &self.things[at.0 as usize] {
                Thing::Object(object) => marks.object(object),
                Thing::Variable(value) => {
                    marks.size += VARIABLE;
                    marks.value(value);
                }
                Thing::Free => {}
            }
        }
        (self.kept, self.taken) = (marks.size, 0);
        self.marks = marks.marks;
        for (at, marked) in self.marks.iter().enumerate() {
            if !marked && !matches!(self.things[at], Thing::Free) {
                self.things[at] = Thing::Free;
                self.free.push(at as u32);
            }
        }
    }
}

pub struct Marks {
    marks: Vec<bool>,
    left: Vec<Ref>,
    size: usize,
}

impl Marks {
    pub fn has(&self, at: Ref) -> bool {
        self.marks.get(at.0 as usize).is_some_and(|mark| *mark)
    }

    pub fn one(&mut self, at: Ref) {
        if let Some(mark) = self.marks.get_mut(at.0 as usize)
            && !core::mem::replace(mark, true)
        {
            self.left.push(at);
        }
    }

    pub fn value(&mut self, value: &Value) {
        match value {
            Value::Object(at) => self.one(*at),
            // Shared among all who hold it.
            Value::Text(text) => self.size += text.len() * 2 / text.holders() + 1,
            _ => {}
        }
    }

    pub fn values(&mut self, values: &[Value]) {
        self.size += size_of_val(values);
        values.iter().for_each(|value| self.value(value));
    }

    pub fn frame(&mut self, frame: &Frame) {
        self.values(&frame.values);
        self.values(&frame.given);
        [&frame.this, &frame.target].into_iter().for_each(|value| self.value(value));
        frame.caught.iter().chain(&frame.itself).chain(&frame.generator).for_each(|at| self.one(*at));
    }

    fn pairs(&mut self, pairs: &Pairs) {
        self.size += pairs.list.len() * 100;
        for (key, value) in pairs.list.iter().flatten() {
            self.value(key);
            self.value(value);
        }
    }

    fn object(&mut self, object: &Object) {
        self.size += OBJECT + object.properties.list.len() * size_of::<(Key, Property)>();
        object.parent.iter().for_each(|at| self.one(*at));
        for (_, property) in object.properties.iter() {
            match &property.held {
                Held::Value(value) => self.value(value),
                Held::Asked(get, set) => [get, set].into_iter().for_each(|value| self.value(value)),
            }
        }
        match &object.kind {
            Kind::List(values) | Kind::Each(Each::Fixed(values, _)) => self.values(values),
            Kind::Function { caught, home, fields, .. } => caught.iter().chain(home).chain(fields).for_each(|at| self.one(*at)),
            Kind::Bound { of, this, given } => {
                self.one(*of);
                self.value(this);
                self.values(given);
            }
            Kind::Proxy { target, handler, .. } => [target, handler].into_iter().for_each(|at| self.one(*at)),
            Kind::Boxed(value) => self.value(value),
            Kind::Map(pairs) | Kind::Set(pairs) => self.pairs(pairs),
            Kind::Each(Each::List(at, ..) | Each::Pairs(at, ..)) => self.one(*at),
            Kind::Each(Each::Text(text, _)) => self.size += text.len() * 2 / text.holders(),
            Kind::Generator(Generator::Waiting(frame)) => self.frame(frame),
            _ => {}
        }
    }
}
