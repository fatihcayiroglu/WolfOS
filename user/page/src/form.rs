//! What a person fills in, and how it is sent.
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::html::{Document, Id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One line of text, or one that is not to be read by others.
    Line { secret: bool },
    Words,
    /// On or off, by itself or one of many.
    Check,
    Choice,
    List,
    Button(Press),
    /// Not to be used here: a file, a colour.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Send,
    Reset,
    Nothing,
}

impl Kind {
    pub fn of(document: &Document, id: Id) -> Self {
        let kind = document.attribute(id, "type").unwrap_or("").to_ascii_lowercase();
        match (document.name(id), &*kind) {
            ("textarea", _) => Kind::Words,
            ("select", _) => Kind::List,
            ("button", "button") | ("input", "button") => Kind::Button(Press::Nothing),
            ("button" | "input", "reset") => Kind::Button(Press::Reset),
            ("button", _) | ("input", "submit" | "image") => Kind::Button(Press::Send),
            ("input", "checkbox") => Kind::Check,
            ("input", "radio") => Kind::Choice,
            ("input", "file" | "color" | "range") => Kind::Other,
            (_, kind) => Kind::Line { secret: kind == "password" },
        }
    }
}

/// What is written on a button.
pub fn label(document: &Document, id: Id) -> String {
    let own = if document.name(id) == "button" { document.words(id) } else { String::from(document.attribute(id, "value").unwrap_or("")) };
    if !own.is_empty() {
        return own;
    }
    let told = ["alt", "aria-label", "title"].iter().find_map(|name| document.attribute(id, name)).filter(|told| !told.is_empty());
    match (told, Kind::of(document, id)) {
        (Some(told), _) => told.into(),
        (None, Kind::Button(Press::Reset)) => "Reset".into(),
        (None, Kind::Button(Press::Send)) => "Send".into(),
        _ => "…".into(),
    }
}

/// The options of a list: what each sends, what it says, and whether it is
/// chosen at first.
pub fn options(document: &Document, id: Id) -> Vec<(String, String, bool)> {
    document.below(id).skip(1).filter(|other| document.name(*other) == "option").map(|option| {
        let words = document.words(option);
        let value = document.attribute(option, "value").map_or_else(|| words.clone(), String::from);
        (value, document.attribute(option, "label").map_or(words, String::from), document.attribute(option, "selected").is_some())
    }).collect()
}

/// What the person changed: words, or for a list which one, or on and off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Words(String),
    One(usize),
    On(bool),
}

#[derive(Clone, Debug, Default)]
pub struct Filled(BTreeMap<Id, Value>);

impl Filled {
    /// Whether a person did anything with a form.
    pub fn is_written(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn words(&self, document: &Document, id: Id) -> String {
        match self.0.get(&id) {
            Some(Value::Words(words)) => words.clone(),
            _ if document.name(id) == "textarea" => document.text(id),
            _ => document.attribute(id, "value").unwrap_or("").into(),
        }
    }

    pub fn on(&self, document: &Document, id: Id) -> bool {
        match self.0.get(&id) {
            Some(Value::On(on)) => *on,
            _ => document.attribute(id, "checked").is_some(),
        }
    }

    /// Which option of a list is chosen; the first if none is.
    pub fn one(&self, document: &Document, id: Id) -> usize {
        match self.0.get(&id) {
            Some(Value::One(one)) => *one,
            _ => options(document, id).iter().rposition(|(_, _, chosen)| *chosen).unwrap_or(0),
        }
    }

    pub fn write(&mut self, id: Id, words: String) {
        self.0.insert(id, Value::Words(words));
    }

    /// Go through the options, around the end.
    pub fn step(&mut self, document: &Document, id: Id, by: isize) {
        let all = options(document, id).len();
        if all > 0 {
            let one = (self.one(document, id) as isize + by).rem_euclid(all as isize) as usize;
            self.0.insert(id, Value::One(one));
        }
    }

    /// Turn a box on or off, or choose one of those that are called the same.
    pub fn turn(&mut self, document: &Document, id: Id) {
        if Kind::of(document, id) != Kind::Choice {
            let on = !self.on(document, id);
            self.0.insert(id, Value::On(on));
            return;
        }
        let name = document.attribute(id, "name");
        let form = form_of(document, id);
        for (other, element) in document.elements() {
            if element.name == "input" && Kind::of(document, other) == Kind::Choice && element.attribute("name") == name && form_of(document, other) == form {
                self.0.insert(other, Value::On(other == id));
            }
        }
    }

    /// What a script says is on, chosen or written.
    pub fn set_on(&mut self, document: &Document, id: Id, on: bool) {
        if on && Kind::of(document, id) == Kind::Choice {
            self.turn(document, id);
        } else {
            self.0.insert(id, Value::On(on));
        }
    }

    pub fn choose(&mut self, id: Id, one: usize) {
        self.0.insert(id, Value::One(one));
    }

    /// This part is no more.
    pub fn drop(&mut self, id: Id) {
        self.0.remove(&id);
    }

    pub fn reset(&mut self, document: &Document, form: Option<Id>) {
        self.0.retain(|id, _| form_of(document, *id) != form);
    }
}

/// The form a field belongs to.
pub fn form_of(document: &Document, id: Id) -> Option<Id> {
    match document.attribute(id, "form") {
        Some(name) => document.elements().find(|(_, element)| element.name == "form" && element.attribute("id") == Some(name)).map(|(id, _)| id),
        None => document.around(id).find(|id| document.name(*id) == "form"),
    }
}

/// `text` as addresses and forms carry it, added to `out`.
pub fn encode(text: &str, out: &mut String) {
    for b in text.bytes() {
        match b {
            b' ' => out.push('+'),
            b if b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'_') => out.push(b.into()),
            b => {
                out.push('%');
                for digit in [b >> 4, b & 15] {
                    out.push(char::from_digit(digit.into(), 16).unwrap_or('0').to_ascii_uppercase());
                }
            }
        }
    }
}

/// What is asked for when a form is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    /// Where to, as the page writes it; empty is the page itself.
    pub to: String,
    /// `None` if the fields are in the address.
    pub body: Option<String>,
}

/// The fields of a form that are sent, and what they say; of the buttons only
/// `by`.
pub fn fields(document: &Document, filled: &Filled, form: Id, by: Option<Id>) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut add = |name: &str, value: &str| fields.push((String::from(name), String::from(value)));
    for (id, element) in document.elements() {
        let Some(name) = element.attribute("name").filter(|name| !name.is_empty()) else { continue };
        if !matches!(&*element.name, "input" | "select" | "textarea" | "button") || element.attribute("disabled").is_some() || form_of(document, id) != Some(form) {
            continue;
        }
        match Kind::of(document, id) {
            Kind::Line { .. } => add(name, &filled.words(document, id).replace(['\r', '\n'], "")),
            Kind::Words => add(name, &filled.words(document, id).replace("\r\n", "\n").replace('\n', "\r\n")),
            Kind::Check | Kind::Choice if filled.on(document, id) => add(name, element.attribute("value").unwrap_or("on")),
            Kind::List => {
                if let Some((value, ..)) = options(document, id).get(filled.one(document, id)) {
                    add(name, value);
                }
            }
            Kind::Button(Press::Send) if Some(id) == by => add(name, element.attribute("value").unwrap_or("")),
            _ => {}
        }
    }
    fields
}

/// Send the form that `by`, a button or a field, belongs to.
pub fn send(document: &Document, filled: &Filled, by: Id) -> Option<Sent> {
    Some(send_form(document, filled, form_of(document, by)?, Some(by)))
}

/// Send this form, `by` one of its buttons or fields if it was that.
pub fn send_form(document: &Document, filled: &Filled, form: Id, by: Option<Id>) -> Sent {
    let mut all = String::new();
    for (name, value) in fields(document, filled, form, by) {
        if !all.is_empty() {
            all.push('&');
        }
        encode(&name, &mut all);
        all.push('=');
        encode(&value, &mut all);
    }
    let own = |name: &str| by.filter(|by| Kind::of(document, *by) == Kind::Button(Press::Send)).and_then(|by| document.attribute(by, name));
    let action = own("formaction").or(document.attribute(form, "action")).unwrap_or("").trim();
    let method = own("formmethod").or(document.attribute(form, "method")).unwrap_or("");
    if method.eq_ignore_ascii_case("post") {
        return Sent { to: action.into(), body: Some(all) };
    }
    // The fields take the place of what was asked for.
    let plain = action.split(['?', '#']).next().unwrap_or("");
    Sent { to: alloc::format!("{plain}?{all}"), body: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "<form action='/find?old=1#x'><input name=q value='a b'><input type=password name=p><input type=checkbox name=c checked>
        <input type=radio name=r value=1 checked><input type=radio name=r value=2><select name=s><option>x<optgroup label=g><option value=yy selected>y</select>
        <textarea name=t>\n1\n2</textarea><input name=off disabled value=1><input type=submit name=go value='Find it'><button name=other value=2>O <b>k</b></button></form>
        <form id=second method=POST action=there><input name=ş value='ğ&='></form><input name=far form=second value=1><input id=lone>";

    fn all(document: &Document, name: &str) -> Vec<Id> {
        document.elements().filter(|(_, element)| element.attribute("name") == Some(name)).map(|(id, _)| id).collect()
    }

    #[test]
    fn a_form_sends_what_is_filled_in() {
        let document = Document::parse(PAGE);
        let mut filled = Filled::default();
        let one = |name| all(&document, name)[0];
        assert_eq!(send(&document, &filled, one("go")).unwrap(),
            Sent { to: "/find?q=a+b&p=&c=on&r=1&s=yy&t=1%0D%0A2&go=Find+it".into(), body: None });
        filled.write(one("q"), "çay".into());
        filled.turn(&document, one("c"));
        filled.turn(&document, all(&document, "r")[1]);
        filled.step(&document, one("s"), 1);
        assert_eq!(send(&document, &filled, one("q")).unwrap().to, "/find?q=%C3%A7ay&p=&r=2&s=x&t=1%0D%0A2");
        filled.reset(&document, form_of(&document, one("q")));
        assert_eq!(send(&document, &filled, one("other")).unwrap().to, "/find?q=a+b&p=&c=on&r=1&s=yy&t=1%0D%0A2&other=2");
        assert_eq!(send(&document, &filled, one("far")).unwrap(), Sent { to: "there".into(), body: Some("%C5%9F=%C4%9F%26%3D&far=1".into()) });
        let lone = document.elements().find(|(_, element)| element.attribute("id") == Some("lone")).unwrap().0;
        assert_eq!(send(&document, &filled, lone), None);
    }

    #[test]
    fn what_is_on_a_button() {
        let document = Document::parse("<button>O <b>k</b></button><button><img src=x></button><button aria-label=Menu></button><input type=reset><input type=submit><input type=submit value=Go>");
        let labels: Vec<String> = document.elements().filter(|(_, e)| matches!(&*e.name, "button" | "input")).map(|(id, _)| label(&document, id)).collect();
        assert_eq!(labels, ["O k", "Send", "Menu", "Reset", "Send", "Go"]);
    }
}
