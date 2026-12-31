//! What programs for Linux take for CUPS. They ask it for printers and give it what is to be
//! printed; it asks the printers the person has chosen, and passes on what they say. It keeps
//! nothing of a document: what a printer has no room for yet waits with the program.

use alloc::{borrow::ToOwned, format, string::String, vec::Vec};

use crate::{
    http::{Body, Head},
    message::{self, Attribute, Group, Message, Value},
    ppd,
    printer::{self, Errand, Known, World},
};

/// The name of its socket, and the older one.
pub const SOCKET: &str = "/run/cups/cups.sock";

const VALIDATE_JOB: u16 = 4;
const CREATE_JOB: u16 = 5;
const SEND_DOCUMENT: u16 = 6;
const CANCEL_JOB: u16 = 8;
const JOB_ATTRIBUTES: u16 = 9;
const JOBS: u16 = 0xa;
const DEFAULT: u16 = 0x4001;
const PRINTERS: u16 = 0x4002;
const CLASSES: u16 = 0x4005;

const NOT_FOUND: u16 = 0x406;
const NOT_SUPPORTED: u16 = 0x501;
const UNAVAILABLE: u16 = 0x502;

/// The most that waits for a program, and of what it sent.
const WAITS: usize = 64 * 1024;
/// So many jobs are remembered.
const JOBS_KEPT: usize = 256;

/// What all callers share: which job is which.
#[derive(Default)]
pub struct Office {
    /// The printer, and its number for the job. Ours is one more than how many came before.
    jobs: Vec<(String, i32)>,
    /// So many are forgotten.
    gone: i32,
}

impl Office {
    fn number(&mut self, printer: &str, job: i32) -> i32 {
        let at = self.jobs.iter().position(|one| one.0 == printer && one.1 == job).unwrap_or_else(|| {
            if self.jobs.len() == JOBS_KEPT {
                self.jobs.remove(0);
                self.gone += 1;
            }
            self.jobs.push((printer.into(), job));
            self.jobs.len() - 1
        });
        self.gone + at as i32 + 1
    }
    fn job(&self, number: i32) -> Option<&(String, i32)> {
        self.jobs.get(usize::try_from(number.checked_sub(self.gone + 1)?).ok()?)
    }
}

/// What is told once the printers have answered.
enum Then {
    /// Several printers, or one: which attributes were asked for.
    Printers(Message),
    Printer(Message),
    Ppd,
    /// What the printer said of a job.
    Pass(Message),
}

/// What a program asked last and has no answer to yet.
struct Asked<L> {
    then: Then,
    all: Vec<(Known, Errand<L>)>,
}

/// One program that called.
pub struct Caller<L> {
    input: Vec<u8>,
    pub output: Vec<u8>,
    /// What came in is part of this.
    body: Option<(Head, Body)>,
    /// The part of it that is no document, until it is whole; then what of the document can't
    /// be told yet.
    part: Vec<u8>,
    is_document: bool,
    /// All of it came.
    is_whole: bool,
    asked: Option<Asked<L>>,
    is_over: bool,
}

impl<L> Default for Caller<L> {
    fn default() -> Self {
        Self { input: Vec::new(), output: Vec::new(), body: None, part: Vec::new(), is_document: false, is_whole: false, asked: None, is_over: false }
    }
}

fn address(printer: &str) -> String {
    format!("ipp://localhost/printers/{printer}")
}
/// The name of a printer, or a job's number, at the end of an address.
fn last(address: &str) -> &str {
    address.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

impl<L> Caller<L> {
    /// Whether what the program sent is taken.
    pub fn has_room(&self) -> bool {
        self.input.len() < WAITS && !self.is_over
    }
    pub fn receive(&mut self, bytes: &[u8]) {
        self.input.extend_from_slice(bytes);
    }
    /// It said something that can't be understood, and is not listened to any more.
    pub fn is_over(&self) -> bool {
        self.is_over
    }
    /// It waits for a printer.
    pub fn is_busy(&self) -> bool {
        self.asked.is_some()
    }

    /// Do what can be done. True if there was something.
    pub fn go<W: World<Link = L>>(&mut self, world: &mut W, printers: &[Known], office: &mut Office) -> bool {
        let mut any = false;
        while !self.is_over && self.output.len() < WAITS {
            match self.step(world, printers, office) {
                Ok(true) => any = true,
                Ok(false) => break,
                Err(message::Broken) => {
                    self.say(400, "text/plain", b"");
                    self.is_over = true;
                    any = true;
                }
            }
        }
        any
    }
    fn step<W: World<Link = L>>(&mut self, world: &mut W, printers: &[Known], office: &mut Office) -> Result<bool, message::Broken> {
        if self.body.is_none() {
            let Some(head) = Head::take(&mut self.input)? else { return Ok(false) };
            let body = head.body(false)?;
            if head.get("expect").is_some_and(|what| what.eq_ignore_ascii_case("100-continue")) {
                self.output.extend_from_slice(b"HTTP/1.1 100 Continue\r\n\r\n");
            }
            self.body = Some((head, body));
            (self.is_whole, self.is_document) = (false, false);
            return Ok(true);
        }
        let mut any = self.hear()?;
        if let Some(asked) = &mut self.asked {
            for (_, errand) in &mut asked.all {
                any |= errand.go(world);
            }
            if asked.all.is_empty() {
                self.part.clear();
            } else if self.is_document
                && let Some((_, errand)) = asked.all.first_mut()
            {
                if errand.has_room() && !self.part.is_empty() {
                    errand.tell(&core::mem::take(&mut self.part));
                    any = true;
                }
                if self.is_whole && self.part.is_empty() {
                    errand.told();
                }
                // Nobody listens to what still comes, and the program has to be rid of it.
                if errand.answer().is_some() {
                    self.part.clear();
                }
            }
            if self.is_whole && asked.all.iter().all(|one| one.1.answer().is_some()) {
                self.tell(printers, office);
                self.next();
                return Ok(true);
            }
            return Ok(any);
        }
        let first = self.body.as_ref().map_or("", |body| &body.0.first);
        let mut words = first.split(' ');
        match (words.next(), words.next()) {
            (Some("GET" | "HEAD"), Some(path)) if self.is_whole => {
                let known = path.strip_prefix("/printers/").and_then(|name| name.strip_suffix(".ppd")).and_then(|name| printers.iter().find(|one| one.name == name));
                match known {
                    Some(known) => {
                        let errand = Errand::new(world, &known.place, &printer::what_it_is(&known.place, 1), false);
                        self.asked = Some(Asked { then: Then::Ppd, all: alloc::vec![(known.clone(), errand)] });
                    }
                    None => {
                        self.say(404, "text/plain", b"");
                        self.next();
                    }
                }
                Ok(true)
            }
            (Some("GET" | "HEAD"), _) => Ok(any),
            (Some("POST"), _) => {
                let Some((message, used)) = Message::read(&self.part)? else {
                    return if self.is_whole { Err(message::Broken) } else { Ok(any) };
                };
                // What a document is, is seen by how it begins.
                if self.part.len() - used < 16 && !self.is_whole {
                    return Ok(any);
                }
                self.part.drain(..used);
                self.ask(world, printers, office, message);
                Ok(true)
            }
            _ => Err(message::Broken),
        }
    }
    /// Take what came of the body.
    fn hear(&mut self) -> Result<bool, message::Broken> {
        let Some((_, body)) = &mut self.body else { return Ok(false) };
        if self.is_whole || self.part.len() >= if self.is_document { WAITS } else { message::MOST } {
            return Ok(false);
        }
        let before = self.part.len();
        self.is_whole = body.take(&mut self.input, &mut self.part)?;
        Ok(self.is_whole || self.part.len() != before)
    }
    fn next(&mut self) {
        (self.body, self.asked) = (None, None);
        self.part.clear();
    }
    fn say(&mut self, status: u16, kind: &str, bytes: &[u8]) {
        let words = match status {
            200 => "OK",
            400 => "Bad Request",
            _ => "Not Found",
        };
        self.output.extend_from_slice(format!("HTTP/1.1 {status} {words}\r\nServer: CUPS/2.4 IPP/2.1\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", bytes.len()).as_bytes());
        if !self.body.as_ref().is_some_and(|body| body.0.first.starts_with("HEAD ")) {
            self.output.extend_from_slice(bytes);
        }
    }
    fn answer(&mut self, answer: &Message) {
        self.say(200, "application/ipp", &answer.write());
    }

    fn ask<W: World<Link = L>>(&mut self, world: &mut W, printers: &[Known], office: &mut Office, mut message: Message) {
        self.is_document = true;
        let first = message.group_mut(message::OPERATION).clone();
        let asks = |code| Message::answer(code, message.id);
        let named = first.word("printer-uri").map(last).and_then(|name| printers.iter().find(|one| one.name == name));
        let refused = match message.code {
            PRINTERS => {
                let all = printers.iter().map(|known| (known.clone(), Errand::new(world, &known.place, &printer::what_it_is(&known.place, 1), false))).collect();
                self.asked = Some(Asked { then: Then::Printers(message), all });
                return;
            }
            DEFAULT | printer::PRINTER_ATTRIBUTES => {
                let known = if message.code == DEFAULT { printers.first() } else { named };
                match known {
                    Some(known) => {
                        let errand = Errand::new(world, &known.place, &printer::what_it_is(&known.place, 1), false);
                        self.asked = Some(Asked { then: Then::Printer(message), all: alloc::vec![(known.clone(), errand)] });
                        return;
                    }
                    None => asks(NOT_FOUND),
                }
            }
            CLASSES => asks(NOT_FOUND),
            // There is nothing yet of what any printer has.
            JOBS if named.is_none() => asks(0),
            printer::PRINT_JOB | VALIDATE_JOB | CREATE_JOB | SEND_DOCUMENT | CANCEL_JOB | JOB_ATTRIBUTES | JOBS => {
                let number = first.number("job-id").or_else(|| last(first.word("job-uri")?).parse().ok());
                let job = number.and_then(|number| office.job(number)).cloned();
                let known = job.as_ref().map_or(named, |job| printers.iter().find(|one| one.name == job.0));
                match known {
                    Some(_) if number.is_some() && job.is_none() => asks(NOT_FOUND),
                    Some(known) => {
                        self.pass_on(world, known, message, job.map(|job| job.1));
                        return;
                    }
                    None => asks(NOT_FOUND),
                }
            }
            _ => asks(NOT_SUPPORTED),
        };
        // The rest of what it sends is still to come.
        self.asked = Some(Asked { then: Then::Pass(refused), all: Vec::new() });
    }
    /// The same question for the printer, in its words.
    fn pass_on<W: World<Link = L>>(&mut self, world: &mut W, known: &Known, message: Message, job: Option<i32>) {
        let mut ask = Message { version: (2, 0), ..message.clone() };
        let has_document = matches!(ask.code, printer::PRINT_JOB | SEND_DOCUMENT);
        let first = ask.group_mut(message::OPERATION);
        first.forget("job-uri");
        first.forget("printer-uri");
        // It stands behind the two every question begins with, and before what it is about.
        first.all.insert(first.all.len().min(2), Attribute::text("printer-uri", message::URI, &known.place.address()));
        if let Some(job) = job {
            first.forget("job-id");
            first.all.insert(first.all.len().min(3), Attribute::number("job-id", message::INTEGER, job));
        }
        let vague = first.word("document-format").is_none_or(|format| format == "application/octet-stream" || format.starts_with("application/vnd.cups"));
        if has_document && vague {
            match printer::format_of(&self.part) {
                Some(format) => first.set(Attribute::text("document-format", message::FORMAT, format)),
                None => drop(first.forget("document-format")),
            }
        }
        for group in ask.groups.iter_mut().filter(|group| group.tag == message::JOB) {
            let mut all: Vec<Attribute> = Vec::new();
            for one in core::mem::take(&mut group.all) {
                let new = one.words().next().and_then(|value| ppd::chosen(&one.name, value));
                match new {
                    Some((name, value)) => {
                        all.retain(|old| old.name != name);
                        all.push(Attribute::text(name, message::KEYWORD, &value));
                    }
                    // Names with large letters are of such files, and no printer knows them.
                    None if one.name.starts_with(|first: char| first.is_ascii_uppercase()) => {}
                    // No sheet before or after it, which is what happens anyway.
                    None if one.name == "job-sheets" && one.words().all(|name| matches!(name, "" | "none")) => {}
                    None => all.push(one),
                }
            }
            group.all = all;
        }
        let errand = Errand::new(world, &known.place, &ask, has_document);
        self.asked = Some(Asked { then: Then::Pass(message), all: alloc::vec![(known.clone(), errand)] });
    }

    fn tell(&mut self, printers: &[Known], office: &mut Office) {
        let Some(Asked { then, all }) = self.asked.take() else { return };
        let is_first = |known: &Known| printers.first() == Some(known);
        match then {
            Then::Printers(ask) => {
                let mut answer = Message::answer(if all.is_empty() { NOT_FOUND } else { 0 }, ask.id);
                answer.groups.extend(all.iter().map(|(known, errand)| wanted(&ask, described(known, errand.answer().flatten(), is_first(known)))));
                self.answer(&answer);
            }
            Then::Printer(ask) => {
                let mut answer = Message::answer(0, ask.id);
                answer.groups.extend(all.iter().map(|(known, errand)| wanted(&ask, described(known, errand.answer().flatten(), is_first(known)))));
                self.answer(&answer);
            }
            Then::Ppd => match all.first().and_then(|(known, errand)| Some(ppd::make(known, printer::about(errand.answer()??)?))) {
                Some(text) => self.say(200, "application/vnd.cups-ppd", text.as_bytes()),
                None => self.say(404, "text/plain", b""),
            },
            Then::Pass(ask) => {
                let Some((known, errand)) = all.first() else { return self.answer(&ask) };
                let mut answer = errand.answer().flatten().cloned().unwrap_or_else(|| Message::answer(UNAVAILABLE, ask.id));
                answer.id = ask.id;
                for group in &mut answer.groups {
                    let Some(job) = group.number("job-id") else { continue };
                    let number = office.number(&known.name, job);
                    group.set(Attribute::number("job-id", message::INTEGER, number));
                    group.set(Attribute::text("job-uri", message::URI, &format!("ipp://localhost/jobs/{number}")));
                    group.set(Attribute::text("job-printer-uri", message::URI, &address(&known.name)));
                }
                self.answer(&answer);
            }
        }
    }
}

/// A printer as a program is to see it: what it said itself, under the name it has here.
fn described(known: &Known, answer: Option<&Message>, is_first: bool) -> Group {
    let mut out = match answer.and_then(printer::about) {
        Some(about) => about.clone(),
        // It is there, but does not answer.
        None => Group::new(
            message::PRINTER,
            alloc::vec![
                Attribute::number("printer-state", message::ENUM, 5),
                Attribute::text("printer-state-reasons", message::KEYWORD, "offline-report"),
                Attribute::text("document-format-supported", message::FORMAT, "application/pdf"),
            ],
        ),
    };
    let has_two = out.get("sides-supported").is_some_and(|all| all.words().any(|one| one.starts_with("two-sided")));
    let copies = out.get("copies-supported").and_then(|one| one.values.first()?.as_range()).is_some_and(|range| range.1 > 1);
    // What CUPS says of each: not here, black, colour, both sides, copies, its sizes, the
    // one that is meant if none is named.
    let mut kind = 0x2 | 0x4 | 0x2000;
    for (yes, bit) in [(out.yes("color-supported") == Some(true), 0x8), (has_two, 0x10), (copies, 0x40), (is_first, 0x2_0000)] {
        kind |= if yes { bit } else { 0 };
    }
    let model = out.word("printer-make-and-model").unwrap_or("Printer").to_owned();
    if out.word("printer-info").is_none_or(str::is_empty) {
        out.set(Attribute::text("printer-info", message::TEXT, &model));
    }
    for one in [
        Attribute::text("printer-name", message::NAME, &known.name),
        Attribute::text("printer-uri-supported", message::URI, &address(&known.name)),
        Attribute::text("uri-security-supported", message::KEYWORD, "none"),
        Attribute::text("uri-authentication-supported", message::KEYWORD, "requesting-user-name"),
        Attribute::text("device-uri", message::URI, &known.place.address()),
        Attribute::number("printer-type", message::ENUM, kind),
        Attribute::yes("printer-is-shared", false),
        Attribute::yes("printer-is-accepting-jobs", answer.is_some()),
    ] {
        out.set(one);
    }
    // Programs choose from these even if the printer has none.
    if out.get("job-sheets-supported").is_none() {
        out.set(Attribute::text("job-sheets-supported", message::NAME, "none"));
        out.set(Attribute::new("job-sheets-default", ["none"; 2].map(|name| Value::text(message::NAME, name)).into()));
    }
    let known_there = [printer::PRINT_JOB, VALIDATE_JOB, CREATE_JOB, SEND_DOCUMENT, CANCEL_JOB, JOB_ATTRIBUTES, JOBS, printer::PRINTER_ATTRIBUTES];
    if let Some(all) = out.forget("operations-supported") {
        let both = all.values.into_iter().filter(|one| one.as_number().is_some_and(|number| known_there.iter().any(|&known| i32::from(known) == number))).collect::<Vec<Value>>();
        out.set(Attribute::new("operations-supported", both));
    }
    out
}
/// Only what was asked for, if it was said by name.
fn wanted(ask: &Message, mut printer: Group) -> Group {
    let names: Vec<&str> = ask.group(message::OPERATION).and_then(|first| first.get("requested-attributes")).map(|all| all.words().collect()).unwrap_or_default();
    if !names.is_empty() && !names.iter().any(|name| matches!(*name, "all" | "printer-description" | "job-template" | "printer-defaults")) {
        printer.all.retain(|one| names.contains(&one.name.as_str()));
    }
    printer
}
