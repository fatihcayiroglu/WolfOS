//! Words to a tree. On the way each scope learns what it declares and which of
//! that a function in it uses, so that only these have to outlive their block.
use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::lex::{Lexer, Token, Word, Wrong};
use crate::text::Text;
use crate::tree::*;

/// How deep parts may lie in each other: this is read by recursion.
pub const DEEPEST: usize = 150;
/// How many `.a.b().c` may follow each other.
const LONGEST_CHAIN: usize = 250;

/// Names no variable can have.
const RESERVED: [&str; 37] = [
    "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "enum", "export", "extends", "false", "finally", "for", "function", "if", "import", "in",
    "instanceof", "new", "null", "return", "super", "switch", "this", "throw", "true", "try", "typeof", "var", "void", "while", "with", "let",
];
/// What a function gives itself, if it asks: `this`, the function itself and what
/// `new` was used on. The last two cannot be written.
pub const THIS: &str = "this";
pub const ITSELF: &str = "%self";
pub const TARGET: &str = "%target";
pub const ARGUMENTS: &str = "arguments";

type Got<T> = Result<T, Wrong>;

#[derive(Default)]
struct Open {
    function: bool,
    variables: Scope,
    used: BTreeSet<Name>,
    /// What functions in it use.
    caught: BTreeSet<Name>,
}

#[derive(Clone, Copy, Default)]
struct Within {
    waits: bool,
    generates: bool,
    strict: bool,
}

struct Parser<'t> {
    lexer: Lexer<'t>,
    token: Token,
    /// Where the word before ended.
    end: usize,
    open: Vec<Open>,
    within: Within,
    deep: usize,
    /// Where a `(` does not begin an arrow function's parameters.
    no_arrow: BTreeSet<usize>,
    /// `in` ends an expression at the start of a `for`.
    no_in: bool,
}

pub struct Script {
    pub scope: Scope,
    pub body: Vec<Statement>,
    pub strict: bool,
}

pub fn parse(text: &str) -> Got<Script> {
    let lexer = Lexer { text };
    let token = lexer.next(0)?;
    let mut parser = Parser { lexer, token, end: 0, open: Vec::new(), within: Within::default(), deep: 0, no_arrow: BTreeSet::new(), no_in: false };
    parser.open.push(Open { function: true, ..Open::default() });
    parser.within.strict = parser.is_strict();
    let mut body = Vec::new();
    while parser.token.word != Word::End {
        body.push(parser.statement()?);
    }
    let strict = parser.within.strict;
    Ok(Script { scope: parser.open.pop().map(|open| open.variables).unwrap_or_default(), body, strict })
}

fn strength(sign: &str) -> u8 {
    match sign {
        "??" => 1,
        "||" => 2,
        "&&" => 3,
        "|" => 4,
        "^" => 5,
        "&" => 6,
        "==" | "!=" | "===" | "!==" => 7,
        "<" | ">" | "<=" | ">=" | "instanceof" | "in" => 8,
        "<<" | ">>" | ">>>" => 9,
        "+" | "-" => 10,
        "*" | "/" | "%" => 11,
        "**" => 12,
        _ => 0,
    }
}

impl<'t> Parser<'t> {
    // Words.

    fn wrong<T>(&self, why: impl Into<String>) -> Got<T> {
        Err(Wrong { at: self.token.from, why: why.into() })
    }

    fn unexpected<T>(&self) -> Got<T> {
        let word = &self.lexer.text[self.token.from..self.token.to];
        if word.is_empty() { self.wrong("the script ends too early") } else { self.wrong(format!("{} is not expected here", word.chars().take(30).collect::<String>())) }
    }

    fn step(&mut self) -> Got<Token> {
        let next = self.lexer.next(self.token.to)?;
        self.end = self.token.to;
        Ok(core::mem::replace(&mut self.token, next))
    }

    fn is(&self, sign: &str) -> bool {
        matches!(self.token.word, Word::Sign(own) if own == sign)
    }

    fn is_word(&self, name: &str) -> bool {
        matches!(&self.token.word, Word::Name(own, false) if **own == *name)
    }

    fn eat(&mut self, sign: &str) -> Got<bool> {
        let is = self.is(sign);
        if is {
            self.step()?;
        }
        Ok(is)
    }

    fn eat_word(&mut self, name: &str) -> Got<bool> {
        let is = self.is_word(name);
        if is {
            self.step()?;
        }
        Ok(is)
    }

    fn need(&mut self, sign: &str) -> Got<()> {
        if self.eat(sign)? { Ok(()) } else { self.unexpected() }
    }

    /// What comes behind the word that is looked at.
    fn peek(&self) -> Got<Token> {
        self.lexer.next(self.token.to)
    }

    fn end_statement(&mut self) -> Got<()> {
        if self.eat(";")? || self.token.broken || self.is("}") || self.token.word == Word::End { Ok(()) } else { self.unexpected() }
    }

    fn deeper<T>(&mut self, read: impl FnOnce(&mut Self) -> Got<T>) -> Got<T> {
        if self.deep >= DEEPEST {
            return self.wrong("the script is too deep");
        }
        self.deep += 1;
        let read = read(self);
        self.deep -= 1;
        read
    }

    fn is_strict(&self) -> bool {
        self.within.strict || matches!(&self.token.word, Word::Text(text) if text.is("use strict"))
    }

    // Names.

    fn enter(&mut self, function: bool) {
        self.open.push(Open { function, ..Open::default() });
    }

    fn uses(&mut self, name: &Name) {
        if let Some(open) = self.open.last_mut() {
            open.used.insert(name.clone());
        }
    }

    fn declare(&mut self, name: Name, kind: Kind) -> Got<()> {
        let top = self.open.len() == 1;
        let hoisted = matches!(kind, Kind::Var | Kind::Function);
        let place = if hoisted { self.open.iter().rposition(|open| open.function) } else { self.open.len().checked_sub(1) }.unwrap_or(0);
        let variables = &mut self.open[place].variables;
        match variables.iter().find(|variable| variable.name == name) {
            Some(had) if !top && (!hoisted || matches!(had.kind, Kind::Let | Kind::Const | Kind::Class)) && kind != Kind::Parameter => self.wrong(format!("{name} is declared twice")),
            Some(_) => Ok(()),
            None => {
                variables.push(Variable { name, kind, caught: false });
                Ok(())
            }
        }
    }

    fn leave(&mut self) -> Scope {
        let Some(mut open) = self.open.pop() else { return Scope::new() };
        for variable in &mut open.variables {
            variable.caught = open.caught.remove(&variable.name);
            open.used.remove(&variable.name);
        }
        if let Some(outer) = self.open.last_mut() {
            if open.function {
                outer.caught.append(&mut open.used);
            } else {
                outer.used.append(&mut open.used);
            }
            outer.caught.append(&mut open.caught);
        }
        open.variables
    }

    /// End a function that is no arrow, which has its own of some names.
    fn leave_function(&mut self, arrow: bool, own: Option<&Name>) -> Scope {
        if let Some(open) = self.open.last_mut().filter(|_| !arrow) {
            let names = [THIS, ITSELF, TARGET, ARGUMENTS].map(Name::from);
            for name in names.iter().chain(own) {
                if (open.used.contains(name) || open.caught.contains(name)) && !open.variables.iter().any(|variable| variable.name == *name) {
                    open.variables.push(Variable { name: name.clone(), kind: Kind::Own, caught: false });
                }
            }
        }
        self.leave()
    }

    fn may_name(&self, name: &str) -> bool {
        !RESERVED.contains(&name) && !(name == "yield" && (self.within.generates || self.within.strict)) && !(name == "await" && self.within.waits) || (name == "let" && !self.within.strict)
    }

    fn name(&mut self) -> Got<Name> {
        match &self.token.word {
            Word::Name(name, _) if self.may_name(name) => {
                let name = name.clone();
                self.step()?;
                Ok(name)
            }
            _ => self.unexpected(),
        }
    }

    /// Any name, also one with a meaning.
    fn any_name(&mut self) -> Got<Name> {
        match self.step()?.word {
            Word::Name(name, _) => Ok(name),
            _ => self.unexpected(),
        }
    }

    // Patterns.

    /// What a declaration declares.
    fn binding(&mut self, kind: Kind) -> Got<Pattern> {
        self.deeper(|p| p.binding_in(kind))
    }

    fn binding_in(&mut self, kind: Kind) -> Got<Pattern> {
        if self.eat("[")? {
            let (mut parts, mut rest) = (Vec::new(), None);
            while !self.eat("]")? {
                if self.eat(",")? {
                    parts.push(None);
                    continue;
                }
                if self.eat("...")? {
                    rest = Some(Box::new(self.binding(kind)?));
                    self.need("]")?;
                    break;
                }
                parts.push(Some(self.binding_or(kind)?));
                if !self.is("]") {
                    self.need(",")?;
                }
            }
            return Ok(Pattern::Array(parts, rest));
        }
        if self.eat("{")? {
            let (mut parts, mut rest) = (Vec::new(), None);
            while !self.eat("}")? {
                if self.eat("...")? {
                    rest = Some(Box::new(self.binding(kind)?));
                    self.eat(",")?;
                    self.need("}")?;
                    break;
                }
                let short = match &self.token.word {
                    Word::Name(name, _) if self.may_name(name) => Some(name.clone()),
                    _ => None,
                };
                let key = self.key()?;
                let (pattern, or) = if self.eat(":")? {
                    self.binding_or(kind)?
                } else {
                    let Some(name) = short else { return self.unexpected() };
                    self.declare(name.clone(), kind)?;
                    self.uses(&name);
                    (Pattern::Name(name), self.otherwise()?)
                };
                parts.push((key, pattern, or));
                if !self.is("}") {
                    self.need(",")?;
                }
            }
            return Ok(Pattern::Object(parts, rest));
        }
        let name = self.name()?;
        self.declare(name.clone(), kind)?;
        self.uses(&name);
        Ok(Pattern::Name(name))
    }

    fn otherwise(&mut self) -> Got<Option<Expr>> {
        if self.eat("=")? { self.with_in(Self::assignment).map(Some) } else { Ok(None) }
    }

    fn binding_or(&mut self, kind: Kind) -> Got<(Pattern, Option<Expr>)> {
        Ok((self.binding(kind)?, self.otherwise()?))
    }

    /// What was read as an expression, as what is assigned to.
    fn target(&self, expr: Expr) -> Got<Pattern> {
        let with_default = |expr: Expr| -> Got<(Pattern, Option<Expr>)> {
            match expr {
                Expr::Assign(pattern, value) => Ok((*pattern, Some(*value))),
                other => Ok((self.target(other)?, None)),
            }
        };
        Ok(match expr {
            Expr::Name(name) if *name != *THIS && !name.starts_with('%') => Pattern::Name(name),
            Expr::Group(inner) if matches!(*inner, Expr::Name(_) | Expr::Member(..) | Expr::Index(..) | Expr::Private(..) | Expr::Group(_)) => self.target(*inner)?,
            place @ (Expr::Member(_, _, false) | Expr::Index(_, _, false) | Expr::Private(_, _, false) | Expr::SuperMember(_)) => Pattern::Place(place),
            Expr::Array(items) => {
                let (mut parts, mut rest) = (Vec::new(), None);
                for item in items {
                    match item {
                        _ if rest.is_some() => return self.wrong("something comes after the rest"),
                        Item::Hole => parts.push(None),
                        Item::One(expr) => parts.push(Some(with_default(expr)?)),
                        Item::Spread(expr) => rest = Some(Box::new(self.target(expr)?)),
                    }
                }
                Pattern::Array(parts, rest)
            }
            Expr::Object(fields) => {
                let (mut parts, mut rest) = (Vec::new(), None);
                for field in fields {
                    match field {
                        Part::Field(key, expr) => {
                            let (pattern, or) = with_default(expr)?;
                            parts.push((key, pattern, or));
                        }
                        Part::Cover(name, or) => parts.push((Key::Name((&*name).into()), Pattern::Name(name), Some(or))),
                        Part::Spread(expr) => rest = Some(Box::new(self.target(expr)?)),
                        Part::Get(..) | Part::Set(..) => return self.wrong("this cannot be assigned to"),
                    }
                }
                Pattern::Object(parts, rest)
            }
            _ => return self.wrong("this cannot be assigned to"),
        })
    }

    // Expressions.

    fn with_in<T>(&mut self, read: impl FnOnce(&mut Self) -> Got<T>) -> Got<T> {
        let before = core::mem::take(&mut self.no_in);
        let read = read(self);
        self.no_in = before;
        read
    }

    fn expression(&mut self) -> Got<Expr> {
        let first = self.assignment()?;
        if !self.is(",") {
            return Ok(first);
        }
        let mut all = alloc::vec![first];
        while self.eat(",")? {
            all.push(self.assignment()?);
        }
        Ok(Expr::Sequence(all))
    }

    fn assignment(&mut self) -> Got<Expr> {
        self.deeper(Self::assignment_in)
    }

    fn assignment_in(&mut self) -> Got<Expr> {
        if self.is_word("yield") && self.within.generates {
            self.step()?;
            if self.eat("*")? {
                return Ok(Expr::Yield(Some(Box::new(self.assignment()?)), true));
            }
            let nothing = self.token.broken || self.token.word == Word::End || [")", "]", "}", ",", ";", ":"].iter().any(|sign| self.is(sign)) || self.is_word("in") || self.is_word("of");
            return Ok(Expr::Yield(if nothing { None } else { Some(Box::new(self.assignment()?)) }, false));
        }
        if let Some(arrow) = self.arrow()? {
            return Ok(arrow);
        }
        let left = self.conditional()?;
        let Word::Sign(sign) = self.token.word else { return Ok(left) };
        if sign == "=" {
            let target = self.target(left)?;
            self.step()?;
            return Ok(Expr::Assign(Box::new(target), Box::new(self.assignment()?)));
        }
        if sign.len() >= 2 && sign.ends_with('=') && strength(&sign[..sign.len() - 1]) > 0 && strength(sign) == 0 {
            let left = match self.target(left)? {
                Pattern::Name(name) => Expr::Name(name),
                Pattern::Place(place) => place,
                _ => return self.wrong("this cannot be assigned to"),
            };
            self.step()?;
            return Ok(Expr::Change(&sign[..sign.len() - 1], Box::new(left), Box::new(self.assignment()?)));
        }
        Ok(left)
    }

    fn conditional(&mut self) -> Got<Expr> {
        let test = self.binary(1)?;
        if !self.eat("?")? {
            return Ok(test);
        }
        let yes = self.with_in(Self::assignment)?;
        self.need(":")?;
        Ok(Expr::If(Box::new(test), Box::new(yes), Box::new(self.assignment()?)))
    }

    fn sign(&self) -> &'static str {
        match &self.token.word {
            Word::Sign(sign) => sign,
            Word::Name(name, false) if **name == *"instanceof" => "instanceof",
            Word::Name(name, false) if **name == *"in" && !self.no_in => "in",
            _ => "",
        }
    }

    fn binary(&mut self, least: u8) -> Got<Expr> {
        let mut left = if let Word::Private(name) = &self.token.word {
            let name = name.clone();
            self.step()?;
            if self.sign() != "in" || least > strength("in") {
                return self.unexpected();
            }
            self.step()?;
            Expr::PrivateIn(name, Box::new(self.binary(strength("in") + 1)?))
        } else {
            self.unary()?
        };
        loop {
            let sign = self.sign();
            let strong = strength(sign);
            if strong == 0 || strong < least {
                return Ok(left);
            }
            if sign == "**" && matches!(left, Expr::Unary(..)) {
                return self.unexpected();
            }
            self.step()?;
            // `**` goes from right to left.
            let right = self.deeper(|p| p.binary(if sign == "**" { strong } else { strong + 1 }))?;
            match &mut left {
                Expr::Binary(_, more) => more.push((sign, right)),
                _ => left = Expr::Binary(Box::new(left), alloc::vec![(sign, right)]),
            }
        }
    }

    fn unary(&mut self) -> Got<Expr> {
        let sign = match &self.token.word {
            Word::Sign(sign @ ("+" | "-" | "!" | "~" | "++" | "--")) => *sign,
            Word::Name(name, false) => match &**name {
                "typeof" => "typeof",
                "void" => "void",
                "delete" => "delete",
                "await" if self.within.waits => "await",
                _ => "",
            },
            _ => "",
        };
        if sign.is_empty() {
            return self.postfix();
        }
        self.step()?;
        let of = self.deeper(Self::unary)?;
        Ok(match sign {
            "++" | "--" => self.stepped(of, true, sign)?,
            "await" => Expr::Await(Box::new(of)),
            _ => Expr::Unary(sign, Box::new(of)),
        })
    }

    fn stepped(&self, of: Expr, before: bool, sign: &str) -> Got<Expr> {
        let of = match self.target(of)? {
            Pattern::Name(name) => Expr::Name(name),
            Pattern::Place(place) => place,
            _ => return self.wrong("this cannot be assigned to"),
        };
        Ok(Expr::Step(Box::new(of), before, if sign == "++" { 1.0 } else { -1.0 }))
    }

    fn postfix(&mut self) -> Got<Expr> {
        let of = self.call()?;
        for sign in ["++", "--"] {
            if self.is(sign) && !self.token.broken {
                self.step()?;
                return self.stepped(of, false, sign);
            }
        }
        Ok(of)
    }

    fn arguments(&mut self) -> Got<Vec<Item>> {
        self.need("(")?;
        self.items(")")
    }

    /// Items up to `end`, whose beginning was read.
    fn items(&mut self, end: &str) -> Got<Vec<Item>> {
        self.with_in(|p| {
            let mut items = Vec::new();
            while !p.eat(end)? {
                if end == "]" && p.eat(",")? {
                    items.push(Item::Hole);
                    continue;
                }
                items.push(if p.eat("...")? { Item::Spread(p.assignment()?) } else { Item::One(p.assignment()?) });
                if !p.is(end) {
                    p.need(",")?;
                }
            }
            Ok(items)
        })
    }

    fn call(&mut self) -> Got<Expr> {
        let mut expr = if self.is_word("new") { self.new_expression()? } else { self.primary()? };
        let mut optional = false;
        for links in 0.. {
            if links > LONGEST_CHAIN {
                return self.wrong("the script is too deep");
            }
            let maybe = self.eat("?.")?;
            optional |= maybe;
            expr = if self.is("(") {
                Expr::Call(Box::new(expr), self.arguments()?, maybe)
            } else if self.is("[") {
                self.step()?;
                let key = self.with_in(Self::expression)?;
                self.need("]")?;
                Expr::Index(Box::new(expr), Box::new(key), maybe)
            } else if maybe || self.is(".") {
                if !maybe {
                    self.step()?;
                }
                self.member(expr, maybe)?
            } else if matches!(self.token.word, Word::Template(..)) {
                let (texts, exprs) = self.template()?;
                Expr::Tagged(Box::new(expr), texts, exprs)
            } else {
                break;
            };
        }
        Ok(if optional { Expr::Chain(Box::new(expr)) } else { expr })
    }

    fn member(&mut self, of: Expr, maybe: bool) -> Got<Expr> {
        match self.step()?.word {
            Word::Name(name, _) => Ok(Expr::Member(Box::new(of), (&*name).into(), maybe)),
            Word::Private(name) => Ok(Expr::Private(Box::new(of), name, maybe)),
            _ => self.unexpected(),
        }
    }

    fn new_expression(&mut self) -> Got<Expr> {
        self.step()?;
        if self.eat(".")? {
            if !self.eat_word("target")? {
                return self.unexpected();
            }
            let name = Name::from(TARGET);
            self.uses(&name);
            return Ok(Expr::Name(name));
        }
        let mut of = if self.is_word("new") { self.deeper(Self::new_expression)? } else { self.primary()? };
        loop {
            of = if self.eat(".")? {
                self.member(of, false)?
            } else if self.eat("[")? {
                let key = self.with_in(Self::expression)?;
                self.need("]")?;
                Expr::Index(Box::new(of), Box::new(key), false)
            } else {
                break;
            };
        }
        let given = if self.is("(") { self.arguments()? } else { Vec::new() };
        Ok(Expr::New(Box::new(of), given))
    }

    /// A template's parts, and what is between them.
    fn template(&mut self) -> Got<(Vec<(Option<Text>, Text)>, Vec<Expr>)> {
        let (mut texts, mut exprs) = (Vec::new(), Vec::new());
        loop {
            let Word::Template(text, raw, last) = &self.token.word else { return self.unexpected() };
            let last = *last;
            texts.push((text.clone(), raw.clone()));
            self.step()?;
            if last {
                return Ok((texts, exprs));
            }
            exprs.push(self.with_in(Self::expression)?);
            if !self.is("}") {
                return self.unexpected();
            }
            self.token = self.lexer.template(self.token.from, false)?;
        }
    }

    fn primary(&mut self) -> Got<Expr> {
        let from = self.token.from;
        match self.token.word.clone() {
            Word::Number(value) => {
                self.step()?;
                Ok(Expr::Number(value))
            }
            Word::Text(text) => {
                self.step()?;
                Ok(Expr::Text(text))
            }
            Word::Template(..) => {
                let at = self.token.from;
                let (texts, exprs) = self.template()?;
                let texts: Option<Vec<Text>> = texts.into_iter().map(|(text, _)| text).collect();
                texts.map(|texts| Expr::Template(texts, exprs)).ok_or(Wrong { at, why: "a wrong escape".into() })
            }
            Word::Sign("/" | "/=") => {
                let (pattern, flags, to) = self.lexer.regular(from)?;
                self.token.to = to;
                self.step()?;
                Ok(Expr::Regular(pattern, flags))
            }
            Word::Sign("(") => {
                self.step()?;
                let inner = self.with_in(Self::expression)?;
                self.need(")")?;
                Ok(Expr::Group(Box::new(inner)))
            }
            Word::Sign("[") => {
                self.step()?;
                Ok(Expr::Array(self.items("]")?))
            }
            Word::Sign("{") => {
                self.step()?;
                self.with_in(Self::object)
            }
            Word::Name(name, escaped) => self.named(name, escaped),
            _ => self.unexpected(),
        }
    }

    fn named(&mut self, name: Name, escaped: bool) -> Got<Expr> {
        let from = self.token.from;
        let known = if escaped { "" } else { &*name };
        match known {
            "function" => {
                self.step()?;
                self.function(from, false, true).map(|function| Expr::Function(function))
            }
            "async" => {
                let next = self.peek()?;
                if !next.broken && matches!(&next.word, Word::Name(name, false) if **name == *"function") {
                    self.step()?;
                    self.step()?;
                    return self.function(from, true, true).map(|function| Expr::Function(function));
                }
                self.variable()
            }
            "class" => Ok(Expr::Class(Box::new(self.class(true)?))),
            "super" => {
                self.step()?;
                self.uses(&ITSELF.into());
                self.uses(&THIS.into());
                if self.is("(") {
                    self.uses(&TARGET.into());
                    return Ok(Expr::SuperCall(self.arguments()?));
                }
                if self.eat(".")? {
                    return Ok(Expr::SuperMember(Box::new(Expr::Text((&*self.any_name()?).into()))));
                }
                self.need("[")?;
                let key = self.with_in(Self::expression)?;
                self.need("]")?;
                Ok(Expr::SuperMember(Box::new(key)))
            }
            "this" => {
                self.step()?;
                self.uses(&name);
                Ok(Expr::Name(name))
            }
            "null" | "true" | "false" => {
                self.step()?;
                Ok(if known == "null" { Expr::Null } else { Expr::Bool(known == "true") })
            }
            "import" => self.wrong("modules are not there"),
            _ => self.variable(),
        }
    }

    fn variable(&mut self) -> Got<Expr> {
        let name = self.name()?;
        self.uses(&name);
        Ok(Expr::Name(name))
    }

    /// A property's name.
    fn key(&mut self) -> Got<Key> {
        Ok(match self.step()?.word {
            Word::Name(name, _) => Key::Name((&*name).into()),
            Word::Private(name) => Key::Private(name),
            Word::Text(text) => Key::Name(text),
            Word::Number(value) => Key::Name(crate::text::written(value).into()),
            Word::Sign("[") => {
                let key = self.with_in(Self::assignment)?;
                self.need("]")?;
                Key::Expr(key)
            }
            _ => return Err(Wrong { at: self.end, why: "a property's name is missing".into() }),
        })
    }

    /// Whether the word before a property's name is only that: `get` in
    /// `{get: 1}`.
    fn is_key_over(&self) -> bool {
        ["(", ":", ",", "}", "=", ";"].iter().any(|sign| self.is(sign)) || self.token.word == Word::End
    }

    fn object(&mut self) -> Got<Expr> {
        let mut parts = Vec::new();
        while !self.eat("}")? {
            if self.eat("...")? {
                parts.push(Part::Spread(self.assignment()?));
            } else {
                parts.push(self.object_part()?);
            }
            if !self.is("}") {
                self.need(",")?;
            }
        }
        Ok(Expr::Object(parts))
    }

    fn object_part(&mut self) -> Got<Part> {
        let from = self.token.from;
        let word = self.token.clone();
        let name = match &word.word {
            Word::Name(name, _) => Some(name.clone()),
            _ => None,
        };
        if self.eat("*")? {
            let key = self.key()?;
            return Ok(self.method(key, from, false, true, Sort::Method).map(|(key, function)| Part::Field(key, Expr::Function(function)))?);
        }
        let key = self.key()?;
        if let Some(name) = &name
            && !self.is_key_over()
        {
            match &**name {
                "get" | "set" => {
                    let key = self.key()?;
                    let (key, function) = self.method(key, from, false, false, Sort::Method)?;
                    return Ok(if **name == *"get" { Part::Get(key, function) } else { Part::Set(key, function) });
                }
                "async" if !self.token.broken => {
                    let generates = self.eat("*")?;
                    let key = self.key()?;
                    return Ok(self.method(key, from, true, generates, Sort::Method).map(|(key, function)| Part::Field(key, Expr::Function(function)))?);
                }
                _ => return self.unexpected(),
            }
        }
        if self.is("(") {
            return Ok(self.method(key, from, false, false, Sort::Method).map(|(key, function)| Part::Field(key, Expr::Function(function)))?);
        }
        if self.eat(":")? {
            return Ok(Part::Field(key, self.assignment()?));
        }
        let Some(name) = name.filter(|name| self.may_name(name)) else { return self.unexpected() };
        self.uses(&name);
        if self.eat("=")? {
            return Ok(Part::Cover(name, self.assignment()?));
        }
        Ok(Part::Field(key, Expr::Name(name)))
    }

    // Functions.

    fn method(&mut self, key: Key, from: usize, waits: bool, generates: bool, sort: Sort) -> Got<(Key, Rc<Function>)> {
        let name = match &key {
            Key::Name(text) => Name::from(text.string()),
            Key::Private(name) => format!("#{name}").into(),
            Key::Expr(_) => "".into(),
        };
        let function = self.function_rest(name, sort, waits, generates, from, false)?;
        Ok((key, function))
    }

    /// Behind `function`.
    fn function(&mut self, from: usize, waits: bool, expression: bool) -> Got<Rc<Function>> {
        let generates = self.eat("*")?;
        let name = if self.is("(") && expression {
            "".into()
        } else {
            // A generator may be called yield where it is declared; nobody does.
            let name = self.name()?;
            if !expression {
                self.declare(name.clone(), Kind::Function)?;
                self.uses(&name);
            }
            name
        };
        self.function_rest(name, Sort::Plain, waits, generates, from, expression)
    }

    fn function_rest(&mut self, name: Name, sort: Sort, waits: bool, generates: bool, from: usize, own_name: bool) -> Got<Rc<Function>> {
        let before = self.within;
        self.within = Within { waits, generates, strict: before.strict };
        self.enter(true);
        let read = self.deeper(|p| {
            p.need("(")?;
            let (parameters, rest) = p.parameters()?;
            Ok((parameters, rest, p.body()?))
        });
        let strict = self.within.strict;
        self.within = before;
        let (parameters, rest, body) = read?;
        let scope = self.leave_function(false, Some(&name).filter(|name| own_name && !name.is_empty()));
        Ok(Rc::new(Function { name, sort, waits, generates, strict, parameters, rest, scope, body, from, to: self.end }))
    }

    /// Behind the `(`.
    fn parameters(&mut self) -> Got<(Vec<(Pattern, Option<Expr>)>, Option<Pattern>)> {
        self.with_in(|p| {
            let (mut parameters, mut rest) = (Vec::new(), None);
            while !p.eat(")")? {
                if p.eat("...")? {
                    rest = Some(p.binding(Kind::Parameter)?);
                    p.need(")")?;
                    break;
                }
                parameters.push(p.binding_or(Kind::Parameter)?);
                if !p.is(")") {
                    p.need(",")?;
                }
            }
            Ok((parameters, rest))
        })
    }

    /// A function's statements, in the scope that is open.
    fn body(&mut self) -> Got<Vec<Statement>> {
        if !self.is("{") {
            return self.unexpected();
        }
        self.step()?;
        self.within.strict = self.is_strict();
        self.with_in(|p| {
            let mut body = Vec::new();
            while !p.eat("}")? {
                body.push(p.statement()?);
            }
            Ok(body)
        })
    }

    /// An arrow function, if one begins here.
    fn arrow(&mut self) -> Got<Option<Expr>> {
        let from = self.token.from;
        let named = |parser: &Self, token: &Token| matches!(&token.word, Word::Name(name, _) if parser.may_name(name));
        let mut waits = false;
        if self.is_word("async") {
            let next = self.peek()?;
            waits = !next.broken && (next.word == Word::Sign("(") || named(self, &next));
        }
        let plain = !waits && named(self, &self.token) && self.peek()?.word == Word::Sign("=>");
        if !waits && !plain && !self.is("(") || self.no_arrow.contains(&from) {
            return Ok(None);
        }
        let (token, end, open, deep, no_in) = (self.token.clone(), self.end, self.open.len(), self.deep, self.no_in);
        let before = self.within;
        self.enter(true);
        let read = self.arrow_parameters(waits);
        let Ok((parameters, rest)) = read else {
            // It was something else.
            self.open.truncate(open);
            (self.token, self.end, self.deep, self.no_in, self.within) = (token, end, deep, no_in, before);
            self.no_arrow.insert(from);
            return Ok(None);
        };
        self.within = Within { waits, generates: false, strict: before.strict };
        let body = if self.is("{") {
            self.deeper(Self::body)
        } else {
            self.assignment().map(|value| alloc::vec![Statement { at: self.end, what: What::Return(Some(value)) }])
        };
        let strict = self.within.strict;
        self.within = before;
        let body = body?;
        let scope = self.leave_function(true, None);
        Ok(Some(Expr::Function(Rc::new(Function { name: "".into(), sort: Sort::Arrow, waits, generates: false, strict, parameters, rest, scope, body, from, to: self.end }))))
    }

    /// With the `=>`.
    fn arrow_parameters(&mut self, waits: bool) -> Got<(Vec<(Pattern, Option<Expr>)>, Option<Pattern>)> {
        if waits {
            self.step()?;
        }
        let parameters = if self.eat("(")? { self.parameters()? } else { (alloc::vec![(self.binding(Kind::Parameter)?, None)], None) };
        if self.token.broken {
            return self.unexpected();
        }
        self.need("=>")?;
        Ok(parameters)
    }

    fn class(&mut self, expression: bool) -> Got<Class> {
        let from = self.token.from;
        self.step()?;
        let name = if self.is("{") || self.is_word("extends") { None } else { Some(self.name()?) };
        if let Some(name) = name.as_ref().filter(|_| !expression) {
            self.declare(name.clone(), Kind::Class)?;
            self.uses(name);
        }
        let before = core::mem::replace(&mut self.within.strict, true);
        self.enter(false);
        if let Some(name) = &name {
            self.declare(name.clone(), Kind::Const)?;
        }
        let read = self.deeper(|p| p.class_rest(name, from));
        let scope = self.leave();
        self.within.strict = before;
        let mut class = read?;
        class.scope = scope;
        class.to = self.end;
        Ok(class)
    }

    fn class_rest(&mut self, name: Option<Name>, from: usize) -> Got<Class> {
        let parent = if self.eat_word("extends")? { Some(self.call()?) } else { None };
        let derived = parent.is_some();
        let mut class = Class { name, scope: Scope::new(), parent, constructor: None, members: Vec::new(), fields: None, own: None, from, to: from };
        let (mut fields, mut own) = ((Vec::new(), Scope::new()), (Vec::new(), Scope::new()));
        self.need("{")?;
        while !self.eat("}")? {
            if self.eat(";")? {
                continue;
            }
            let from = self.token.from;
            let mut of_class = false;
            let mut key = None;
            if self.is_word("static") {
                self.step()?;
                if self.is_key_over() {
                    key = Some(Key::Name("static".into()));
                } else {
                    of_class = true;
                }
            }
            if of_class && self.is("{") {
                self.field(&mut own, |p| Ok(What::Block(Block { scope: Scope::new(), body: p.body()? })))?;
                continue;
            }
            let (mut waits, mut generates, mut accessor) = (false, false, "");
            if key.is_none() {
                if self.is_word("async") {
                    self.step()?;
                    if self.is_key_over() || self.token.broken { key = Some(Key::Name("async".into())) } else { waits = true }
                } else if self.is_word("get") || self.is_word("set") {
                    let word = if self.is_word("get") { "get" } else { "set" };
                    self.step()?;
                    if self.is_key_over() { key = Some(Key::Name(word.into())) } else { accessor = word }
                }
            }
            if key.is_none() {
                generates = self.eat("*")?;
            }
            let key = match key {
                Some(key) => key,
                None => self.key()?,
            };
            if self.is("(") {
                let is_constructor = !of_class && accessor.is_empty() && matches!(&key, Key::Name(name) if name.is("constructor"));
                let sort = match (is_constructor, derived) {
                    (false, _) => Sort::Method,
                    (true, false) => Sort::Constructor,
                    (true, true) => Sort::Derived,
                };
                let (key, function) = self.method(key, from, waits, generates, sort)?;
                match accessor {
                    _ if is_constructor => class.constructor = Some(function),
                    "get" => class.members.push((of_class, Member::Get(key, function))),
                    "set" => class.members.push((of_class, Member::Set(key, function))),
                    _ => class.members.push((of_class, Member::Method(key, function))),
                }
                continue;
            }
            self.field(if of_class { &mut own } else { &mut fields }, |p| {
                let value = if p.eat("=")? { Some(p.assignment()?) } else { None };
                p.end_statement()?;
                Ok(What::Field(key, value))
            })?;
        }
        let to = self.end;
        let all = |(body, scope): (Vec<Statement>, Scope)| {
            (!body.is_empty()).then(|| Rc::new(Function { name: "".into(), sort: Sort::Method, waits: false, generates: false, strict: true, parameters: Vec::new(), rest: None, scope, body, from, to }))
        };
        class.fields = all(fields);
        class.own = all(own);
        Ok(class)
    }

    /// A statement of the function that gives a class or its objects their fields.
    fn field(&mut self, all: &mut (Vec<Statement>, Scope), read: impl FnOnce(&mut Self) -> Got<What>) -> Got<()> {
        let before = core::mem::replace(&mut self.within, Within { strict: true, ..Within::default() });
        let at = self.token.from;
        self.enter(true);
        let what = self.with_in(read);
        self.within = before;
        let what = what?;
        let scope = self.leave_function(false, None);
        for variable in scope {
            match all.1.iter_mut().find(|had| had.name == variable.name) {
                Some(had) => had.caught |= variable.caught,
                None => all.1.push(variable),
            }
        }
        all.0.push(Statement { at, what });
        Ok(())
    }

    // Statements.

    fn block(&mut self) -> Got<Block> {
        self.need("{")?;
        self.enter(false);
        let mut body = Vec::new();
        while !self.eat("}")? {
            body.push(self.statement()?);
        }
        Ok(Block { scope: self.leave(), body })
    }

    fn statement(&mut self) -> Got<Statement> {
        let at = self.token.from;
        self.deeper(Self::statement_in).map(|what| Statement { at, what })
    }

    fn boxed(&mut self) -> Got<Box<Statement>> {
        self.statement().map(Box::new)
    }

    fn bracketed(&mut self) -> Got<Expr> {
        self.need("(")?;
        let expr = self.with_in(Self::expression)?;
        self.need(")")?;
        Ok(expr)
    }

    fn statement_in(&mut self) -> Got<What> {
        if self.is("{") {
            return Ok(What::Block(self.block()?));
        }
        if self.eat(";")? {
            return Ok(What::Empty);
        }
        let Word::Name(name, false) = self.token.word.clone() else { return self.expression_statement() };
        let from = self.token.from;
        match &*name {
            "var" | "const" => {
                self.step()?;
                let declared = self.declarations(if *name == *"var" { Kind::Var } else { Kind::Const })?;
                self.end_statement()?;
                Ok(declared)
            }
            "let" if self.begins_let()? => {
                self.step()?;
                let declared = self.declarations(Kind::Let)?;
                self.end_statement()?;
                Ok(declared)
            }
            "function" => {
                self.step()?;
                Ok(What::Function(self.function(from, false, false)?))
            }
            "async" => {
                let next = self.peek()?;
                if next.broken || !matches!(&next.word, Word::Name(name, false) if **name == *"function") {
                    return self.expression_statement();
                }
                self.step()?;
                self.step()?;
                Ok(What::Function(self.function(from, true, false)?))
            }
            "class" => Ok(What::Class(Box::new(self.class(false)?))),
            "if" => {
                self.step()?;
                let test = self.bracketed()?;
                let yes = self.boxed()?;
                let no = if self.eat_word("else")? { Some(self.boxed()?) } else { None };
                Ok(What::If(test, yes, no))
            }
            "for" => {
                self.step()?;
                self.enter(false);
                let mut read = self.for_rest()?;
                let own = self.leave();
                if let What::For { scope, .. } | What::Each { scope, .. } = &mut read {
                    *scope = own;
                }
                Ok(read)
            }
            "while" => {
                self.step()?;
                Ok(What::While(self.bracketed()?, self.boxed()?))
            }
            "do" => {
                self.step()?;
                let body = self.boxed()?;
                if !self.eat_word("while")? {
                    return self.unexpected();
                }
                let test = self.bracketed()?;
                self.eat(";")?;
                Ok(What::Do(body, test))
            }
            "break" | "continue" => {
                self.step()?;
                let label = if !self.token.broken && matches!(self.token.word, Word::Name(..)) { Some(self.name()?) } else { None };
                self.end_statement()?;
                Ok(if *name == *"break" { What::Break(label) } else { What::Continue(label) })
            }
            "return" => {
                if !self.open.iter().skip(1).any(|open| open.function) {
                    return self.wrong("return is only for functions");
                }
                self.step()?;
                let value = if self.token.broken || self.is(";") || self.is("}") || self.token.word == Word::End { None } else { Some(self.expression()?) };
                self.end_statement()?;
                Ok(What::Return(value))
            }
            "throw" => {
                self.step()?;
                if self.token.broken {
                    return self.unexpected();
                }
                let value = self.expression()?;
                self.end_statement()?;
                Ok(What::Throw(value))
            }
            "try" => self.try_statement(),
            "switch" => {
                self.step()?;
                let on = self.bracketed()?;
                self.need("{")?;
                self.enter(false);
                let mut cases: Vec<Case> = Vec::new();
                while !self.eat("}")? {
                    if self.eat_word("case")? {
                        cases.push(Case { test: Some(self.expression()?), body: Vec::new() });
                        self.need(":")?;
                    } else if self.eat_word("default")? {
                        if cases.iter().any(|case| case.test.is_none()) {
                            return self.unexpected();
                        }
                        cases.push(Case { test: None, body: Vec::new() });
                        self.need(":")?;
                    } else {
                        let statement = self.statement()?;
                        match cases.last_mut() {
                            Some(case) => case.body.push(statement),
                            None => return self.unexpected(),
                        }
                    }
                }
                Ok(What::Switch { on, scope: self.leave(), cases })
            }
            "debugger" => {
                self.step()?;
                self.end_statement()?;
                Ok(What::Empty)
            }
            "import" | "export" => self.wrong("modules are not there"),
            "with" => self.wrong("with is not there"),
            _ if self.may_name(&name) && self.peek()?.word == Word::Sign(":") => {
                self.step()?;
                self.step()?;
                Ok(What::Label(name, self.boxed()?))
            }
            _ => self.expression_statement(),
        }
    }

    fn expression_statement(&mut self) -> Got<What> {
        let expr = self.expression()?;
        self.end_statement()?;
        Ok(What::Expr(expr))
    }

    /// `let` is a name too.
    fn begins_let(&self) -> Got<bool> {
        Ok(match self.peek()?.word {
            Word::Name(name, _) => !matches!(&*name, "in" | "instanceof" | "of"),
            Word::Sign("[" | "{") => true,
            _ => false,
        })
    }

    fn declarations(&mut self, kind: Kind) -> Got<What> {
        let mut all = Vec::new();
        loop {
            let pattern = self.binding(kind)?;
            let value = if self.eat("=")? { Some(self.assignment()?) } else { None };
            let each = self.is_word("of") || self.is_word("in");
            if value.is_none() && !each && (kind == Kind::Const || !matches!(pattern, Pattern::Name(_))) {
                return self.wrong("a value is missing");
            }
            all.push((pattern, value));
            if !self.eat(",")? {
                return Ok(What::Declare(kind, all));
            }
        }
    }

    fn for_rest(&mut self) -> Got<What> {
        let waits = self.within.waits && self.eat_word("await")?;
        self.need("(")?;
        let at = self.token.from;
        let declares = if self.is_word("var") {
            Some(Kind::Var)
        } else if self.is_word("const") {
            Some(Kind::Const)
        } else if self.is_word("let") && self.begins_let()? {
            Some(Kind::Let)
        } else {
            None
        };
        self.no_in = true;
        let first = if self.is(";") {
            Ok(None)
        } else if let Some(kind) = declares {
            self.step()?;
            self.declarations(kind).map(Some)
        } else {
            self.expression().map(|expr| Some(What::Expr(expr)))
        };
        self.no_in = false;
        let first = first?;
        let of = self.is_word("of");
        if of || self.is_word("in") {
            let pattern = match first {
                Some(What::Declare(_, mut all)) if all.len() == 1 && all[0].1.is_none() => all.remove(0).0,
                Some(What::Expr(expr)) => self.target(expr)?,
                _ => return self.unexpected(),
            };
            self.step()?;
            let all = if of { self.assignment()? } else { self.expression()? };
            self.need(")")?;
            return Ok(What::Each { scope: Scope::new(), declares, pattern, of, waits, all, body: self.boxed()? });
        }
        self.need(";")?;
        let test = if self.is(";") { None } else { Some(self.expression()?) };
        self.need(";")?;
        let step = if self.is(")") { None } else { Some(self.expression()?) };
        self.need(")")?;
        Ok(What::For { scope: Scope::new(), first: first.map(|what| Box::new(Statement { at, what })), test, step, body: self.boxed()? })
    }

    fn try_statement(&mut self) -> Got<What> {
        self.step()?;
        let body = self.block()?;
        let mut catch = None;
        if self.eat_word("catch")? {
            self.enter(false);
            let pattern = if self.eat("(")? {
                let pattern = self.binding(Kind::Let)?;
                self.need(")")?;
                Some(pattern)
            } else {
                None
            };
            let block = self.block()?;
            catch = Some((self.leave(), pattern, block));
        }
        let finally = if self.eat_word("finally")? { Some(self.block()?) } else { None };
        if catch.is_none() && finally.is_none() {
            return self.unexpected();
        }
        Ok(What::Try { body, catch, finally })
    }
}
