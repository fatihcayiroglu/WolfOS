//! `NSXMLParser`, which tells its delegate what stands in a document, and the
//! parts of a person's name (ADR-0584).

use alloc::{string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};
use wolfos_macho::xml::{Event, Reader, Why, text_of};

use super::{Held, alike, list, put_error, table, text};
use crate::objc::{self, Id, Own, Sel, class, does, keeping, keeps, kept, sel, send};

#[derive(Default)]
struct Parser {
    bytes: Held,
    /// Whom it tells; it does not hold them.
    delegate: Cell<Id>,
    spaces: Cell<bool>,
    prefixes: Cell<bool>,
    outside: Cell<bool>,
    stopped: Cell<bool>,
    place: Cell<(usize, usize)>,
    wrong: Held,
    /// What each prefix means, those of the innermost element last, with how deep that is.
    known: RefCell<Vec<(usize, String, String)>>,
    deep: Cell<usize>,
}
keeps!(Parser);
/// Before the name, given, middle, family, behind it, and how they are called.
#[derive(Default)]
struct Person([Held; 6]);
keeps!(Person);
#[derive(Default)]
struct Style(Cell<isize>);
keeps!(Style);

pub const CLASSES: &[Own] = &[
    Own { name: "NSXMLParser", parent: "NSObject", keeps: keeping::<Parser>(), does: does! {
        "initWithData:" init; "initWithContentsOfURL:" init_url; "initWithStream:" init_stream; "setDelegate:" set_delegate; "delegate" delegate; "parse" parse; "abortParsing" stop; "parserError" wrong;
        "lineNumber" line; "columnNumber" column; "shouldProcessNamespaces" spaces; "setShouldProcessNamespaces:" set_spaces; "shouldReportNamespacePrefixes" prefixes;
        "setShouldReportNamespacePrefixes:" set_prefixes; "shouldResolveExternalEntities" outside; "setShouldResolveExternalEntities:" set_outside; "publicID" super::none; "systemID" super::none;
    }, class_does: &[] },
    Own { name: "NSPersonNameComponents", parent: "NSObject", keeps: keeping::<Person>(), does: does! {
        "namePrefix" part::<0>; "givenName" part::<1>; "middleName" part::<2>; "familyName" part::<3>; "nameSuffix" part::<4>; "nickname" part::<5>;
        "setNamePrefix:" set_part::<0>; "setGivenName:" set_part::<1>; "setMiddleName:" set_part::<2>; "setFamilyName:" set_part::<3>; "setNameSuffix:" set_part::<4>; "setNickname:" set_part::<5>;
        "isEqual:" person_equal; "hash" person_hash; "copyWithZone:" person_copy;
    }, class_does: &[] },
    Own { name: "NSPersonNameComponentsFormatter", parent: "NSFormatter", keeps: keeping::<Style>(), does: does! {
        "style" style; "setStyle:" set_style; "stringFromPersonNameComponents:" person_text;
    }, class_does: does! { "localizedStringFromPersonNameComponents:style:options:" person_text_as; } },
];

macro_rules! kept_words {
    ($($get:ident $set:ident $field:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            kept::<Parser>(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            kept::<Parser>(object).$field.set(value);
        }
    )*};
}
kept_words! {
    delegate set_delegate delegate Id;
    spaces set_spaces spaces bool;
    prefixes set_prefixes prefixes bool;
    // What is outside of a document is never read: the delegate alone could give it.
    outside set_outside outside bool;
}
extern "C" fn init(object: Id, _: Sel, bytes: Id) -> Id {
    kept::<Parser>(object).bytes.set(bytes);
    object
}
extern "C" fn init_url(object: Id, name: Sel, url: Id) -> Id {
    let bytes = send!(class("NSData").cast(), "dataWithContentsOfURL:", url);
    if bytes.is_null() {
        objc::release(object);
        return null_mut();
    }
    init(object, name, bytes)
}
extern "C" fn init_stream(object: Id, name: Sel, stream: Id) -> Id {
    if send!(stream, "streamStatus"; usize) == 0 {
        send!(stream, "open"; ());
    }
    let (mut all, mut part) = (Vec::new(), [0u8; 4096]);
    loop {
        let count = send!(stream, "read:maxLength:", part.as_mut_ptr(), part.len(); isize);
        let Some(more) = usize::try_from(count).ok().filter(|&n| n > 0).and_then(|n| part.get(..n)) else { break };
        all.extend_from_slice(more);
    }
    init(object, name, objc::autorelease(list::data(all)))
}
extern "C" fn stop(object: Id, _: Sel) {
    kept::<Parser>(object).stopped.set(true);
}
extern "C" fn wrong(object: Id, _: Sel) -> Id {
    kept::<Parser>(object).wrong.get()
}
extern "C" fn line(object: Id, _: Sel) -> isize {
    kept::<Parser>(object).place.get().0 as isize
}
extern "C" fn column(object: Id, _: Sel) -> isize {
    kept::<Parser>(object).place.get().1 as isize
}

impl Parser {
    /// What a name's prefix means, and the name without it.
    fn meaning<'a>(&self, name: &'a str) -> (String, &'a str) {
        let (prefix, short) = name.split_once(':').unwrap_or(("", name));
        let known = self.known.borrow();
        known.iter().rev().find(|one| one.1 == prefix).map_or_else(|| (String::new(), if prefix.is_empty() { short } else { name }), |one| (one.2.clone(), short))
    }
    /// The delegate, if it wants to hear this.
    fn hears(&self, name: Sel) -> Option<Id> {
        let delegate = self.delegate.get();
        (!delegate.is_null() && objc::responds(delegate, name)).then_some(delegate)
    }
    fn tell(&self, object: Id, event: &Event) {
        match *event {
            Event::Start { name, attributes } => self.start(object, name, attributes),
            Event::End { name } => self.end(object, name),
            Event::Text(words) => {
                if let Some(to) = self.hears(sel!("parser:foundCharacters:")) {
                    send!(to, "parser:foundCharacters:", object, text::make(words); ());
                }
            }
            Event::Kept(words) => {
                if let Some(to) = self.hears(sel!("parser:foundCDATA:")) {
                    send!(to, "parser:foundCDATA:", object, objc::autorelease(list::data(words.into())); ());
                } else {
                    self.tell(object, &Event::Text(words));
                }
            }
            Event::Comment(words) => {
                if let Some(to) = self.hears(sel!("parser:foundComment:")) {
                    send!(to, "parser:foundComment:", object, text::make(words); ());
                }
            }
            Event::Instruction { name, text: words } => {
                if let Some(to) = self.hears(sel!("parser:foundProcessingInstructionWithTarget:data:")) {
                    send!(to, "parser:foundProcessingInstructionWithTarget:data:", object, text::make(name), text::make(words); ());
                }
            }
            Event::Entity { name, value } => {
                if let Some(to) = self.hears(sel!("parser:foundInternalEntityDeclarationWithName:value:")) {
                    send!(to, "parser:foundInternalEntityDeclarationWithName:value:", object, text::make(name), text::make(value); ());
                }
            }
        }
    }
    fn start(&self, object: Id, name: &str, attributes: &[(String, String)]) {
        self.deep.set(self.deep.get() + 1);
        let mut given = Vec::new();
        for (key, value) in attributes {
            let prefix = if key == "xmlns" { Some("") } else { key.strip_prefix("xmlns:") };
            if let (true, Some(prefix)) = (self.spaces.get(), prefix) {
                self.known.borrow_mut().push((self.deep.get(), prefix.into(), value.clone()));
                if let (true, Some(to)) = (self.prefixes.get(), self.hears(sel!("parser:didStartMappingPrefix:toURI:"))) {
                    send!(to, "parser:didStartMappingPrefix:toURI:", object, text::make(prefix), text::make(value); ());
                }
            } else {
                given.push((text::make(key), text::make(value)));
            }
        }
        if let Some(to) = self.hears(sel!("parser:didStartElement:namespaceURI:qualifiedName:attributes:")) {
            let (short, space, full) = self.names(name);
            send!(to, "parser:didStartElement:namespaceURI:qualifiedName:attributes:", object, short, space, full, table::make(&given); ());
        }
    }
    fn end(&self, object: Id, name: &str) {
        if let Some(to) = self.hears(sel!("parser:didEndElement:namespaceURI:qualifiedName:")) {
            let (short, space, full) = self.names(name);
            send!(to, "parser:didEndElement:namespaceURI:qualifiedName:", object, short, space, full; ());
        }
        let deep = self.deep.get();
        self.deep.set(deep - 1);
        while let Some((_, prefix, _)) = { let last = self.known.borrow_mut().pop_if(|one| one.0 == deep); last } {
            if let (true, Some(to)) = (self.prefixes.get(), self.hears(sel!("parser:didEndMappingPrefix:"))) {
                send!(to, "parser:didEndMappingPrefix:", object, text::make(&prefix); ());
            }
        }
    }
    fn names(&self, name: &str) -> (Id, Id, Id) {
        if !self.spaces.get() {
            return (text::make(name), null_mut(), null_mut());
        }
        let (space, short) = self.meaning(name);
        (text::make(short), text::make(&space), text::make(name))
    }
}
extern "C" fn parse(object: Id, _: Sel) -> bool {
    let it = kept::<Parser>(object);
    // The program may let go of it while it is told something.
    objc::autorelease(objc::retain(object));
    it.stopped.set(false);
    it.wrong.set(null_mut());
    it.known.borrow_mut().clear();
    it.deep.set(0);
    let done = text_of(&list::bytes_of(it.bytes.get())).and_then(|all| {
        if let Some(to) = it.hears(sel!("parserDidStartDocument:")) {
            send!(to, "parserDidStartDocument:", object; ());
        }
        let mut reader = Reader::new(&all);
        // Lines are counted on from where they were counted last.
        let mut last = (0, 1, 1);
        let mut count = |reader: &Reader| {
            for c in all[last.0..reader.at()].chars() {
                (last.1, last.2) = if c == '\n' { (last.1 + 1, 1) } else { (last.1, last.2 + 1) };
            }
            last.0 = reader.at();
            it.place.set((last.1, last.2));
        };
        let done = reader.read(|reader, event| {
            count(reader);
            it.tell(object, &event);
            !it.stopped.get()
        });
        count(&reader);
        done
    });
    match done {
        Ok(()) => {
            if let Some(to) = it.hears(sel!("parserDidEndDocument:")) {
                send!(to, "parserDidEndDocument:", object; ());
            }
            !it.stopped.get()
        }
        Err(why) => {
            let mut error = null_mut();
            put_error(&raw mut error, "NSXMLParserErrorDomain", why as i64);
            it.wrong.set(error);
            if let (false, Some(to)) = (why == Why::Stopped, it.hears(sel!("parser:parseErrorOccurred:"))) {
                send!(to, "parser:parseErrorOccurred:", object, error; ());
            }
            false
        }
    }
}

// Names of persons.

extern "C" fn part<const N: usize>(object: Id, _: Sel) -> Id {
    kept::<Person>(object).0[N].get()
}
extern "C" fn set_part<const N: usize>(object: Id, _: Sel, value: Id) {
    kept::<Person>(object).0[N].set_copy(value);
}
fn parts(object: Id) -> [Id; 6] {
    core::array::from_fn(|n| kept::<Person>(object).0[n].get())
}
extern "C" fn person_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSPersonNameComponents")) && parts(object).into_iter().zip(parts(other)).all(|(a, b)| alike(a, b))
}
extern "C" fn person_hash(object: Id, _: Sel) -> usize {
    parts(object).into_iter().filter(|one| !one.is_null()).fold(0, |all, one| all ^ send!(one, "hash"; usize))
}
extern "C" fn person_copy(object: Id, _: Sel, _: usize) -> Id {
    let new = objc::new("NSPersonNameComponents");
    for (n, one) in parts(object).into_iter().enumerate() {
        kept::<Person>(new).0[n].set(one);
    }
    new
}
extern "C" fn style(object: Id, _: Sel) -> isize {
    kept::<Style>(object).0.get()
}
extern "C" fn set_style(object: Id, _: Sel, style: isize) {
    kept::<Style>(object).0.set(style);
}
extern "C" fn person_text(object: Id, name: Sel, person: Id) -> Id {
    person_text_as(null_mut(), name, person, style(object, name), 0)
}
/// Short is one name, medium two, long all of them, and abbreviated their first letters.
extern "C" fn person_text_as(_: Id, _: Sel, person: Id, style: isize, _: usize) -> Id {
    let all = if person.is_null() { Default::default() } else { parts(person).map(|one| if one.is_null() { String::new() } else { text::shown(one) }) };
    let [before, given, middle, family, behind, called] = &all;
    let first = if called.is_empty() || style != 1 { given } else { called };
    let words: Vec<&str> = match style {
        1 if first.is_empty() => [family.as_str()].into(),
        1 => [first.as_str()].into(),
        3 => [before, given, middle, family, behind].map(String::as_str).into(),
        _ => [given, family].map(String::as_str).into(),
    };
    let words = words.into_iter().filter(|word| !word.is_empty());
    text::make(&if style == 4 { words.filter_map(|word| word.chars().next()).collect::<String>() } else { words.collect::<Vec<_>>().join(" ") })
}
