//! A script as a tree.
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;

pub use crate::lex::Name;
use crate::text::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Var,
    Let,
    Const,
    Class,
    Function,
    Parameter,
    /// A function's own name, `this` and the function itself, for those that ask.
    Own,
}

#[derive(Clone, Debug)]
pub struct Variable {
    pub name: Name,
    pub kind: Kind,
    /// Whether a function in it uses it.
    pub caught: bool,
}

pub type Scope = Vec<Variable>;

#[derive(Debug)]
pub enum Key {
    Name(Text),
    Private(Name),
    Expr(Expr),
}

#[derive(Debug)]
pub enum Item {
    One(Expr),
    Spread(Expr),
    Hole,
}

#[derive(Debug)]
pub enum Part {
    Field(Key, Expr),
    Get(Key, Rc<Function>),
    Set(Key, Rc<Function>),
    Spread(Expr),
    /// `{a = 1}`, which only means something in a pattern.
    Cover(Name, Expr),
}

#[derive(Debug)]
pub enum Expr {
    Null,
    Bool(bool),
    Number(f64),
    Text(Text),
    Template(Vec<Text>, Vec<Expr>),
    Tagged(Box<Expr>, Vec<(Option<Text>, Text)>, Vec<Expr>),
    Regular(Text, Text),
    Name(Name),
    Array(Vec<Item>),
    Object(Vec<Part>),
    Function(Rc<Function>),
    Class(Box<Class>),
    Unary(&'static str, Box<Expr>),
    /// `++` or `--`: before or behind, by how much.
    Step(Box<Expr>, bool, f64),
    /// From left to right: `a + b - c`, and `&&`, `||` and `??` too.
    Binary(Box<Expr>, Vec<(&'static str, Expr)>),
    Assign(Box<Pattern>, Box<Expr>),
    /// `+=` and the like, by the sign without its `=`.
    Change(&'static str, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    /// Whether it is `?.(`.
    Call(Box<Expr>, Vec<Item>, bool),
    New(Box<Expr>, Vec<Item>),
    Member(Box<Expr>, Text, bool),
    Private(Box<Expr>, Name, bool),
    Index(Box<Expr>, Box<Expr>, bool),
    /// Where the `?.` in it lead to.
    Chain(Box<Expr>),
    SuperMember(Box<Expr>),
    SuperCall(Vec<Item>),
    Sequence(Vec<Expr>),
    Yield(Option<Box<Expr>>, bool),
    Await(Box<Expr>),
    PrivateIn(Name, Box<Expr>),
    /// One in brackets: `(a, b)` before `=>` was not one, and `(a) = 1` is.
    Group(Box<Expr>),
}

#[derive(Debug)]
pub enum Pattern {
    Name(Name),
    Place(Expr),
    Array(Vec<Option<(Pattern, Option<Expr>)>>, Option<Box<Pattern>>),
    Object(Vec<(Key, Pattern, Option<Expr>)>, Option<Box<Pattern>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Plain,
    Arrow,
    Method,
    Constructor,
    /// Of a class that extends another.
    Derived,
}

#[derive(Debug)]
pub struct Function {
    pub name: Name,
    pub sort: Sort,
    pub waits: bool,
    pub generates: bool,
    pub strict: bool,
    pub parameters: Vec<(Pattern, Option<Expr>)>,
    pub rest: Option<Pattern>,
    pub scope: Scope,
    pub body: Vec<Statement>,
    /// Where it is written.
    pub from: usize,
    pub to: usize,
}

#[derive(Debug)]
pub enum Member {
    Method(Key, Rc<Function>),
    Get(Key, Rc<Function>),
    Set(Key, Rc<Function>),
}

#[derive(Debug)]
pub struct Class {
    pub name: Option<Name>,
    /// Its own name, inside.
    pub scope: Scope,
    pub parent: Option<Expr>,
    pub constructor: Option<Rc<Function>>,
    /// Whether it is the class's own.
    pub members: Vec<(bool, Member)>,
    /// What gives a new object its fields, and the class its own: functions whose
    /// statements are assignments.
    pub fields: Option<Rc<Function>>,
    pub own: Option<Rc<Function>>,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug)]
pub struct Case {
    pub test: Option<Expr>,
    pub body: Vec<Statement>,
}

#[derive(Debug)]
pub struct Block {
    pub scope: Scope,
    pub body: Vec<Statement>,
}

#[derive(Debug)]
pub struct Statement {
    pub at: usize,
    pub what: What,
}

#[derive(Debug)]
pub enum What {
    Empty,
    Expr(Expr),
    Declare(Kind, Vec<(Pattern, Option<Expr>)>),
    Function(Rc<Function>),
    Class(Box<Class>),
    /// `this.key = value` of a class's fields, not as an assignment but a definition.
    Field(Key, Option<Expr>),
    Return(Option<Expr>),
    If(Expr, Box<Statement>, Option<Box<Statement>>),
    For { scope: Scope, first: Option<Box<Statement>>, test: Option<Expr>, step: Option<Expr>, body: Box<Statement> },
    /// `for` with `in` or `of`: what is declared, if anything is.
    Each { scope: Scope, declares: Option<Kind>, pattern: Pattern, of: bool, waits: bool, all: Expr, body: Box<Statement> },
    While(Expr, Box<Statement>),
    Do(Box<Statement>, Expr),
    Break(Option<Name>),
    Continue(Option<Name>),
    Throw(Expr),
    Try { body: Block, catch: Option<(Scope, Option<Pattern>, Block)>, finally: Option<Block> },
    Switch { on: Expr, scope: Scope, cases: Vec<Case> },
    Block(Block),
    Label(Name, Box<Statement>),
}
