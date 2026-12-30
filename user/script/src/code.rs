//! The steps a script is made into. They work on a pile of values, the frame's
//! own.
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::heap::Key;
use crate::text::Text;
use crate::tree::Sort;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Two {
    Add, Sub, Mul, Div, Rem, Pow, And, Or, Xor, Shl, Shr, Ushr, Eq, Ne, Same, NotSame, Less, More, LessEq, MoreEq, In, InstanceOf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum One {
    Neg, Number, Not, Flip, TypeOf, Text,
}

/// In what follows, `[a b → c]` is what is taken from the pile and put on it, the
/// last on top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    /// `[→ text]`
    Text(u32),
    Number(f64),
    Int(i32),
    Undefined,
    Empty,
    Null,
    Bool(bool),
    /// `[→ value]`, of a place, or of a variable that was caught or is one of the
    /// outer functions'. An empty one was not reached yet.
    Load(u16),
    LoadHeld(u16),
    LoadOuter(u16),
    /// `[value →]`
    Store(u16),
    StoreHeld(u16),
    StoreOuter(u16),
    /// Give a place a new variable others can hold, empty or undefined, or with what
    /// the one there has.
    Hold(u16, bool),
    HoldAgain(u16),
    /// `[→ value]`
    Global(Key),
    /// `undefined` if it is not there.
    GlobalOrNot(Key),
    StoreGlobal(Key),
    DeclareGlobal(Key),
    /// One of `let` and the like: there, but not reached yet.
    DeclareLater(Key),
    /// `[value →]`, and whether it is constant.
    DefineGlobal(Key, bool),
    /// Assigning to a constant.
    Constant(Key),
    Pop,
    PopMany(u16),
    Dup,
    Dup2,
    /// `[a b → b a]`
    Swap,
    /// `[a b c → c a b]`
    Under2,
    /// `[a b c d → d a b c]`
    Under3,
    /// `[object → value]`
    Get(Key),
    /// `[object → object value]`
    GetToo(Key),
    /// `[object key → value]`
    At,
    /// `[object key → object value]`
    AtToo,
    /// `[object key → object key]`, with the key made one.
    ToKey,
    /// `[object value → value]`
    Set(Key),
    /// `[object key value → value]`
    SetAt,
    /// `[object → done]`
    Delete(Key),
    DeleteAt,
    /// `[this key function → this value]` of the parent of where the function is at
    /// home.
    Super,
    /// `[key value → value]`, on `this`.
    SetSuper,
    One(One),
    /// `[value → number]` and more by so much.
    Step(f64),
    Two(Two),
    /// `[object → is there]`
    HasPrivate(Key),
    Jump(u32),
    /// `[value →]`
    JumpIf(bool, u32),
    /// Keep the value if it jumps, else take it away.
    JumpKeep(bool, u32),
    /// Jump and keep the value if there is one.
    JumpThere(u32),
    /// Take the value and jump if there is none, leaving `undefined`.
    JumpNone(u32),
    /// The same with what is called on below it: `[this value → undefined]`.
    JumpNone2(u32),
    NewObject,
    /// `[values… → list]`
    NewList(u32),
    /// `[list value → list]`
    Push,
    PushHole,
    /// `[list all → list]`
    PushAll,
    /// `[object value → object]`
    Define(Key),
    /// `[object key value → object]`
    DefineAt,
    /// `[object key function → object]`, whether it takes a value, and is seen.
    DefineAsked(bool, bool),
    /// `[object key function → object]`, not seen.
    DefineMethod,
    /// `[object of → object]`
    DefineAll,
    /// `[of keys… → rest]`: what `of` has besides so many keys.
    Rest(u16),
    /// `[→ function]`
    Function(u32),
    /// `[parent constructor → constructor prototype]`; whether there is a parent.
    Class(bool),
    /// `[constructor prototype function → constructor prototype]`
    Fields,
    /// `[object function → object function]`: that is where it is at home.
    Home,
    Regular(u32),
    /// `[→ list]`, always the same one.
    Texts(u32),
    /// `[this function values… → value]`
    Call(u16),
    /// `[this function list → value]`
    CallAll,
    /// `[function values… → object]`
    New(u16),
    NewAll,
    /// `[function target list → this]`, by the constructor of the parent.
    CallSuper,
    /// `[this constructor → value]`: give it the fields of the class.
    InitFields,
    /// `[value →]`, but one a derived constructor makes instead of `this` stays
    /// and jumps.
    Made(u32),
    /// `[texts and values… → text]`
    Join(u16),
    /// Of what the function was called with: one, those from there on, or all.
    Given(u16),
    GivenFrom(u16),
    GivenAll,
    This,
    Itself,
    Target,
    /// `[value →]`, ending the function.
    Return,
    Throw,
    /// From here on an error goes there, with it alone on the pile as it is now.
    Try(u32),
    EndTry,
    /// `[value kind → value kind]`, or nothing and on if it is that kind.
    Unless(i32, u32),
    /// `[value kind →]`: throw it again if it was an error.
    EndFinally,
    /// `[all → each next]`; one that waits.
    Each(bool),
    /// `[object → each next]`, its keys and those of its parents.
    EachKey,
    /// `[each next → each next answer]`: call it.
    Next,
    /// `[each next answer → each next value]`, or without a value and there if it
    /// was the last.
    NextOr(u32),
    /// `[each next → each next value]`: `undefined` if there is no more.
    NextOrNone,
    /// `[each next → each next list]`
    NextAll,
    /// `[each next →]`
    EndEach,
    /// `[value → sent]`
    Yield,
    /// `[each next sent → each next sent]`, or `[value]` and on.
    YieldAll,
    Await,
}

#[derive(Debug, Default)]
pub struct Outer {
    /// From the function around it, or from what that one has caught itself.
    pub own: bool,
    pub place: u16,
}

#[derive(Debug)]
pub struct Code {
    pub name: Text,
    pub sort: Sort,
    pub waits: bool,
    pub generates: bool,
    pub strict: bool,
    /// How many parameters have no default.
    pub length: u16,
    pub places: u16,
    pub ops: Vec<Op>,
    pub texts: Vec<Text>,
    pub regulars: Vec<(Text, Text)>,
    /// The texts of tagged templates, what they mean and as written.
    pub templates: Vec<(Vec<Option<Text>>, Vec<Text>)>,
    pub functions: Vec<Rc<Code>>,
    pub outer: Vec<Outer>,
    /// The names of its places, for what is said of them.
    pub names: Vec<(u16, Key)>,
    pub outer_names: Vec<Key>,
    /// From which step on which line.
    pub lines: Vec<(u32, u32)>,
    pub source: Rc<Source>,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug)]
pub struct Source {
    pub name: String,
    pub text: String,
}

impl Code {
    pub fn line(&self, op: usize) -> u32 {
        match self.lines.partition_point(|(from, _)| *from as usize <= op) {
            0 => 0,
            at => self.lines[at - 1].1,
        }
    }
}
