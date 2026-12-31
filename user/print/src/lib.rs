//! WolfOS desktop application "print" (ADR-0586), in Rust: prints files on printers of the
//! network, and keeps the list of those the person uses.
//!
//!     print                        the printers, and how they are
//!     print add NAME ADDRESS       ipp://192.168.1.7/ipp/print
//!     print remove NAME
//!     print default NAME
//!     print FILE [on NAME] [copies N] [sheet A4] [both] [gray]
//!
//! A printer gets the file as it is: it has to know such files, and says which it knows. It
//! exits 0 once the printer has printed, or with the step that went wrong: 2 the arguments,
//! 3 not allowed, 4 the printer does not answer, 5 it does not take this, 6 it gave up,
//! 7 the list was not saved.
#![no_std]

#[macro_use]
extern crate wolfos;

use wolfos::alloc::{string::String, vec::Vec};
use wolfos::net::{self, State, Stream};
use wolfos::{File, NewFile};
use wolfos_ipp::{
    media,
    message::{self, Attribute, Group, Message},
    printer::{self, Errand, Known, Place, Step, World},
};

/// The list: it writes only in its own folder, and reads from the volume's root.
const LIST: &str = "printers";
const SAVED: &str = "/data/print/printers";
const JOB_ATTRIBUTES: u16 = 9;
/// How long a job is watched, in ticks.
const WATCHED: u64 = 10 * 60 * 100;

struct Far;
impl World for Far {
    type Link = Stream;
    fn call(&mut self, host: &str, port: u16) -> Option<Stream> {
        Stream::connect(host, port).ok()
    }
    fn read(&mut self, stream: &mut Stream, to: &mut [u8]) -> Step {
        match stream.state() {
            Ok(State::Connecting) => return Step::Later,
            Err(_) => return Step::Over,
            _ => {}
        }
        match stream.try_read(to) {
            Ok(Some(0)) | Err(_) => Step::Over,
            Ok(Some(count)) => Step::Bytes(count),
            Ok(None) => Step::Later,
        }
    }
    fn write(&mut self, stream: &mut Stream, from: &[u8]) -> Step {
        match stream.state() {
            Ok(State::Connecting) => return Step::Later,
            Err(_) => return Step::Over,
            _ => {}
        }
        match stream.try_write(from) {
            Ok(Some(count)) => Step::Bytes(count),
            Ok(None) => Step::Later,
            Err(_) => Step::Over,
        }
    }
    fn now(&mut self) -> u64 {
        wolfos::ticks() * 10
    }
}

/// Wait for what it says.
fn done(errand: &mut Errand<Stream>) -> Option<Message> {
    loop {
        if let Some(answer) = errand.answer() {
            return answer.cloned();
        }
        if !errand.go(&mut Far) {
            wolfos::sleep(1);
        }
    }
}
fn ask(place: &Place, ask: &Message) -> Option<Message> {
    done(&mut Errand::new(&mut Far, place, ask, false))
}
fn about(place: &Place) -> Option<Group> {
    printer::about(&ask(place, &printer::what_it_is(place, 1))?).cloned()
}

fn kept() -> Vec<Known> {
    let mut bytes = Vec::new();
    if let Ok(mut file) = File::open(SAVED) {
        let mut part = [0; 1024];
        while let Ok(count @ 1..) = file.read(&mut part) {
            if bytes.len() > 64 * 1024 {
                break;
            }
            bytes.extend_from_slice(&part[..count]);
        }
    }
    printer::known(core::str::from_utf8(&bytes).unwrap_or(""))
}
fn keep(all: &[Known]) -> i32 {
    let saved = NewFile::create(LIST).and_then(|mut file| {
        file.write(printer::list(all).as_bytes())?;
        file.save()
    });
    match saved {
        Ok(_) => 0,
        Err(why) => {
            println!("print: the list was not saved, error {}", why);
            7
        }
    }
}

fn allowed() -> Result<(), i32> {
    net::ask("print", 3000).map_err(|_| {
        println!("print: not allowed");
        3
    })
}
fn silent(known: &Known) -> i32 {
    println!("print: {} does not answer at {}", known.name, known.place.address());
    4
}

fn show() -> i32 {
    let all = kept();
    if all.is_empty() {
        println!("print: no printers; print add NAME ipp://ADDRESS/ipp/print");
        return 0;
    }
    if let Err(status) = allowed() {
        return status;
    }
    for (n, known) in all.iter().enumerate() {
        let usual = if n == 0 { ", used if none is named" } else { "" };
        match about(&known.place) {
            Some(about) => {
                let how = match about.number("printer-state") {
                    Some(3) => "ready",
                    Some(4) => "printing",
                    _ => about.word("printer-state-reasons").unwrap_or("stopped"),
                };
                println!("{}: {}, {}{}", known.name, about.word("printer-make-and-model").unwrap_or("a printer"), how, usual);
            }
            None => println!("{}: no answer{}", known.name, usual),
        }
    }
    0
}
fn add(name: &str, address: &str) -> i32 {
    let Some(place) = Place::read(address).filter(|_| printer::is_name(name)) else {
        println!("print: print add NAME ipp://ADDRESS/ipp/print; a name has letters, digits, - and _");
        return 2;
    };
    if let Err(status) = allowed() {
        return status;
    }
    let known = Known { name: name.into(), place };
    let Some(about) = about(&known.place) else { return silent(&known) };
    let mut all = kept();
    match all.iter_mut().find(|one| one.name == name) {
        Some(old) => *old = known,
        None => all.push(known),
    }
    let status = keep(&all);
    if status == 0 {
        let formats: Vec<&str> = about.get("document-format-supported").map(|all| all.words().collect()).unwrap_or_default();
        println!("print: {} is {}, and prints {}", name, about.word("printer-make-and-model").unwrap_or("a printer"), formats.join(", "));
    }
    status
}
/// Take one out of the list, or put it at its front.
fn change(name: &str, first: bool) -> i32 {
    let mut all = kept();
    let Some(at) = all.iter().position(|one| one.name == name) else {
        println!("print: no printer {}", name);
        return 2;
    };
    let one = all.remove(at);
    if first {
        all.insert(0, one);
    }
    keep(&all)
}

/// What is to be done with it, of the words behind the file's name.
fn wishes<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<(Option<&'a str>, Vec<Attribute>)> {
    let (mut on, mut all) = (None, Vec::new());
    let word = |name: &str, value: &str| Attribute::text(name, message::KEYWORD, value);
    while let Some(one) = words.next() {
        match one {
            "on" => on = Some(words.next()?),
            "copies" => all.push(Attribute::number("copies", message::INTEGER, words.next()?.parse().ok().filter(|count| (1..=999).contains(count))?)),
            "sheet" => all.push(word("media", &media::full(words.next()?)?)),
            "both" => all.push(word("sides", "two-sided-long-edge")),
            "gray" => all.push(word("print-color-mode", "monochrome")),
            _ => return None,
        }
    }
    Some((on, all))
}

fn print(path: &str, on: Option<&str>, wishes: Vec<Attribute>) -> i32 {
    let all = kept();
    let Some(known) = all.iter().find(|one| on.is_none_or(|name| one.name == name)) else {
        println!("print: no printer {}", on.unwrap_or("yet; print add NAME ipp://ADDRESS/ipp/print"));
        return 2;
    };
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(why) => {
            println!("print: {}: error {}", path, why);
            return 2;
        }
    };
    let mut part = [0; 4096];
    let mut count = file.read(&mut part).unwrap_or(0);
    let Some(format) = printer::format_of(&part[..count]) else {
        println!("print: {} is no document that printers know, as PDF is", path);
        return 5;
    };
    if let Err(status) = allowed() {
        return status;
    }
    let Some(about) = about(&known.place) else { return silent(known) };
    if !printer::takes(&about, format) {
        println!("print: {} does not print {}", known.name, format);
        return 5;
    }
    let about_job = |code| {
        let mut ask = Message::ask(code, 2);
        ask.group_mut(message::OPERATION).set(Attribute::text("printer-uri", message::URI, &known.place.address()));
        ask
    };
    let mut job = about_job(printer::PRINT_JOB);
    let first = job.group_mut(message::OPERATION);
    let name: String = path.rsplit('/').next().unwrap_or(path).chars().take(60).collect();
    first.set(Attribute::text("requesting-user-name", message::NAME, "wolf"));
    first.set(Attribute::text("job-name", message::NAME, &name));
    first.set(Attribute::text("document-format", message::FORMAT, format));
    if !wishes.is_empty() {
        job.group_mut(message::JOB).all = wishes;
    }
    let mut errand = Errand::new(&mut Far, &known.place, &job, true);
    while count != 0 && errand.answer().is_none() {
        if errand.has_room() {
            errand.tell(&part[..count]);
            count = match file.read(&mut part) {
                Ok(count) => count,
                Err(why) => {
                    // Dropped here, so that the printer does not take a part for the whole.
                    println!("print: {}: error {}", path, why);
                    return 2;
                }
            };
        }
        if !errand.go(&mut Far) && !errand.has_room() {
            wolfos::sleep(1);
        }
    }
    errand.told();
    let Some(answer) = done(&mut errand) else { return silent(known) };
    let number = answer.group(message::JOB).and_then(|job| job.number("job-id"));
    let Some(number) = number.filter(|_| answer.code < 0x100) else {
        println!("print: {} refused it: {}", known.name, answer.group(message::OPERATION).and_then(|first| first.word("status-message")).unwrap_or("it did not say why"));
        return 5;
    };
    println!("print: {} has it as job {}", known.name, number);

    let mut watch = about_job(JOB_ATTRIBUTES);
    watch.group_mut(message::OPERATION).set(Attribute::number("job-id", message::INTEGER, number));
    let begun = wolfos::ticks();
    while wolfos::ticks() - begun < WATCHED {
        let job = ask(&known.place, &watch).and_then(|answer| answer.group(message::JOB).cloned());
        match job.as_ref().and_then(|job| job.number("job-state")) {
            Some(9) => {
                println!("print: {} printed {}", known.name, name);
                return 0;
            }
            Some(7 | 8) => {
                println!("print: {} gave up: {}", known.name, job.as_ref().and_then(|job| job.word("job-state-reasons")).unwrap_or("it did not say why"));
                return 6;
            }
            // It is not done, or was forgotten as soon as it was.
            Some(_) => wolfos::sleep(100),
            None => return silent(known),
        };
    }
    println!("print: {} is still at it", known.name);
    0
}

fn main(args: wolfos::Args) -> i32 {
    let words: Vec<&str> = (1..args.len()).filter_map(|n| args.get(n)).collect();
    match words[..] {
        [] => show(),
        ["add", name, address] => add(name, address),
        ["remove", name] => change(name, false),
        ["default", name] => change(name, true),
        [file, ref rest @ ..] => match wishes(rest.iter().copied()) {
            Some((on, wishes)) => print(file, on, wishes),
            None => {
                println!("print: print FILE [on NAME] [copies N] [sheet A4] [both] [gray]");
                2
            }
        },
    }
}

entry!(main);
