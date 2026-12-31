extern crate std;

use alloc::{borrow::ToOwned, format, string::String, vec, vec::Vec};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use crate::{
    http::{self, Body, Head},
    media,
    message::{self, Attribute, Broken, Group, Message, Value},
    ppd,
    pages::Pages,
    printer::{self, Errand, Known, Place, Step, World},
    relay::{Caller, Office},
};

/// Numbers that look like chance, the same each time.
struct Chance(u64);
impl Chance {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % most as u64) as usize
    }
}

fn words(name: &str, tag: u8, all: &[&str]) -> Attribute {
    Attribute::new(name, all.iter().map(|one| Value::text(tag, one)).collect())
}
fn abilities() -> Group {
    let copies = Value { tag: 0x33, bytes: [1i32.to_be_bytes(), 99i32.to_be_bytes()].concat() };
    Group::new(
        message::PRINTER,
        vec![
            Attribute::text("printer-name", message::NAME, "its own"),
            Attribute::text("printer-make-and-model", message::TEXT, "Kurt (Laser) 5\""),
            Attribute::number("printer-state", message::ENUM, 3),
            words("document-format-supported", message::FORMAT, &["application/pdf", "image/jpeg"]),
            Attribute::text("media-default", message::KEYWORD, "na_letter_8.5x11in"),
            words("media-supported", message::KEYWORD, &["iso_a4_210x297mm", "na_letter_8.5x11in", "custom_min_100x100mm", "om_card_54x86mm", "nonsense"]),
            Attribute::number("media-left-margin-supported", message::INTEGER, 423),
            words("sides-supported", message::KEYWORD, &["one-sided", "two-sided-long-edge", "two-sided-short-edge"]),
            Attribute::text("sides-default", message::KEYWORD, "one-sided"),
            Attribute::yes("color-supported", true),
            Attribute::new("copies-supported", vec![copies]),
            Attribute::new("operations-supported", [2, 4, 5, 6, 8, 9, 10, 11, 60].map(|one| Value::number(message::ENUM, one)).to_vec()),
        ],
    )
}

/// Printers that are not there: what they are sent, and what they print.
#[derive(Default)]
struct Far {
    now: u64,
    chance: Option<Chance>,
    /// By host: what each was asked, with its document.
    asked: Rc<RefCell<BTreeMap<String, Vec<(Message, Vec<u8>)>>>>,
    slices: usize,
}
struct Line {
    host: String,
    came: Vec<u8>,
    head: Option<Body>,
    body: Vec<u8>,
    said: Vec<u8>,
    is_done: bool,
}
impl World for Far {
    type Link = Line;
    fn call(&mut self, host: &str, port: u16) -> Option<Line> {
        assert_eq!(port, 631);
        (host != "nowhere").then(|| Line { host: host.into(), came: vec![], head: None, body: vec![], said: vec![], is_done: false })
    }
    fn write(&mut self, line: &mut Line, from: &[u8]) -> Step {
        if line.host == "silent" {
            return Step::Later;
        }
        let count = from.len().min(1 + self.chance.as_mut().map_or(usize::MAX - 1, |chance| chance.below(self.slices)));
        line.came.extend_from_slice(&from[..count]);
        if line.head.is_none() {
            let Some(head) = Head::take(&mut line.came).unwrap() else { return Step::Bytes(count) };
            assert_eq!(head.first, "POST /ipp/print HTTP/1.1");
            assert_eq!((head.get("content-type"), head.get("host")), (Some("application/ipp"), Some(line.host.as_str())));
            line.head = Some(head.body(false).unwrap());
        }
        if !line.is_done && line.head.as_mut().unwrap().take(&mut line.came, &mut line.body).unwrap() {
            line.is_done = true;
            let (ask, used) = Message::read(&line.body).unwrap().unwrap();
            let mut answer = Message::answer(0, ask.id);
            match ask.code {
                printer::PRINTER_ATTRIBUTES => answer.groups.push(abilities()),
                2 | 5 | 6 | 9 => answer.groups.push(Group::new(message::JOB, vec![Attribute::number("job-id", message::INTEGER, 700), Attribute::number("job-state", message::ENUM, 9)])),
                _ => {}
            }
            self.asked.borrow_mut().entry(line.host.clone()).or_default().push((ask, line.body[used..].to_vec()));
            let bytes = answer.write();
            line.said = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            for part in bytes.chunks(100) {
                http::chunk(&mut line.said, part);
            }
            line.said.extend_from_slice(http::LAST);
        }
        Step::Bytes(count)
    }
    fn read(&mut self, line: &mut Line, to: &mut [u8]) -> Step {
        if line.said.is_empty() {
            return if line.is_done { Step::Over } else { Step::Later };
        }
        let count = line.said.len().min(to.len()).min(1 + self.chance.as_mut().map_or(usize::MAX - 1, |chance| chance.below(self.slices)));
        to[..count].copy_from_slice(&line.said[..count]);
        line.said.drain(..count);
        Step::Bytes(count)
    }
    fn now(&mut self) -> u64 {
        self.now += 10;
        self.now
    }
}

fn two() -> Vec<Known> {
    printer::known("ofis ipp://one/ipp/print\n\nthis is nothing\nofis ipp://again/\nevde ipp://two:631/ipp/print\n")
}
fn ask(code: u16, printer: &str) -> Message {
    let mut ask = Message::ask(code, 77);
    ask.group_mut(message::OPERATION).set(Attribute::text("printer-uri", message::URI, &format!("ipp://localhost/printers/{printer}")));
    ask
}
fn post(message: &Message, document: &[u8], in_pieces: bool) -> Vec<u8> {
    let whole = [message.write(), document.to_vec()].concat();
    let mut out = b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/ipp\r\n".to_vec();
    if in_pieces {
        out.extend_from_slice(b"Transfer-Encoding: chunked\r\nExpect: 100-continue\r\n\r\n");
        for part in whole.chunks(999) {
            http::chunk(&mut out, part);
        }
        out.extend_from_slice(http::LAST);
    } else {
        out.extend_from_slice(format!("Content-Length: {}\r\n\r\n", whole.len()).as_bytes());
        out.extend_from_slice(&whole);
    }
    out
}
/// Give a caller this, piece by piece, and take the answers it gets: the numbers and what
/// follows.
fn talk(world: &mut Far, printers: &[Known], office: &mut Office, mut bytes: &[u8]) -> Vec<(u16, Vec<u8>)> {
    let (mut caller, mut heard, mut quiet) = (Caller::default(), Vec::new(), 0);
    while quiet < 5000 {
        let count = bytes.len().min(5000);
        if caller.has_room() && count != 0 {
            caller.receive(&bytes[..count]);
            bytes = &bytes[count..];
        }
        let any = caller.go(world, printers, office);
        heard.append(&mut caller.output);
        quiet = if any { 0 } else { quiet + 1 };
    }
    assert!(bytes.is_empty() || caller.is_over());
    assert!(!caller.is_busy());
    let mut all = Vec::new();
    while let Some(head) = Head::take(&mut heard).unwrap() {
        let mut said = Vec::new();
        if head.status() != Some(100) {
            assert!(head.body(true).unwrap().take(&mut heard, &mut said).unwrap());
        }
        all.push((head.status().unwrap(), said));
    }
    assert!(heard.is_empty());
    all
}
fn answer(all: &[(u16, Vec<u8>)]) -> Message {
    let last = all.last().unwrap();
    assert_eq!(last.0, 200);
    Message::read(&last.1).unwrap().unwrap().0
}

#[test]
fn messages_are_read_as_they_were_written() {
    let mut one = ask(2, "ofis");
    one.group_mut(message::JOB).set(Attribute::number("copies", message::INTEGER, 3));
    let begins = Value { tag: 0x34, bytes: vec![] };
    let ends = Value { tag: 0x37, bytes: vec![] };
    let member = |name| Value::text(0x4a, name);
    let nested = vec![begins.clone(), member("media-size"), begins.clone(), member("x-dimension"), Value::number(message::INTEGER, 21000), ends.clone(), member("media-type"), Value::text(message::KEYWORD, "photo"), ends.clone(), begins, member("media-type"), Value::text(message::KEYWORD, "plain"), ends];
    one.group_mut(message::JOB).set(Attribute::new("media-col", nested));
    let bytes = one.write();
    assert_eq!(Message::read(&[&bytes[..], b"%PDF"].concat()), Ok(Some((one.clone(), bytes.len()))));
    for end in 0..bytes.len() {
        assert_eq!(Message::read(&bytes[..end]), Ok(None));
    }
    let all = message::collections(one.group(message::JOB).unwrap().get("media-col").unwrap());
    let types: Vec<_> = all.iter().map(|one| one.iter().map(|&(name, value)| (name, value.as_text().unwrap())).collect::<Vec<_>>()).collect();
    assert_eq!(types, [[("media-type", "photo")], [("media-type", "plain")]]);

    assert_eq!(Message::read(b"\x05\x00\0\0\0\0\0\0\x03"), Err(Broken));
    // Something about nothing, and another value of nothing.
    assert_eq!(Message::read(b"\x02\x00\0\0\0\0\0\0\x44\0\x01a\0\0\x03"), Err(Broken));
    assert_eq!(Message::read(b"\x02\x00\0\0\0\0\0\0\x01\x44\0\0\0\0\x03"), Err(Broken));
    assert_eq!(Value { tag: 0x35, bytes: b"\0\x02tr\0\x04kurt".to_vec() }.as_text(), Some("kurt"));
    assert_eq!(Value { tag: 0x35, bytes: b"\xff\xfftr".to_vec() }.as_text(), None);
}

#[test]
fn chance_breaks_nothing() {
    let mut chance = Chance(0x5eed);
    let seeds = [post(&ask(2, "ofis"), b"%PDF-1.7 kurt", true), post(&ask(0x4002, "ofis"), b"", false), b"GET /printers/ofis.ppd HTTP/1.1\r\n\r\n".to_vec()];
    for round in 0..3000 {
        let mut bytes = seeds[round % seeds.len()].clone();
        for _ in 0..=chance.below(4) {
            let at = chance.below(bytes.len());
            match chance.below(3) {
                0 => bytes[at] = chance.below(256) as u8,
                1 => drop(bytes.drain(at..(at + chance.below(9)).min(bytes.len()))),
                _ => bytes.insert(at, chance.below(256) as u8),
            }
        }
        let (mut caller, mut world, mut office) = (Caller::default(), Far::default(), Office::default());
        // Its printers are strict, so none is asked here.
        caller.receive(&bytes);
        for _ in 0..50 {
            caller.go(&mut world, &printer::known("evde ipp://nowhere/x"), &mut office);
        }
        let _ = Message::read(&bytes[bytes.len().min(80)..]);
    }
}

#[test]
fn pieces_end_where_they_say() {
    let take = |bytes: &[u8]| {
        let (mut body, mut out) = (Body::Chunks { left: 0, begun: false, last: false }, Vec::new());
        let mut input = Vec::new();
        for (n, &byte) in bytes.iter().enumerate() {
            input.push(byte);
            if body.take(&mut input, &mut out)? {
                return Ok((out, n + 1));
            }
        }
        Err(Broken)
    };
    assert_eq!(take(b"4\r\nkurt\r\nA;x=1\r\n0123456789\r\n0\r\nMore: x\r\n\r\nrest"), Ok((b"kurt0123456789".to_vec(), 42)));
    for broken in [&b"4\r\nkurtx\r\n0\r\n\r\n"[..], b"\r\n", b"-1\r\n", b"+4\r\nkurt\r\n", b"ffffffffffffffffff\r\n"] {
        assert_eq!(take(broken), Err(Broken));
    }
    let head = |text: &str| Head::take(&mut text.as_bytes().to_vec());
    assert!(head("POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n").unwrap().unwrap().body(false).is_err());
    assert!(head("POST / HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap().unwrap().body(false).is_err());
    assert_eq!(head("POST / HTTP/1.1\r\nContent-Length : 1\r\n\r\n"), Err(Broken));
    assert_eq!(Head::take(&mut vec![b'a'; 20_000]), Err(Broken));
}

#[test]
fn places_and_lists() {
    let place = Place::read("ipp://192.168.1.7/ipp/print").unwrap();
    assert_eq!((place.host.as_str(), place.port, place.path.as_str()), ("192.168.1.7", 631, "/ipp/print"));
    for same in ["ipp://yazici.local:8631/ipp/print", "ipp://[fe80::1]/x", "ipp://[fe80::1]:99/", "ipp://a/"] {
        assert_eq!(Place::read(same).unwrap().address(), same);
    }
    for none in ["http://a/", "ipp://", "ipp:///x", "ipp://a:0/", "ipp://a:70000/", "ipp://me@a/", "ipp://a/x y", "ipp://a/x\r\nHost:", "ipp://[a", "ipp://[a]b/"] {
        assert_eq!(Place::read(none), None, "{none}");
    }
    let all = two();
    assert_eq!(all.iter().map(|one| one.name.as_str()).collect::<Vec<_>>(), ["ofis", "evde"]);
    assert_eq!(printer::known(&printer::list(&all)), all);
    assert!(!printer::is_name("a/b") && !printer::is_name("") && !printer::is_name("a.ppd"));
}

#[test]
fn sheets_have_names_and_sizes() {
    assert_eq!(media::size("iso_a4_210x297mm"), Some((21000, 29700)));
    assert_eq!(media::size("na_letter_8.5x11in"), Some((21590, 27940)));
    assert_eq!(media::points((21000, 29700)), (595, 842));
    for none in ["", "a4", "x_1mm", "x_0x5mm", "x_1x2", "x_-1x2mm", "x_1..2x3mm", "x_999999x1mm"] {
        assert_eq!(media::size(none), None, "{none}");
    }
    assert_eq!(media::short("iso_a4_210x297mm").as_deref(), Some("A4"));
    assert_eq!(media::short("om_card_54x86mm").as_deref(), Some("w153h244"));
    for (word, full) in [
        ("A4", "iso_a4_210x297mm"),
        ("letter", "na_letter_8.5x11in"),
        ("iso_a4_210x297mm", "iso_a4_210x297mm"),
        ("Custom.210x297mm", "custom_wolfos_210x297mm"),
        ("Custom.595x842", "iso_a4_210x297mm"),
        ("w612h792", "na_letter_8.5x11in"),
        ("Custom.153x244", "custom_wolfos_54.0x86.1mm"),
        ("Custom.153ptx244pt", "custom_wolfos_54.0x86.1mm"),
    ] {
        assert_eq!(media::full(word).as_deref(), Some(full), "{word}");
    }
    for none in ["", "auto", "Custom.", "Custom.0x0", "wide", "w1", "Custom.99999999x99999999"] {
        assert_eq!(media::full(none), None, "{none}");
    }
}

#[test]
fn printers_are_listed_with_what_they_can() {
    for slices in [0, 1, 7, 300] {
        let mut world = Far { chance: (slices != 0).then_some(Chance(slices as u64)), slices, ..Far::default() };
        let mut office = Office::default();
        let mut printers = two();
        printers.push(Known { name: "yok".into(), place: Place::read("ipp://nowhere/x").unwrap() });
        let all = answer(&talk(&mut world, &printers, &mut office, &post(&ask(0x4002, ""), b"", false)));
        assert_eq!((all.code, all.id), (0, 77));
        let about: Vec<&Group> = all.groups.iter().filter(|one| one.tag == message::PRINTER).collect();
        assert_eq!(about.iter().map(|one| one.word("printer-name").unwrap()).collect::<Vec<_>>(), ["ofis", "evde", "yok"]);
        assert_eq!(about[0].word("printer-uri-supported"), Some("ipp://localhost/printers/ofis"));
        assert_eq!(about.iter().map(|one| one.number("printer-type").unwrap()).collect::<Vec<_>>(), [0x2205e, 0x205e, 0x2006]);
        assert_eq!(about.iter().map(|one| one.yes("printer-is-accepting-jobs").unwrap()).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(about[0].get("operations-supported").unwrap().values.len(), 8);
        assert!(about.iter().all(|one| one.word("job-sheets-supported") == Some("none") && one.get("job-sheets-default").unwrap().values.len() == 2));

        // Only some of it, of the first.
        let mut one = Message::ask(0x4001, 5);
        one.group_mut(message::OPERATION).set(words("requested-attributes", message::KEYWORD, &["printer-name", "copies-supported"]));
        let one = answer(&talk(&mut world, &printers, &mut office, &post(&one, b"", true)));
        assert_eq!(one.groups[1].all.iter().map(|one| one.name.as_str()).collect::<Vec<_>>(), ["printer-name", "copies-supported"]);

        assert_eq!(answer(&talk(&mut world, &printers, &mut office, &post(&ask(0xb, "kim"), b"", false))).code, 0x406);
        assert_eq!(answer(&talk(&mut world, &[], &mut office, &post(&ask(0x4001, ""), b"", false))).code, 0x406);
        assert_eq!(answer(&talk(&mut world, &printers, &mut office, &post(&ask(0x4005, ""), b"", false))).code, 0x406);
        assert_eq!(answer(&talk(&mut world, &printers, &mut office, &post(&ask(0x4009, ""), &[7; 200_000], false))).code, 0x501);
    }
}

#[test]
fn a_document_reaches_its_printer_whole() {
    let mut chance = Chance(99);
    let document: Vec<u8> = b"%PDF-1.7\n".iter().copied().chain((0..300_000).map(|_| chance.below(256) as u8)).collect();
    for (slices, in_pieces) in [(0, false), (5000, true), (900, false)] {
        let mut world = Far { chance: (slices != 0).then_some(Chance(slices as u64)), slices, ..Far::default() };
        let mut office = Office::default();
        let mut job = ask(2, "evde");
        job.group_mut(message::OPERATION).set(Attribute::text("document-format", message::FORMAT, "application/octet-stream"));
        job.group_mut(message::OPERATION).set(Attribute::text("job-name", message::NAME, "şiir"));
        let group = job.group_mut(message::JOB);
        group.all = vec![
            Attribute::text("PageSize", message::NAME, "A4"),
            Attribute::text("Duplex", message::NAME, "DuplexNoTumble"),
            Attribute::text("ColorModel", message::NAME, "Gray"),
            Attribute::text("StpQuality", message::NAME, "High"),
            Attribute::number("copies", message::INTEGER, 2),
            words("job-sheets", message::NAME, &["none", "none"]),
        ];
        // The next question comes on the same line.
        let mut then = Message::ask(9, 78);
        then.group_mut(message::OPERATION).set(Attribute::text("job-uri", message::URI, "ipp://localhost/jobs/1"));
        let all = talk(&mut world, &two(), &mut office, &[post(&job, &document, in_pieces), post(&then, b"", false)].concat());
        for (status, said) in all.iter().filter(|one| one.0 != 100) {
            let (answer, _) = Message::read(said).unwrap().unwrap();
            assert_eq!((*status, answer.code), (200, 0));
            let group = answer.group(message::JOB).unwrap();
            assert_eq!((group.number("job-id"), group.word("job-uri"), group.word("job-printer-uri")), (Some(1), Some("ipp://localhost/jobs/1"), Some("ipp://localhost/printers/evde")));
        }
        assert_eq!(all.len(), 2 + usize::from(in_pieces));
        let asked = world.asked.borrow();
        let asked = &asked["two"];
        assert!(asked[0].1 == document);
        let first = asked[0].0.group(message::OPERATION).unwrap();
        assert_eq!(first.all.iter().map(|one| one.name.as_str()).collect::<Vec<_>>(), ["attributes-charset", "attributes-natural-language", "printer-uri", "document-format", "job-name"]);
        assert_eq!((first.word("printer-uri"), first.word("document-format"), first.word("job-name")), (Some("ipp://two/ipp/print"), Some("application/pdf"), Some("şiir")));
        let job = asked[0].0.group(message::JOB).unwrap();
        assert_eq!((job.word("media"), job.word("sides"), job.word("print-color-mode"), job.number("copies"), job.all.len()), (Some("iso_a4_210x297mm"), Some("two-sided-long-edge"), Some("monochrome"), Some(2), 4));
        assert_eq!((asked[1].0.code, asked[1].0.groups[0].number("job-id")), (9, Some(700)));
    }
}

#[test]
fn a_printer_that_is_not_there_is_said_to_be() {
    let mut world = Far::default();
    for host in ["nowhere", "silent"] {
        let printers = printer::known(&format!("yok ipp://{host}/ipp/print"));
        let answer = answer(&talk(&mut world, &printers, &mut Office::default(), &post(&ask(2, "yok"), &vec![b'%'; 300_000], false)));
        assert_eq!((answer.code, answer.id), (0x502, 77));
    }
    let answer = answer(&talk(&mut world, &two(), &mut Office::default(), &post(&{
        let mut one = Message::ask(8, 3);
        one.group_mut(message::OPERATION).set(Attribute::text("job-uri", message::URI, "ipp://localhost/jobs/12"));
        one
    }, b"", false)));
    assert_eq!(answer.code, 0x406);
}

#[test]
fn many_jobs_keep_their_numbers() {
    let (mut world, mut office) = (Far::default(), Office::default());
    let one = post(&ask(5, "ofis"), b"", false);
    let first = |answer: Message| answer.group(message::JOB).unwrap().number("job-id");
    assert_eq!(first(answer(&talk(&mut world, &two(), &mut office, &one))), Some(1));
    assert_eq!(first(answer(&talk(&mut world, &two(), &mut office, &one))), Some(1));
    assert_eq!(first(answer(&talk(&mut world, &two(), &mut office, &post(&ask(5, "evde"), b"", false)))), Some(2));
}

#[test]
fn the_older_file_says_what_the_printer_can() {
    let known = &two()[0];
    let text = ppd::make(known, &abilities());
    for line in [
        "*PPD-Adobe: \"4.3\"",
        "*NickName: \"Kurt Laser 5\"",
        "*Manufacturer: \"Kurt\"",
        "*ColorDevice: True",
        "*cupsFilter2: \"application/pdf application/pdf 0 -\"",
        "*DefaultPageSize: Letter",
        "*PageSize A4/A4: \"\"",
        "*PageSize w153h244/w153h244: \"\"",
        "*PaperDimension A4: \"595 842\"",
        "*ImageableArea A4: \"12 12 583 830\"",
        "*DefaultDuplex: None",
        "*DefaultColorModel: RGB",
    ] {
        assert!(text.lines().any(|one| one == line), "{line}\n{text}");
    }
    assert!(text.lines().all(|line| line.len() < 256 && line.is_ascii()));
    assert!(!text.contains("min") && !text.contains("nonsense"));
    let mut world = Far::default();
    let get = |path: &str| format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").into_bytes();
    let all = talk(&mut world, &two(), &mut Office::default(), &[get("/printers/ofis.ppd"), get("/printers/kim.ppd"), get("/")].concat());
    assert_eq!(all.iter().map(|one| one.0).collect::<Vec<_>>(), [200, 404, 404]);
    assert_eq!(String::from_utf8(all[0].1.clone()).unwrap(), text);
    assert_eq!(ppd::chosen("Resolution", "600dpi"), None);
}

#[test]
fn what_is_no_question_ends_it() {
    for bytes in [&b"kurt\r\n\r\n"[..], b"PUT / HTTP/1.1\r\n\r\n", b"POST / HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc", b"POST / HTTP/1.1\r\nContent-Length: x\r\n\r\n"] {
        assert_eq!(talk(&mut Far::default(), &two(), &mut Office::default(), bytes), [(400, vec![])]);
    }
}

#[test]
fn a_document_says_what_it_is() {
    assert_eq!(printer::format_of(b"%PDF-1.4"), Some("application/pdf"));
    assert_eq!(printer::format_of(b"RaS2...."), Some("image/pwg-raster"));
    assert_eq!(printer::format_of(b"kurt"), None);
    let mut world = Far::default();
    let place = Place::read("ipp://one/ipp/print").unwrap();
    let mut errand = Errand::new(&mut world, &place, &printer::what_it_is(&place, 9), false);
    while errand.answer().is_none() {
        errand.go(&mut world);
    }
    let about = printer::about(errand.answer().unwrap().unwrap()).unwrap().to_owned();
    assert!(printer::takes(&about, "Application/PDF") && !printer::takes(&about, "image/png"));
}

#[test]
fn pages_of_pixels_become_a_document() {
    let mut chance = Chance(5);
    let (wide, high) = (1240, 1754);
    let mut page = vec![0xff_ffffu32; wide * high];
    for at in 0..page.len() {
        if at / wide % 40 < 12 && chance.below(3) == 0 {
            page[at] = 0;
        }
    }
    let mut colours = page.clone();
    (0..5000).for_each(|at| colours[at * 7] = chance.below(1 << 24) as u32);
    let mut pages = Pages::default();
    let mut document = pages.page((595, 842), &page, wide);
    assert!(document.len() < wide * high / 4, "{}", document.len());
    document.extend(pages.page((842, 595), &colours, wide));
    // Longer than anything can be named from.
    let noise: Vec<u32> = (0..70_000).map(|_| chance.below(1 << 24) as u32).collect();
    document.extend(pages.page((100, 100), &noise, 350));
    document.extend(pages.end());
    assert_eq!(crate::printer::format_of(&document), Some("application/pdf"));
    if let Some(path) = std::env::var_os("WOLFOS_PAGES_OUT") {
        std::fs::write(path, &document).unwrap();
    }

    // Every object is where the table says.
    let find = |what: &[u8], from: usize| document[from..].windows(what.len()).position(|part| part == what).map(|at| at + from).unwrap();
    let number = |at: usize| document[at..].iter().take_while(|byte| byte.is_ascii_digit()).fold(0, |all, byte| all * 10 + usize::from(byte - b'0'));
    let table = number(find(b"startxref\n", 0) + 10);
    assert!(document[table..].starts_with(b"xref\n0 12\n"));
    for object in 1..12 {
        let place = number(table + 10 + 20 * object);
        assert!(document[place..].starts_with(format!("{object} 0 obj\n").as_bytes()), "{object}");
    }
    // The pixels come out as they went in.
    let mut from = 0;
    for (pixels, each) in [(&page, 1), (&colours, 3), (&noise, 3)] {
        let at = find(b"/FlateDecode/Length ", from);
        let stream = find(b"stream\n", at) + 7;
        let count = number(at + 20);
        let bytes = inflated(&document[stream..stream + count]);
        from = stream + count;
        assert_eq!(bytes.len(), pixels.len() * each);
        assert!(bytes.chunks(each).zip(pixels.iter()).all(|(bytes, pixel)| *bytes == pixel.to_be_bytes()[1..][..each]));
    }
}

/// What zlib's fixed codes say, by the book.
fn inflated(bytes: &[u8]) -> Vec<u8> {
    assert_eq!((bytes[0] & 15, u16::from_be_bytes([bytes[0], bytes[1]]) % 31), (8, 0));
    let mut at = 16;
    let mut bit = || {
        let bit = bytes[at / 8] >> (at % 8) & 1;
        at += 1;
        u32::from(bit)
    };
    assert_eq!([bit(), bit(), bit()], [1, 1, 0]);
    let mut out = Vec::new();
    loop {
        let mut code = (0..7).fold(0, |code, _| code * 2 + bit());
        let symbol = if code < 0x18 {
            256 + code
        } else {
            code = code * 2 + bit();
            match code {
                0x30..=0xbf => code - 0x30,
                0xc0..=0xc7 => 280 + code - 0xc0,
                _ => 144 + code * 2 + bit() - 0x190,
            }
        };
        let mut more = |count: u32| (0..count).fold(0, |all, n| all | bit() << n);
        match symbol {
            0..=255 => out.push(symbol as u8),
            256 => break,
            _ => {
                let long = symbol - 257;
                let count = match long {
                    28 => 258,
                    0..=7 => 3 + long,
                    _ => 3 + ((4 + long % 4) << (long / 4 - 1)) + more(long / 4 - 1),
                };
                let far = (0..5).fold(0, |all, _| all * 2 + more(1));
                let back = if far < 4 { 1 + far } else { 1 + ((2 + far % 2) << (far / 2 - 1)) + more(far / 2 - 1) };
                (0..count).for_each(|_| out.push(out[out.len() - back as usize]));
            }
        }
    }
    let (a, b) = out.iter().fold((1u32, 0u32), |(a, b), &byte| ((a + u32::from(byte)) % 65521, (b + a + u32::from(byte)) % 65521));
    assert_eq!(bytes[bytes.len() - 4..], (b << 16 | a).to_be_bytes());
    out
}
