//! A tree to steps.
use alloc::format;
use alloc::rc::Rc;
use alloc::vec::Vec;

use crate::code::{Code, One, Op, Outer, Source, Two};
use crate::heap::Key as Named;
use crate::lex::{Name, Wrong};
use crate::names::{self, Names};
use crate::parse::{self, ARGUMENTS, ITSELF, TARGET, THIS};
use crate::text::Text;
use crate::tree::*;

type Done = Result<(), Wrong>;

struct Placed {
    name: Name,
    kind: Kind,
    place: u16,
    held: bool,
}

/// Where a `break`, `continue` or `return` goes, by the place of what it leaves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    To(usize),
    Return,
}

/// What is around a statement and has to be left.
enum Around {
    /// `break` ends here; whether one without a name does.
    Break { names: Vec<Name>, plain: bool, jumps: Vec<usize> },
    Continue { names: Vec<Name>, jumps: Vec<usize> },
    /// So many values on the pile.
    Pile(u16),
    /// What is gone through, with its two values.
    Each,
    Try,
    /// `finally` is to run: what for, and from where.
    Finally { exits: Vec<Exit>, jumps: Vec<usize> },
}

struct Function_ {
    ops: Vec<Op>,
    texts: Vec<Text>,
    regulars: Vec<(Text, Text)>,
    templates: Vec<(Vec<Option<Text>>, Vec<Text>)>,
    functions: Vec<Rc<Code>>,
    outer: Vec<(Name, Kind, Outer)>,
    names: Vec<(u16, Named)>,
    lines: Vec<(u32, u32)>,
    scopes: Vec<Vec<Placed>>,
    /// The next free place, and the most there were.
    next: u16,
    most: u16,
    around: Vec<Around>,
    sort: Sort,
    /// What is returned or was the last value, while something is left.
    answer: u16,
    /// Where `?.` leads to.
    chains: Vec<Vec<usize>>,
}

pub struct Compiler<'n> {
    names: &'n mut Names,
    source: Rc<Source>,
    starts: Vec<usize>,
    all: Vec<Function_>,
    /// The private names of the classes around.
    classes: Vec<(u32, Vec<Name>)>,
    /// Names of the statement that follows.
    labels: Vec<Name>,
}

enum Found {
    Place(u16, bool, Kind),
    Outer(u16, Kind),
    Global,
}

pub fn compile(name: &str, text: &str, names: &mut Names) -> Result<Rc<Code>, (Wrong, u32)> {
    let script = parse::parse(text);
    let starts: Vec<usize> = core::iter::once(0).chain(text.bytes().zip(1..).filter(|(b, _)| *b == b'\n').map(|(_, at)| at)).collect();
    let mut compiler = Compiler { names, source: Rc::new(Source { name: name.into(), text: text.into() }), starts, all: Vec::new(), classes: Vec::new(), labels: Vec::new() };
    let made = script.and_then(|script| compiler.script(&script));
    made.map_err(|wrong| {
        let line = compiler.line(wrong.at);
        (wrong, line)
    })
}

fn too_large<T>(at: usize) -> Result<T, Wrong> {
    Err(Wrong { at, why: "the script is too large".into() })
}

fn two(sign: &str) -> Option<Two> {
    Some(match sign {
        "+" => Two::Add,
        "-" => Two::Sub,
        "*" => Two::Mul,
        "/" => Two::Div,
        "%" => Two::Rem,
        "**" => Two::Pow,
        "&" => Two::And,
        "|" => Two::Or,
        "^" => Two::Xor,
        "<<" => Two::Shl,
        ">>" => Two::Shr,
        ">>>" => Two::Ushr,
        "==" => Two::Eq,
        "!=" => Two::Ne,
        "===" => Two::Same,
        "!==" => Two::NotSame,
        "<" => Two::Less,
        ">" => Two::More,
        "<=" => Two::LessEq,
        ">=" => Two::MoreEq,
        "in" => Two::In,
        "instanceof" => Two::InstanceOf,
        _ => return None,
    })
}

/// For `&&`, `||` and `??`: jump and keep what is on the pile if it is the answer.
fn keeps(sign: &str) -> Option<Op> {
    Some(match sign {
        "&&" => Op::JumpKeep(false, 0),
        "||" => Op::JumpKeep(true, 0),
        "??" => Op::JumpThere(0),
        _ => return None,
    })
}

impl Compiler<'_> {
    fn line(&self, at: usize) -> u32 {
        self.starts.partition_point(|start| *start <= at) as u32
    }

    fn now(&mut self) -> &mut Function_ {
        // One is there from the script itself on.
        self.all.last_mut().expect("a function is made")
    }

    fn put(&mut self, op: Op) -> usize {
        let ops = &mut self.now().ops;
        ops.push(op);
        ops.len() - 1
    }

    fn here(&mut self) -> u32 {
        self.now().ops.len() as u32
    }

    /// Have the jump at `at` lead here.
    fn land(&mut self, at: usize) {
        let here = self.here();
        self.lead(at, here);
    }

    fn lead(&mut self, at: usize, to: u32) {
        match &mut self.now().ops[at] {
            Op::Jump(place) | Op::JumpIf(_, place) | Op::JumpKeep(_, place) | Op::JumpThere(place) | Op::JumpNone(place) | Op::JumpNone2(place) | Op::Try(place) | Op::Unless(_, place) | Op::NextOr(place) | Op::Made(place) => *place = to,
            _ => {}
        }
    }

    fn land_all(&mut self, all: Vec<usize>) {
        all.into_iter().for_each(|at| self.land(at));
    }

    fn mark(&mut self, at: usize) {
        let line = self.line(at);
        let here = self.here();
        let lines = &mut self.now().lines;
        if lines.last().is_none_or(|(_, last)| *last != line) {
            lines.push((here, line));
        }
    }

    fn text(&mut self, text: &Text) {
        let texts = &mut self.now().texts;
        let at = texts.iter().rev().take(20).position(|known| known == text).map_or(texts.len(), |back| texts.len() - 1 - back);
        if at == texts.len() {
            texts.push(text.clone());
        }
        self.put(Op::Text(at as u32));
    }

    // Variables.

    fn place(&mut self) -> Result<u16, Wrong> {
        let now = self.now();
        let place = now.next;
        if place >= u16::MAX - 1 {
            return too_large(0);
        }
        now.next += 1;
        now.most = now.most.max(now.next);
        Ok(place)
    }

    fn enter(&mut self, scope: &Scope) -> Done {
        let mut placed = Vec::new();
        for variable in scope {
            let place = self.place()?;
            let key = self.names.of(&variable.name);
            self.now().names.push((place, key));
            let unreached = matches!(variable.kind, Kind::Let | Kind::Const | Kind::Class);
            if variable.caught {
                self.put(Op::Hold(place, unreached));
            } else if unreached {
                self.put(Op::Empty);
                self.put(Op::Store(place));
            }
            placed.push(Placed { name: variable.name.clone(), kind: variable.kind, place, held: variable.caught });
        }
        self.now().scopes.push(placed);
        Ok(())
    }

    fn leave(&mut self) {
        let now = self.now();
        let count = now.scopes.pop().map_or(0, |scope| scope.len());
        now.next -= count as u16;
    }

    fn find(&mut self, name: &str) -> Found {
        let now = self.now();
        if let Some(placed) = now.scopes.iter().rev().flat_map(|scope| scope.iter().rev()).find(|placed| *placed.name == *name) {
            return Found::Place(placed.place, placed.held, placed.kind);
        }
        self.find_outer(self.all.len() - 1, name).map_or(Found::Global, |(place, kind)| Found::Outer(place, kind))
    }

    fn find_outer(&mut self, level: usize, name: &str) -> Option<(u16, Kind)> {
        if let Some(at) = self.all[level].outer.iter().position(|(known, ..)| **known == *name) {
            return Some((at as u16, self.all[level].outer[at].1));
        }
        let around = level.checked_sub(1)?;
        let own = self.all[around].scopes.iter().rev().flat_map(|scope| scope.iter().rev()).find(|placed| *placed.name == *name).map(|placed| (placed.place, placed.kind));
        let (outer, kind) = match own {
            Some((place, kind)) => (Outer { own: true, place }, kind),
            None => {
                let (place, kind) = self.find_outer(around, name)?;
                (Outer { own: false, place }, kind)
            }
        };
        self.all[level].outer.push((name.into(), kind, outer));
        Some((self.all[level].outer.len() as u16 - 1, kind))
    }

    fn load(&mut self, name: &str) {
        let op = match self.find(name) {
            Found::Place(place, false, _) => Op::Load(place),
            Found::Place(place, true, _) => Op::LoadHeld(place),
            Found::Outer(place, _) => Op::LoadOuter(place),
            Found::Global if name == THIS => Op::This,
            Found::Global if name == TARGET || name == ITSELF => Op::Undefined,
            Found::Global => Op::Global(self.names.of(name)),
        };
        self.put(op);
    }

    /// `[value →]`; whether the variable begins with that.
    fn store(&mut self, name: &str, begins: Option<Kind>) {
        let found = self.find(name);
        let (Found::Place(_, _, kind) | Found::Outer(_, kind)) = found else {
            let key = self.names.of(name);
            self.put(if matches!(begins, Some(Kind::Let | Kind::Const | Kind::Class)) { Op::DefineGlobal(key, begins == Some(Kind::Const)) } else { Op::StoreGlobal(key) });
            return;
        };
        if begins.is_none() && kind == Kind::Const {
            let key = self.names.of(name);
            self.put(Op::Constant(key));
            return;
        }
        // A function's own name does not change.
        if begins.is_none() && kind == Kind::Own && name != THIS && name != ARGUMENTS {
            self.put(Op::Pop);
            return;
        }
        self.put(match found {
            Found::Place(place, false, _) => Op::Store(place),
            Found::Place(place, true, _) => Op::StoreHeld(place),
            Found::Outer(place, _) => Op::StoreOuter(place),
            Found::Global => Op::Pop,
        });
    }

    fn private(&mut self, name: &Name) -> Result<Named, Wrong> {
        match self.classes.iter().rev().find(|(_, names)| names.contains(name)) {
            Some((class, _)) => Ok(self.names.private(*class, name)),
            None => Err(Wrong { at: 0, why: format!("#{name} is of no class here") }),
        }
    }

    // Functions.

    fn begin(&mut self, sort: Sort) {
        self.all.push(Function_ {
            ops: Vec::new(), texts: Vec::new(), regulars: Vec::new(), templates: Vec::new(), functions: Vec::new(), outer: Vec::new(), names: Vec::new(), lines: Vec::new(), scopes: Vec::new(),
            next: 1, most: 1, around: Vec::new(), sort, answer: 0, chains: Vec::new(),
        });
    }

    fn script(&mut self, script: &parse::Script) -> Result<Rc<Code>, Wrong> {
        self.begin(Sort::Plain);
        for variable in &script.scope {
            if matches!(variable.kind, Kind::Var | Kind::Function) {
                let key = self.names.of(&variable.name);
                self.put(Op::DeclareGlobal(key));
            } else if matches!(variable.kind, Kind::Let | Kind::Const | Kind::Class) {
                let key = self.names.of(&variable.name);
                self.put(Op::DeclareLater(key));
            }
        }
        self.functions(&script.body)?;
        for statement in &script.body {
            if let What::Expr(expr) = &statement.what {
                self.mark(statement.at);
                self.expr(expr)?;
                self.put(Op::Store(0));
            } else {
                self.statement(statement)?;
            }
        }
        self.put(Op::Load(0));
        self.put(Op::Return);
        let to = self.source.text.len();
        self.end("".into(), script.strict, (false, false), 0, 0, to)
    }

    fn end(&mut self, name: Text, strict: bool, (waits, generates): (bool, bool), length: u16, from: usize, to: usize) -> Result<Rc<Code>, Wrong> {
        let Some(made) = self.all.pop() else { return too_large(from) };
        let outer_names = made.outer.iter().map(|(name, ..)| self.names.of(name)).collect();
        Ok(Rc::new(Code {
            name, sort: made.sort, waits, generates, strict, length, places: made.most, ops: made.ops, texts: made.texts, regulars: made.regulars, templates: made.templates, functions: made.functions,
            outer: made.outer.into_iter().map(|(_, _, outer)| outer).collect(), names: made.names, outer_names, lines: made.lines, source: self.source.clone(), from, to,
        }))
    }

    /// `[→ function]`
    fn function(&mut self, function: &Function, name: Option<Text>) -> Done {
        self.begin(function.sort);
        self.mark(function.from);
        self.enter(&function.scope)?;
        for variable in function.scope.iter().filter(|variable| variable.kind == Kind::Own) {
            let op = match &*variable.name {
                THIS if function.sort == Sort::Derived => Op::Empty,
                THIS => Op::This,
                TARGET => Op::Target,
                ARGUMENTS => Op::GivenAll,
                _ => Op::Itself,
            };
            self.put(op);
            self.store(&variable.name, Some(Kind::Own));
        }
        if function.sort == Sort::Constructor {
            [Op::This, Op::Itself, Op::InitFields, Op::Pop].into_iter().for_each(|op| _ = self.put(op));
        }
        for ((pattern, or), at) in function.parameters.iter().zip(0..) {
            self.put(Op::Given(at));
            self.otherwise(pattern, or.as_ref())?;
            self.assign(pattern, Some(Kind::Parameter))?;
        }
        if let Some(rest) = &function.rest {
            self.put(Op::GivenFrom(function.parameters.len() as u16));
            self.assign(rest, Some(Kind::Parameter))?;
        }
        self.functions(&function.body)?;
        self.statements(&function.body)?;
        self.put(Op::Undefined);
        self.answer();
        let length = function.parameters.iter().take_while(|(_, or)| or.is_none()).count() as u16;
        let name = name.unwrap_or_else(|| (&*function.name).into());
        let code = self.end(name, function.strict, (function.waits, function.generates), length, function.from, function.to)?;
        let functions = &mut self.now().functions;
        functions.push(code);
        let at = functions.len() as u32 - 1;
        self.put(Op::Function(at));
        Ok(())
    }

    /// `[value →]`, ending the function.
    fn answer(&mut self) {
        if self.now().sort == Sort::Derived {
            let made = self.put(Op::Made(0));
            self.load(THIS);
            self.land(made);
        }
        self.put(Op::Return);
    }

    /// The functions a block declares are there from its start on.
    fn functions(&mut self, body: &[Statement]) -> Done {
        for statement in body {
            let mut what = &statement.what;
            while let What::Label(_, inner) = what {
                what = &inner.what;
            }
            if let What::Function(function) = what {
                self.function(function, None)?;
                self.store(&function.name, Some(Kind::Function));
            }
        }
        Ok(())
    }

    // Patterns.

    /// `[value → value]`, or the default for `undefined`.
    fn otherwise(&mut self, pattern: &Pattern, or: Option<&Expr>) -> Done {
        let Some(or) = or else { return Ok(()) };
        [Op::Dup, Op::Undefined, Op::Two(Two::Same)].into_iter().for_each(|op| _ = self.put(op));
        let there = self.put(Op::JumpIf(false, 0));
        self.put(Op::Pop);
        self.for_pattern(or, pattern)?;
        self.land(there);
        Ok(())
    }

    /// `[value →]`
    fn assign(&mut self, pattern: &Pattern, begins: Option<Kind>) -> Done {
        match pattern {
            Pattern::Name(name) => self.store(name, begins),
            Pattern::Place(place) => {
                match self.target(place)? {
                    Target::Named(key) => {
                        self.put(Op::Swap);
                        self.put(Op::Set(key));
                    }
                    Target::At => {
                        self.put(Op::Under2);
                        self.put(Op::Under2);
                        self.put(Op::SetAt);
                    }
                    Target::Super => {
                        self.put(Op::Swap);
                        self.put(Op::SetSuper);
                    }
                    Target::Name => {}
                }
                self.put(Op::Pop);
            }
            Pattern::Array(parts, rest) => {
                self.put(Op::Each(false));
                for part in parts {
                    self.put(Op::NextOrNone);
                    match part {
                        None => _ = self.put(Op::Pop),
                        Some((pattern, or)) => {
                            self.otherwise(pattern, or.as_ref())?;
                            self.assign(pattern, begins)?;
                        }
                    }
                }
                if let Some(rest) = rest {
                    self.put(Op::NextAll);
                    self.assign(rest, begins)?;
                }
                self.put(Op::EndEach);
            }
            Pattern::Object(parts, rest) => {
                for (key, pattern, or) in parts {
                    self.put(Op::Dup);
                    match key {
                        Key::Expr(key) => {
                            self.expr(key)?;
                            self.put(Op::At);
                        }
                        Key::Name(name) => {
                            let key = self.names.key(name);
                            self.put(Op::Get(key));
                        }
                        Key::Private(name) => {
                            let key = self.private(name)?;
                            self.put(Op::Get(key));
                        }
                    }
                    self.otherwise(pattern, or.as_ref())?;
                    self.assign(pattern, begins)?;
                }
                if let Some(rest) = rest {
                    self.put(Op::Dup);
                    for (key, ..) in parts {
                        self.key(key)?;
                    }
                    self.put(Op::Rest(parts.len() as u16));
                    self.assign(rest, begins)?;
                } else if parts.is_empty() {
                    // Nothing cannot be taken apart.
                    self.put(Op::Dup);
                    self.put(Op::Get(names::EMPTY));
                    self.put(Op::Pop);
                }
                self.put(Op::Pop);
            }
        }
        Ok(())
    }

    /// What something is assigned to: all but the value is put on the pile.
    fn target(&mut self, place: &Expr) -> Result<Target, Wrong> {
        Ok(match place {
            Expr::Member(of, name, _) => {
                self.expr(of)?;
                Target::Named(self.names.key(name))
            }
            Expr::Private(of, name, _) => {
                self.expr(of)?;
                Target::Named(self.private(name)?)
            }
            Expr::Index(of, key, _) => {
                self.expr(of)?;
                if let Expr::Text(key) = &**key {
                    return Ok(Target::Named(self.names.key(key)));
                }
                self.expr(key)?;
                Target::At
            }
            Expr::SuperMember(key) => {
                self.expr(key)?;
                Target::Super
            }
            _ => Target::Name,
        })
    }

    // Expressions.

    /// `[→ key]`
    fn key(&mut self, key: &Key) -> Done {
        match key {
            Key::Name(name) => self.text(name),
            Key::Private(name) => {
                let key = self.private(name)?;
                let name = self.names.text(key);
                self.text(&name);
            }
            Key::Expr(key) => {
                self.expr(key)?;
                self.put(Op::ToKey);
            }
        }
        Ok(())
    }

    fn items(&mut self, items: &[Item]) -> Done {
        // Some at once, so that the pile stays small.
        let plain = items.iter().take(256).take_while(|item| matches!(item, Item::One(_))).count();
        for item in &items[..plain] {
            if let Item::One(expr) = item {
                self.expr(expr)?;
            }
        }
        self.put(Op::NewList(plain as u32));
        for item in &items[plain..] {
            match item {
                Item::One(expr) => {
                    self.expr(expr)?;
                    self.put(Op::Push);
                }
                Item::Spread(expr) => {
                    self.expr(expr)?;
                    self.put(Op::PushAll);
                }
                Item::Hole => _ = self.put(Op::PushHole),
            }
        }
        Ok(())
    }

    /// Values one by one, and how many; or a list, if that is not known.
    fn given(&mut self, items: &[Item]) -> Result<Option<u16>, Wrong> {
        if items.len() > 200 || items.iter().any(|item| !matches!(item, Item::One(_))) {
            self.items(items)?;
            return Ok(None);
        }
        for item in items {
            if let Item::One(expr) = item {
                self.expr(expr)?;
            }
        }
        Ok(Some(items.len() as u16))
    }

    /// `[→ this function]`
    fn callee(&mut self, of: &Expr) -> Done {
        match of {
            Expr::Member(of, name, maybe) => {
                self.expr(of)?;
                self.maybe(*maybe, Op::JumpNone(0));
                let key = self.names.key(name);
                self.put(Op::GetToo(key));
            }
            Expr::Private(of, name, maybe) => {
                self.expr(of)?;
                self.maybe(*maybe, Op::JumpNone(0));
                let key = self.private(name)?;
                self.put(Op::GetToo(key));
            }
            Expr::Index(of, key, maybe) => {
                self.expr(of)?;
                self.maybe(*maybe, Op::JumpNone(0));
                self.expr(key)?;
                self.put(Op::AtToo);
            }
            Expr::SuperMember(key) => {
                self.load(THIS);
                self.expr(key)?;
                self.load(ITSELF);
                self.put(Op::Super);
            }
            Expr::Group(inner) if !matches!(**inner, Expr::Chain(_)) => self.callee(inner)?,
            _ => {
                self.put(Op::Undefined);
                self.expr(of)?;
            }
        }
        Ok(())
    }

    /// One of a chain that goes on only if there is something.
    fn maybe(&mut self, maybe: bool, op: Op) {
        if maybe {
            let at = self.put(op);
            if let Some(chain) = self.now().chains.last_mut() {
                chain.push(at);
            }
        }
    }

    /// `expr`, which is called so if it has no name of its own.
    fn expr_named(&mut self, expr: &Expr, name: &Text) -> Done {
        match expr {
            Expr::Function(function) if function.name.is_empty() => self.function(function, Some(name.clone())),
            Expr::Class(class) if class.name.is_none() => self.class(class, Some(name.clone())),
            _ => self.expr(expr),
        }
    }

    fn for_pattern(&mut self, expr: &Expr, pattern: &Pattern) -> Done {
        if let Pattern::Name(name) = pattern { self.expr_named(expr, &(&**name).into()) } else { self.expr(expr) }
    }

    fn exprs(&mut self, all: &[Expr]) -> Done {
        all.iter().try_for_each(|expr| self.expr(expr))
    }

    fn expr(&mut self, expr: &Expr) -> Done {
        match expr {
            Expr::Null => _ = self.put(Op::Null),
            Expr::Bool(value) => _ = self.put(Op::Bool(*value)),
            Expr::Number(value) => {
                let int = *value as i32;
                let is = f64::from(int) == *value && (int != 0 || value.is_sign_positive());
                self.put(if is { Op::Int(int) } else { Op::Number(*value) });
            }
            Expr::Text(text) => self.text(text),
            Expr::Template(texts, exprs) => {
                let mut count = 0;
                for (at, text) in texts.iter().enumerate() {
                    if !text.is_empty() || texts.len() == 1 {
                        self.text(text);
                        count += 1;
                    }
                    if let Some(expr) = exprs.get(at) {
                        self.expr(expr)?;
                        self.put(Op::One(One::Text));
                        count += 1;
                    }
                }
                self.put(Op::Join(count));
            }
            Expr::Tagged(of, texts, exprs) => {
                self.callee(of)?;
                let templates = &mut self.now().templates;
                templates.push((texts.iter().map(|(text, _)| text.clone()).collect(), texts.iter().map(|(_, raw)| raw.clone()).collect()));
                let at = templates.len() as u32 - 1;
                self.put(Op::Texts(at));
                self.exprs(exprs)?;
                self.put(Op::Call(exprs.len() as u16 + 1));
            }
            Expr::Regular(pattern, flags) => {
                let regulars = &mut self.now().regulars;
                regulars.push((pattern.clone(), flags.clone()));
                let at = regulars.len() as u32 - 1;
                self.put(Op::Regular(at));
            }
            Expr::Name(name) if **name == *"undefined" => _ = self.put(Op::Undefined),
            Expr::Name(name) => self.load(name),
            Expr::Group(inner) => self.expr(inner)?,
            Expr::Array(items) => self.items(items)?,
            Expr::Object(parts) => self.object(parts)?,
            Expr::Function(function) => self.function(function, None)?,
            Expr::Class(class) => self.class(class, None)?,
            Expr::Unary(sign, of) => self.unary(sign, of)?,
            Expr::Step(of, before, by) => self.step(of, *before, *by)?,
            Expr::Binary(first, more) => {
                self.expr(first)?;
                for (sign, expr) in more {
                    if let Some(jump) = keeps(sign) {
                        let at = self.put(jump);
                        self.expr(expr)?;
                        self.land(at);
                    } else {
                        self.expr(expr)?;
                        self.put(Op::Two(two(sign).unwrap_or(Two::Add)));
                    }
                }
            }
            Expr::Assign(pattern, value) => match &**pattern {
                Pattern::Place(place) => {
                    let target = self.target(place)?;
                    self.expr(value)?;
                    self.put(target.set());
                }
                pattern => {
                    self.for_pattern(value, pattern)?;
                    self.put(Op::Dup);
                    self.assign(pattern, None)?;
                }
            },
            Expr::Change(sign, of, value) => self.change(sign, of, value)?,
            Expr::If(test, yes, no) => {
                self.expr(test)?;
                let other = self.put(Op::JumpIf(false, 0));
                self.expr(yes)?;
                let end = self.put(Op::Jump(0));
                self.land(other);
                self.expr(no)?;
                self.land(end);
            }
            Expr::Call(of, given, maybe) => {
                self.callee(of)?;
                self.maybe(*maybe, Op::JumpNone2(0));
                let op = self.given(given)?.map_or(Op::CallAll, Op::Call);
                self.put(op);
            }
            Expr::New(of, given) => {
                self.expr(of)?;
                let op = self.given(given)?.map_or(Op::NewAll, Op::New);
                self.put(op);
            }
            Expr::Member(of, name, maybe) => {
                self.expr(of)?;
                self.maybe(*maybe, Op::JumpNone(0));
                let key = self.names.key(name);
                self.put(Op::Get(key));
            }
            Expr::Private(of, name, maybe) => {
                self.expr(of)?;
                self.maybe(*maybe, Op::JumpNone(0));
                let key = self.private(name)?;
                self.put(Op::Get(key));
            }
            Expr::Index(of, key, maybe) => {
                self.expr(of)?;
                self.maybe(*maybe, Op::JumpNone(0));
                self.expr(key)?;
                self.put(Op::At);
            }
            Expr::Chain(inner) => {
                self.now().chains.push(Vec::new());
                self.expr(inner)?;
                let jumps = self.now().chains.pop().unwrap_or_default();
                self.land_all(jumps);
            }
            Expr::SuperMember(key) => {
                self.load(THIS);
                self.expr(key)?;
                self.load(ITSELF);
                self.put(Op::Super);
                self.put(Op::Swap);
                self.put(Op::Pop);
            }
            Expr::SuperCall(given) => {
                self.load(ITSELF);
                self.load(TARGET);
                self.items(given)?;
                self.put(Op::CallSuper);
                self.put(Op::Dup);
                self.store(THIS, Some(Kind::Own));
                self.put(Op::Dup);
                self.load(ITSELF);
                self.put(Op::InitFields);
                self.put(Op::Pop);
            }
            Expr::Sequence(all) => {
                for (at, expr) in all.iter().enumerate() {
                    if at > 0 {
                        self.put(Op::Pop);
                    }
                    self.expr(expr)?;
                }
            }
            Expr::Yield(value, all) => {
                match value {
                    Some(value) => self.expr(value)?,
                    None => _ = self.put(Op::Undefined),
                }
                if *all {
                    self.put(Op::Each(false));
                    self.put(Op::Undefined);
                    self.put(Op::YieldAll);
                } else {
                    self.put(Op::Yield);
                }
            }
            Expr::Await(value) => {
                self.expr(value)?;
                self.put(Op::Await);
            }
            Expr::PrivateIn(name, of) => {
                self.expr(of)?;
                let key = self.private(name)?;
                self.put(Op::HasPrivate(key));
            }
        }
        Ok(())
    }

    fn object(&mut self, parts: &[Part]) -> Done {
        self.put(Op::NewObject);
        for part in parts {
            match part {
                Part::Field(Key::Name(name), value) if name.is("__proto__") && !matches!(value, Expr::Function(_)) => {
                    self.put(Op::Dup);
                    self.expr(value)?;
                    self.put(Op::Set(names::PROTO));
                    self.put(Op::Pop);
                }
                Part::Field(Key::Name(name), value) => {
                    self.expr_named(value, name)?;
                    let key = self.names.key(name);
                    self.put(Op::Define(key));
                }
                Part::Field(key, value) => {
                    self.key(key)?;
                    self.expr(value)?;
                    self.put(Op::DefineAt);
                }
                Part::Get(key, function) | Part::Set(key, function) => {
                    self.key(key)?;
                    self.function(function, None)?;
                    self.put(Op::DefineAsked(matches!(part, Part::Set(..)), true));
                }
                Part::Spread(of) => {
                    self.expr(of)?;
                    self.put(Op::DefineAll);
                }
                Part::Cover(..) => return Err(Wrong { at: 0, why: "= is not expected in an object".into() }),
            }
        }
        Ok(())
    }

    fn unary(&mut self, sign: &str, of: &Expr) -> Done {
        match (sign, of) {
            ("delete", Expr::Group(inner)) => return self.unary(sign, inner),
            ("delete", Expr::Chain(inner)) => {
                self.now().chains.push(Vec::new());
                self.unary(sign, inner)?;
                let jumps = self.now().chains.pop().unwrap_or_default();
                self.land_all(jumps);
            }
            ("delete", Expr::Member(of, name, maybe)) => {
                self.expr(of)?;
                self.maybe(*maybe, Op::JumpNone(0));
                let key = self.names.key(name);
                self.put(Op::Delete(key));
            }
            ("delete", Expr::Index(of, key, maybe)) => {
                self.expr(of)?;
                self.maybe(*maybe, Op::JumpNone(0));
                self.expr(key)?;
                self.put(Op::DeleteAt);
            }
            ("delete", _) => {
                self.expr(of)?;
                self.put(Op::Pop);
                self.put(Op::Bool(true));
            }
            ("typeof", Expr::Name(name)) if matches!(self.find(name), Found::Global) && **name != *THIS => {
                let key = self.names.of(name);
                self.put(Op::GlobalOrNot(key));
                self.put(Op::One(One::TypeOf));
            }
            ("void", _) => {
                self.expr(of)?;
                self.put(Op::Pop);
                self.put(Op::Undefined);
            }
            _ => {
                self.expr(of)?;
                self.put(Op::One(match sign {
                    "-" => One::Neg,
                    "+" => One::Number,
                    "!" => One::Not,
                    "~" => One::Flip,
                    _ => One::TypeOf,
                }));
            }
        }
        Ok(())
    }

    /// `[… → … value]`, of what [`Compiler::target`] put there.
    fn read(&mut self, target: &Target, of: &Expr) {
        match target {
            Target::Name => {
                if let Expr::Name(name) = of {
                    self.load(name);
                }
            }
            Target::Named(key) => _ = self.put(Op::GetToo(*key)),
            Target::At => [Op::ToKey, Op::Dup2, Op::At].into_iter().for_each(|op| _ = self.put(op)),
            Target::Super => {
                self.put(Op::Dup);
                self.load(THIS);
                self.put(Op::Swap);
                self.load(ITSELF);
                self.put(Op::Super);
                self.put(Op::Swap);
                self.put(Op::Pop);
            }
        }
    }

    fn step(&mut self, of: &Expr, before: bool, by: f64) -> Done {
        let target = self.target(of)?;
        self.read(&target, of);
        if !before {
            self.put(Op::One(One::Number));
            self.put(Op::Dup);
            match target {
                Target::Name => {}
                Target::Named(_) | Target::Super => _ = self.put(Op::Under2),
                Target::At => _ = self.put(Op::Under3),
            }
        }
        self.put(Op::Step(by));
        if let Expr::Name(name) = of {
            if before {
                self.put(Op::Dup);
            }
            self.store(name, None);
        } else {
            self.put(target.set());
            if !before {
                self.put(Op::Pop);
            }
        }
        Ok(())
    }

    fn change(&mut self, sign: &str, of: &Expr, value: &Expr) -> Done {
        let target = self.target(of)?;
        self.read(&target, of);
        let Some(jump) = keeps(sign) else {
            self.expr(value)?;
            self.put(Op::Two(two(sign).unwrap_or(Two::Add)));
            if let Expr::Name(name) = of {
                self.put(Op::Dup);
                self.store(name, None);
            } else {
                self.put(target.set());
            }
            return Ok(());
        };
        let there = self.put(jump);
        if let Expr::Name(name) = of {
            self.expr_named(value, &(&**name).into())?;
            self.put(Op::Dup);
            self.store(name, None);
            self.land(there);
            return Ok(());
        }
        self.expr(value)?;
        self.put(target.set());
        let end = self.put(Op::Jump(0));
        self.land(there);
        if let Target::At = target {
            self.put(Op::Under2);
            self.put(Op::PopMany(2));
        } else {
            self.put(Op::Swap);
            self.put(Op::Pop);
        }
        self.land(end);
        Ok(())
    }

    /// `[→ constructor]`
    fn class(&mut self, class: &Class, name: Option<Text>) -> Done {
        let mut private: Vec<Name> = Vec::new();
        let mut note = |key: &Key| {
            if let Key::Private(name) = key {
                private.push(name.clone());
            }
        };
        for (_, member) in &class.members {
            let (Member::Method(key, _) | Member::Get(key, _) | Member::Set(key, _)) = member;
            note(key);
        }
        for statement in [&class.fields, &class.own].into_iter().flatten().flat_map(|function| &function.body) {
            if let What::Field(key, _) = &statement.what {
                note(key);
            }
        }
        let number = self.names.class();
        self.classes.push((number, private));
        self.enter(&class.scope)?;
        match &class.parent {
            Some(parent) => self.expr(parent)?,
            None => _ = self.put(Op::Empty),
        }
        let name = class.name.as_ref().map(|name| Text::from(&**name)).or(name).unwrap_or_else(|| "".into());
        match &class.constructor {
            Some(constructor) => self.function(constructor, Some(name))?,
            None => self.function(&plain_constructor(class), Some(name))?,
        }
        self.put(Op::Class(class.parent.is_some()));
        if let Some(fields) = &class.fields {
            self.function(fields, None)?;
            self.put(Op::Fields);
        }
        for (own, member) in &class.members {
            if *own {
                self.put(Op::Swap);
            }
            let (Member::Method(key, function) | Member::Get(key, function) | Member::Set(key, function)) = member;
            self.key(key)?;
            self.function(function, None)?;
            self.put(match member {
                Member::Method(..) => Op::DefineMethod,
                Member::Get(..) => Op::DefineAsked(false, false),
                Member::Set(..) => Op::DefineAsked(true, false),
            });
            if *own {
                self.put(Op::Swap);
            }
        }
        self.put(Op::Pop);
        if let Some(name) = &class.name {
            self.put(Op::Dup);
            self.store(name, Some(Kind::Const));
        }
        if let Some(own) = &class.own {
            self.put(Op::Dup);
            self.function(own, None)?;
            self.put(Op::Home);
            self.put(Op::Call(0));
            self.put(Op::Pop);
        }
        self.leave();
        self.classes.pop();
        Ok(())
    }

    // Statements.

    fn statements(&mut self, body: &[Statement]) -> Done {
        body.iter().try_for_each(|statement| self.statement(statement))
    }

    fn block(&mut self, block: &Block) -> Done {
        self.enter(&block.scope)?;
        self.functions(&block.body)?;
        self.statements(&block.body)?;
        self.leave();
        Ok(())
    }

    /// An expression whose value nobody wants.
    fn dropped(&mut self, expr: &Expr) -> Done {
        match expr {
            Expr::Step(of, _, by) => self.step(of, true, *by)?,
            _ => self.expr(expr)?,
        }
        self.put(Op::Pop);
        Ok(())
    }

    fn statement(&mut self, statement: &Statement) -> Done {
        self.mark(statement.at);
        let labels = core::mem::take(&mut self.labels);
        self.statement_in(statement, labels).map_err(|wrong| if wrong.at == 0 { Wrong { at: statement.at, ..wrong } } else { wrong })
    }

    fn statement_in(&mut self, statement: &Statement, labels: Vec<Name>) -> Done {
        match &statement.what {
            What::Empty | What::Function(_) => {}
            What::Expr(expr) => self.dropped(expr)?,
            What::Declare(kind, all) => {
                for (pattern, value) in all {
                    match value {
                        Some(value) => self.for_pattern(value, pattern)?,
                        None if *kind == Kind::Var => continue,
                        None => _ = self.put(Op::Undefined),
                    }
                    self.assign(pattern, Some(*kind))?;
                }
            }
            What::Class(class) => {
                self.class(class, None)?;
                if let Some(name) = &class.name {
                    self.store(name, Some(Kind::Class));
                }
            }
            What::Field(key, value) => {
                self.put(Op::This);
                if !matches!(key, Key::Name(_)) {
                    self.key(key)?;
                }
                match (value, key) {
                    (Some(value), Key::Name(name)) => self.expr_named(value, name)?,
                    (Some(value), _) => self.expr(value)?,
                    (None, _) => _ = self.put(Op::Undefined),
                }
                let op = if let Key::Name(name) = key { Op::Define(self.names.key(name)) } else { Op::DefineAt };
                self.put(op);
                self.put(Op::Pop);
            }
            What::Return(value) => {
                match value {
                    Some(value) => self.expr(value)?,
                    None => _ = self.put(Op::Undefined),
                }
                if self.now().around.is_empty() {
                    self.answer();
                } else {
                    let answer = self.now().answer;
                    self.put(Op::Store(answer));
                    self.exit(Exit::Return);
                }
            }
            What::If(test, yes, no) => {
                self.expr(test)?;
                let other = self.put(Op::JumpIf(false, 0));
                self.statement(yes)?;
                if let Some(no) = no {
                    let end = self.put(Op::Jump(0));
                    self.land(other);
                    self.statement(no)?;
                    self.land(end);
                } else {
                    self.land(other);
                }
            }
            What::For { scope, first, test, step, body } => {
                self.enter(scope)?;
                if let Some(first) = first {
                    self.statement(first)?;
                }
                self.begin_loop(labels);
                let start = self.here();
                let end = match test {
                    Some(test) => {
                        self.expr(test)?;
                        Some(self.put(Op::JumpIf(false, 0)))
                    }
                    None => None,
                };
                self.statement(body)?;
                self.end_turn();
                // Each turn has its own variables.
                let held: Vec<u16> = self.now().scopes.last().into_iter().flatten().filter(|placed| placed.held).map(|placed| placed.place).collect();
                held.into_iter().for_each(|place| _ = self.put(Op::HoldAgain(place)));
                if let Some(step) = step {
                    self.dropped(step)?;
                }
                self.put(Op::Jump(start));
                end.into_iter().for_each(|end| self.land(end));
                self.end_loop();
                self.leave();
            }
            What::Each { scope, declares, pattern, of, waits, all, body } => {
                self.expr(all)?;
                self.put(if *of { Op::Each(*waits) } else { Op::EachKey });
                self.now().around.push(Around::Break { names: labels.clone(), plain: true, jumps: Vec::new() });
                self.now().around.push(Around::Each);
                self.now().around.push(Around::Continue { names: labels, jumps: Vec::new() });
                let start = self.here();
                self.put(Op::Next);
                if *waits {
                    self.put(Op::Await);
                }
                let end = self.put(Op::NextOr(0));
                self.enter(scope)?;
                self.assign(pattern, *declares)?;
                self.statement(body)?;
                self.leave();
                self.end_turn();
                self.put(Op::Jump(start));
                self.now().around.pop();
                self.land(end);
                self.put(Op::PopMany(2));
                self.end_loop();
            }
            What::While(test, body) => {
                self.begin_loop(labels);
                let start = self.here();
                self.expr(test)?;
                let end = self.put(Op::JumpIf(false, 0));
                self.statement(body)?;
                self.end_turn();
                self.put(Op::Jump(start));
                self.land(end);
                self.end_loop();
            }
            What::Do(body, test) => {
                self.begin_loop(labels);
                let start = self.here();
                self.statement(body)?;
                self.end_turn();
                self.expr(test)?;
                self.put(Op::JumpIf(true, start));
                self.end_loop();
            }
            What::Break(label) => {
                let to = self.now().around.iter().rposition(|around| match (around, label) {
                    (Around::Break { names, .. }, Some(label)) => names.contains(label),
                    (Around::Break { plain, .. }, None) => *plain,
                    _ => false,
                });
                let Some(to) = to else { return Err(Wrong { at: statement.at, why: "break leaves nothing".into() }) };
                self.exit(Exit::To(to));
            }
            What::Continue(label) => {
                let to = self.now().around.iter().rposition(|around| match around {
                    Around::Continue { names, .. } => label.as_ref().is_none_or(|label| names.contains(label)),
                    _ => false,
                });
                let Some(to) = to else { return Err(Wrong { at: statement.at, why: "continue is in no loop".into() }) };
                self.exit(Exit::To(to));
            }
            What::Throw(value) => {
                self.expr(value)?;
                self.put(Op::Throw);
            }
            What::Try { body, catch, finally } => self.try_(body, catch.as_ref(), finally.as_ref())?,
            What::Switch { on, scope, cases } => {
                self.expr(on)?;
                let place = self.place()?;
                self.put(Op::Store(place));
                self.enter(scope)?;
                for case in cases {
                    self.functions(&case.body)?;
                }
                self.now().around.push(Around::Break { names: labels, plain: true, jumps: Vec::new() });
                let mut to = Vec::new();
                for case in cases {
                    if let Some(test) = &case.test {
                        self.put(Op::Load(place));
                        self.expr(test)?;
                        self.put(Op::Two(Two::Same));
                        to.push(self.put(Op::JumpIf(true, 0)));
                    }
                }
                let other = self.put(Op::Jump(0));
                let mut to = to.into_iter();
                let mut had_default = false;
                for case in cases {
                    let jump = if case.test.is_some() { to.next() } else { None };
                    had_default |= case.test.is_none();
                    self.land(jump.unwrap_or(other));
                    self.statements(&case.body)?;
                }
                if !had_default {
                    self.land(other);
                }
                self.end_loop();
                self.leave();
                self.now().next -= 1;
            }
            What::Block(block) => self.labelled(labels, |c| c.block(block))?,
            What::Label(name, inner) => {
                let mut labels = labels;
                labels.push(name.clone());
                if matches!(inner.what, What::For { .. } | What::Each { .. } | What::While(..) | What::Do(..) | What::Label(..) | What::Switch { .. } | What::Block(_)) {
                    self.labels = labels;
                    self.statement(inner)?;
                } else {
                    self.labelled(labels, |c| c.statement(inner))?;
                }
            }
        }
        Ok(())
    }

    fn labelled(&mut self, labels: Vec<Name>, inner: impl FnOnce(&mut Self) -> Done) -> Done {
        if labels.is_empty() {
            return inner(self);
        }
        self.now().around.push(Around::Break { names: labels, plain: false, jumps: Vec::new() });
        inner(self)?;
        self.end_loop();
        Ok(())
    }

    fn begin_loop(&mut self, labels: Vec<Name>) {
        self.now().around.push(Around::Break { names: labels.clone(), plain: true, jumps: Vec::new() });
        self.now().around.push(Around::Continue { names: labels, jumps: Vec::new() });
    }

    /// `continue` leads here.
    fn end_turn(&mut self) {
        if let Some(Around::Continue { jumps, .. }) = self.now().around.pop() {
            self.land_all(jumps);
        }
    }

    /// `break` leads here.
    fn end_loop(&mut self) {
        if let Some(Around::Break { jumps, .. }) = self.now().around.pop() {
            self.land_all(jumps);
        }
    }

    /// Leave all up to where `exit` goes.
    fn exit(&mut self, exit: Exit) {
        let last = if let Exit::To(to) = exit { to + 1 } else { 0 };
        for at in (last..self.now().around.len()).rev() {
            match &mut self.now().around[at] {
                Around::Break { .. } | Around::Continue { .. } => {}
                Around::Pile(count) => {
                    let count = *count;
                    self.put(Op::PopMany(count));
                }
                Around::Each => _ = self.put(Op::EndEach),
                Around::Try => _ = self.put(Op::EndTry),
                Around::Finally { exits, .. } => {
                    // Its end goes on from there.
                    let kind = exits.iter().position(|known| *known == exit).unwrap_or_else(|| {
                        exits.push(exit);
                        exits.len() - 1
                    });
                    self.put(Op::EndTry);
                    self.put(Op::Undefined);
                    self.put(Op::Int(kind as i32 + 2));
                    let jump = self.put(Op::Jump(0));
                    if let Around::Finally { jumps, .. } = &mut self.now().around[at] {
                        jumps.push(jump);
                    }
                    return;
                }
            }
        }
        match exit {
            Exit::Return => {
                let answer = self.now().answer;
                self.put(Op::Load(answer));
                self.answer();
            }
            Exit::To(to) => {
                let jump = self.put(Op::Jump(0));
                if let Around::Break { jumps, .. } | Around::Continue { jumps, .. } = &mut self.now().around[to] {
                    jumps.push(jump);
                }
            }
        }
    }

    fn try_(&mut self, body: &Block, catch: Option<&(Scope, Option<Pattern>, Block)>, finally: Option<&Block>) -> Done {
        let Some(finally) = finally else { return self.try_catch(body, catch) };
        let start = self.put(Op::Try(0));
        self.now().around.push(Around::Finally { exits: Vec::new(), jumps: Vec::new() });
        self.try_catch(body, catch)?;
        self.put(Op::EndTry);
        self.put(Op::Undefined);
        self.put(Op::Int(0));
        let on = self.put(Op::Jump(0));
        self.land(start);
        self.put(Op::Int(1));
        self.land(on);
        let Some(Around::Finally { exits, jumps }) = self.now().around.pop() else { return Ok(()) };
        self.land_all(jumps);
        self.now().around.push(Around::Pile(2));
        self.block(finally)?;
        self.now().around.pop();
        for (exit, kind) in exits.into_iter().zip(2..) {
            let next = self.put(Op::Unless(kind, 0));
            self.exit(exit);
            self.land(next);
        }
        self.put(Op::EndFinally);
        Ok(())
    }

    fn try_catch(&mut self, body: &Block, catch: Option<&(Scope, Option<Pattern>, Block)>) -> Done {
        let Some((scope, pattern, block)) = catch else { return self.block(body) };
        let start = self.put(Op::Try(0));
        self.now().around.push(Around::Try);
        self.block(body)?;
        self.now().around.pop();
        self.put(Op::EndTry);
        let end = self.put(Op::Jump(0));
        self.land(start);
        self.enter(scope)?;
        match pattern {
            Some(pattern) => self.assign(pattern, Some(Kind::Let))?,
            None => _ = self.put(Op::Pop),
        }
        self.block(block)?;
        self.leave();
        self.land(end);
        Ok(())
    }
}

/// What stands for the place that is assigned to.
enum Target {
    /// A variable: nothing is on the pile.
    Name,
    /// `[object]`
    Named(Named),
    /// `[object key]`
    At,
    /// `[key]`
    Super,
}

impl Target {
    fn set(&self) -> Op {
        match self {
            Self::Named(key) => Op::Set(*key),
            Self::At => Op::SetAt,
            _ => Op::SetSuper,
        }
    }
}

/// `constructor(...given) { super(...given); }`, or one that does nothing.
fn plain_constructor(class: &Class) -> Function {
    let own = |name: &str| Variable { name: name.into(), kind: Kind::Own, caught: false };
    let given: Name = "given".into();
    let derived = class.parent.is_some();
    let call = || Statement { at: class.from, what: What::Expr(Expr::SuperCall(alloc::vec![Item::Spread(Expr::Name("given".into()))])) };
    Function {
        name: "".into(), sort: if derived { Sort::Derived } else { Sort::Constructor }, waits: false, generates: false, strict: true, parameters: Vec::new(),
        rest: derived.then(|| Pattern::Name(given.clone())),
        scope: if derived { alloc::vec![Variable { name: given, kind: Kind::Parameter, caught: false }, own(THIS), own(ITSELF), own(TARGET)] } else { Scope::new() },
        body: if derived { alloc::vec![call()] } else { Vec::new() }, from: class.from, to: class.to,
    }
}
