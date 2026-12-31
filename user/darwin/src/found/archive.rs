//! Objects as a file has them (ADR-0581): `NSKeyedArchiver` writes them, each with what it
//! keeps under names, and `NSKeyedUnarchiver` makes them again. Nib files are such archives.

use alloc::{borrow::ToOwned, collections::BTreeMap, format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{Held, Range, bundle, dates, list, number, put_error, raise, styled, table, text};
use crate::{
    block,
    objc::{self, Class, Does, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw::{self, maybe},
};
use wolfos_cocoa::shape::{Point, Rect, Size};
use wolfos_macho::plist::{self, Value};

/// What is read: all objects of the archive, and those that were made of them.
#[derive(Default)]
pub struct Reader {
    objects: RefCell<Vec<Value>>,
    top: RefCell<Option<Value>>,
    made: RefCell<BTreeMap<u64, Held>>,
    /// The numbers of those that are being made, the last one now.
    within: RefCell<Vec<u64>>,
    /// Classes by the names that the archive has for them.
    names: RefCell<BTreeMap<String, usize>>,
    delegate: Held,
    /// Only objects of these classes may be made, if a program says so.
    allowed: RefCell<Option<Vec<usize>>>,
    strict: Cell<bool>,
    /// Instead of throwing it is kept here what is wrong.
    quiet: Cell<bool>,
    wrong: Cell<bool>,
    /// Whose nib file it is, and what was made for it.
    bundle: Held,
    /// What is in a nib file and not known here is less than what a program says itself.
    is_nib: Cell<bool>,
}
keeps!(Reader);
/// What is written: the objects as they are listed, and which of them is which.
struct Writer {
    objects: RefCell<Vec<Value>>,
    known: RefCell<BTreeMap<usize, u64>>,
    classes: RefCell<BTreeMap<String, u64>>,
    /// Those being written, the archive's own table first.
    within: RefCell<Vec<Vec<(String, Value)>>>,
    names: RefCell<BTreeMap<usize, String>>,
    /// They are not to go before all is written.
    kept: RefCell<Vec<Held>>,
    into: Held,
    delegate: Held,
    strict: Cell<bool>,
    xml: Cell<bool>,
    done: Cell<bool>,
}
impl Default for Writer {
    fn default() -> Self {
        Self {
            objects: RefCell::new([Value::Text("$null".into())].into()),
            known: RefCell::default(),
            classes: RefCell::default(),
            within: RefCell::new([Vec::new()].into()),
            names: RefCell::default(),
            kept: RefCell::default(),
            into: Held::default(),
            delegate: Held::default(),
            strict: Cell::default(),
            xml: Cell::default(),
            done: Cell::default(),
        }
    }
}
keeps!(Writer);

pub const CLASSES: &[Own] = &[
    Own { name: "NSCoder", parent: "NSObject", keeps: None, does: does! {
        "allowsKeyedCoding" yes; "requiresSecureCoding" no; "decodeObjectOfClass:forKey:" get_of_one; "encodeConditionalObject:forKey:" put_object; "systemVersion" version; "failWithError:" super::none;
        "decodePropertyListForKey:" get_object; "decodeTopLevelObjectForKey:error:" get_object; "decodeTopLevelObjectOfClass:forKey:error:" get_of_one;
    }, class_does: &[] },
    Own { name: "NSKeyedUnarchiver", parent: "NSCoder", keeps: keeping::<Reader>(), does: does! {
        "initForReadingWithData:" init_read; "initForReadingFromData:error:" init_read_or_why; "finishDecoding" block::nothing; "containsValueForKey:" has; "decodeObjectForKey:" get_object;
        "decodeObjectOfClass:forKey:" get_of_one; "decodeObjectOfClasses:forKey:" get_of_many; "decodeTopLevelObjectOfClass:forKey:error:" get_of_one; "decodeTopLevelObjectOfClasses:forKey:error:" get_of_many;
        "decodeBoolForKey:" get_truth; "decodeIntForKey:" get_whole; "decodeInt32ForKey:" get_whole; "decodeInt64ForKey:" get_whole; "decodeIntegerForKey:" get_whole; "decodeFloatForKey:" get_short; "decodeDoubleForKey:" get_real;
        "decodeBytesForKey:returnedLength:" get_bytes; "decodePointForKey:" get_point; "decodeSizeForKey:" get_size; "decodeRectForKey:" get_rect; "delegate" delegate; "setDelegate:" set_delegate;
        "setClass:forClassName:" set_class; "classForClassName:" class_for; "requiresSecureCoding" is_strict; "setRequiresSecureCoding:" set_strict; "decodingFailurePolicy" policy; "setDecodingFailurePolicy:" set_policy; "error" error;
    }, class_does: does! {
        "unarchiveObjectWithData:" from_data; "unarchiveObjectWithFile:" from_file; "unarchiveTopLevelObjectWithData:error:" from_data_or_why; "unarchivedObjectOfClass:fromData:error:" from_data_one;
        "unarchivedObjectOfClasses:fromData:error:" from_data_many; "setClass:forClassName:" set_class_for_all; "classForClassName:" class_for_all;
    } },
    Own { name: "NSKeyedArchiver", parent: "NSCoder", keeps: keeping::<Writer>(), does: does! {
        "init" block::same; "initRequiringSecureCoding:" init_strict; "initForWritingWithMutableData:" init_into; "encodedData" whole; "finishEncoding" finish; "outputFormat" form; "setOutputFormat:" set_form;
        "encodeObject:forKey:" put_object; "encodeConditionalObject:forKey:" put_known; "encodeBool:forKey:" put_truth; "encodeInt:forKey:" put_int; "encodeInt32:forKey:" put_int; "encodeInt64:forKey:" put_whole; "encodeInteger:forKey:" put_whole;
        "encodeFloat:forKey:" put_short; "encodeDouble:forKey:" put_real; "encodeBytes:length:forKey:" put_bytes; "encodePoint:forKey:" put_point; "encodeSize:forKey:" put_size; "encodeRect:forKey:" put_rect;
        "delegate" writer_delegate; "setDelegate:" set_writer_delegate; "setClassName:forClass:" set_name; "requiresSecureCoding" writer_strict; "setRequiresSecureCoding:" set_writer_strict;
    }, class_does: does! {
        "archivedDataWithRootObject:" to_data; "archivedDataWithRootObject:requiringSecureCoding:error:" to_data_or_why; "archiveRootObject:toFile:" to_file;
    } },
];

/// How the plain ones are read and written.
pub const ADDED: &[(&str, &[Does])] = &[
    ("NSObject", does! { "awakeAfterUsingCoder:" same_with; "classForCoder" class_of; "classForKeyedArchiver" class_of; "replacementObjectForCoder:" same_with; "replacementObjectForKeyedArchiver:" same_with; }),
    ("NSString", does! { "initWithCoder:" read_text; "encodeWithCoder:" write_text; }),
    ("NSNumber", does! { "encodeWithCoder:" write_plain; }),
    ("NSNull", does! { "initWithCoder:" read_nothing; "encodeWithCoder:" ignored; }),
    ("NSArray", does! { "initWithCoder:" read_list; "encodeWithCoder:" write_list; }),
    ("NSSet", does! { "initWithCoder:" read_list; "encodeWithCoder:" write_set; }),
    ("NSDictionary", does! { "initWithCoder:" read_table; "encodeWithCoder:" write_table; }),
    ("NSData", does! { "initWithCoder:" read_data; "encodeWithCoder:" write_data; }),
    ("NSDate", does! { "initWithCoder:" read_date; "encodeWithCoder:" write_date; }),
    ("NSURL", does! { "initWithCoder:" read_url; "encodeWithCoder:" write_url; }),
    ("NSAttributedString", does! { "initWithCoder:" read_styled; "encodeWithCoder:" write_styled; }),
    ("NSIndexSet", does! { "initWithCoder:" read_places; "encodeWithCoder:" write_places; }),
    ("NSError", does! { "initWithCoder:" read_wrong; "encodeWithCoder:" write_wrong; }),
    ("NSLocale", does! { "initWithCoder:" same_with; "encodeWithCoder:" ignored; }),
];
/// Those that Apple's files have under other names: what is the class they mean here.
const OTHER_NAMES: [(&str, &str); 4] = [("NSLocalizableString", "NSString"), ("NSMutableStringProxyForMutableAttributedString", "NSMutableString"), ("__NSCFConstantString", "NSString"), ("NSDecimalNumberPlaceholder", "NSNumber")];
/// How deep one may be made within another.
const DEEPEST: usize = 512;

extern "C" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
extern "C" fn version(_: Id, _: Sel) -> u32 {
    2000
}
pub extern "C" fn same_with(object: Id, _: Sel, _: Id) -> Id {
    object
}
extern "C" fn class_of(object: Id, _: Sel) -> *mut Class {
    // What one of ours is made of is nobody else's business.
    let own = objc::class_name(objc::class_of(object));
    match own.as_str() {
        "__NSCFString" | "__NSCFConstantString" => objc::class("NSString"),
        _ => objc::class_of(object),
    }
}
extern "C" fn ignored(_: Id, _: Sel, _: Id) {}

// Reading.

fn reader(object: Id) -> &'static Reader {
    kept::<Reader>(object)
}
fn begin(object: Id, bytes: &[u8]) -> bool {
    let it = reader(object);
    let Some(Value::Table(all)) = plist::read(bytes) else { return false };
    for (name, value) in all {
        match (name.as_str(), value) {
            ("$objects", Value::List(all)) => *it.objects.borrow_mut() = all,
            ("$top", top) => *it.top.borrow_mut() = Some(top),
            _ => {}
        }
    }
    it.top.borrow().is_some() && !it.objects.borrow().is_empty()
}
extern "C" fn init_read(object: Id, _: Sel, data: Id) -> Id {
    if begin(object, &list::bytes_of(data)) {
        return object;
    }
    objc::release(object);
    raise("NSInvalidArgumentException", "*** -[NSKeyedUnarchiver initForReadingWithData:]: incomprehensible archive")
}
extern "C" fn init_read_or_why(object: Id, _: Sel, data: Id, error: *mut Id) -> Id {
    let it = reader(object);
    it.quiet.set(true);
    it.strict.set(true);
    if !data.is_null() && begin(object, &list::bytes_of(data)) {
        return object;
    }
    put_error(error, "NSCocoaErrorDomain", CORRUPT);
    objc::release(object);
    null_mut()
}
/// NSCoderReadCorruptError
const CORRUPT: i64 = 4864;

fn complain(object: Id, why: &str) -> Id {
    let it = reader(object);
    it.wrong.set(true);
    if it.quiet.get() { null_mut() } else { raise("NSInvalidUnarchiveOperationException", why) }
}

impl Reader {
    /// What the object that is being made has under a name.
    fn value(&self, key: &str) -> Option<Value> {
        // Names of the archive's own begin with `$`: a program's get one more.
        let key = if key.starts_with('$') { format!("${key}") } else { key.to_owned() };
        match self.within.borrow().last() {
            Some(&n) => self.objects.borrow().get(n as usize)?.get(&key).cloned(),
            None => self.top.borrow().as_ref()?.get(&key).cloned(),
        }
    }
    /// From now on, `made` is what was meant by a number.
    fn is_made(&self, n: u64, made: Id) {
        let held = Held::with(made);
        let old = self.made.borrow_mut().insert(n, held);
        drop(old);
    }
    /// The object that is being made is this one, and no other.
    fn instead(&self, made: Id) {
        let now = self.within.borrow().last().copied();
        if let Some(n) = now {
            self.is_made(n, made);
        }
    }
}

/// The class an archive names, or the nearest of its parents that is known.
fn its_class(object: Id, n: u64) -> Result<*mut Class, String> {
    let it = reader(object);
    let (name, parents) = {
        let objects = it.objects.borrow();
        let told = objects.get(n as usize).ok_or("an object without a class")?;
        let name = told.get("$classname").and_then(Value::text).ok_or("a class without a name")?;
        let parents = match told.get("$classes") {
            Some(Value::List(all)) => all.iter().filter_map(Value::text).map(String::from).collect(),
            _ => Vec::new(),
        };
        (name.to_owned(), parents)
    };
    if let Some(&class) = it.names.borrow().get(&name) {
        return Ok(class as *mut Class);
    }
    let by_program = class_for_all(null_mut(), core::ptr::null(), text::make(&name));
    if !by_program.is_null() {
        return Ok(by_program);
    }
    let named = |name: &str| {
        let own = OTHER_NAMES.iter().find(|(other, _)| *other == name).map_or(name, |(_, own)| own);
        Some(objc::class(own)).filter(|class| !class.is_null())
    };
    if let Some(class) = named(&name) {
        return Ok(class);
    }
    let delegate = it.delegate.get();
    if !delegate.is_null() && objc::responds(delegate, sel!("unarchiver:cannotDecodeObjectOfClassName:originalClasses:")) {
        let parents: Vec<Id> = parents.iter().map(|one| text::make(one)).collect();
        let class = send!(delegate, "unarchiver:cannotDecodeObjectOfClassName:originalClasses:", object, text::make(&name), list::make(&parents); *mut Class);
        if !class.is_null() {
            return Ok(class);
        }
    }
    // Of a view of a kind that is not here, what it has in common with others.
    let parent = parents.iter().skip(1).filter(|one| *one != "NSObject" || it.is_nib.get()).find_map(|one| named(one));
    if let Some(parent) = parent
        && it.is_nib.get()
    {
        crate::say(&format!("there is no class {name}, which a nib file has; it is {} instead", objc::class_name(parent)));
    }
    parent.ok_or_else(|| format!("*** -[NSKeyedUnarchiver decodeObjectForKey:]: cannot decode object of class ({name}) for key; the class may be defined in source code or a library that is not linked"))
}

/// The object with a number, made if it was not yet.
pub fn object(coder: Id, n: u64) -> Id {
    let it = reader(coder);
    if n == 0 {
        return null_mut();
    }
    if let Some(made) = it.made.borrow().get(&n) {
        return made.get();
    }
    let told = it.objects.borrow().get(n as usize).cloned();
    let Some(told) = told else { return complain(coder, "*** an object that is not in the archive") };
    let Some(class) = told.get("$class").and_then(Value::nth) else {
        let plain = bundle::object(&told);
        it.is_made(n, plain);
        return plain;
    };
    let class = match its_class(coder, class) {
        Ok(class) => class,
        Err(why) => return complain(coder, &why),
    };
    if let Some(allowed) = &*it.allowed.borrow()
        && it.strict.get()
        && !allowed.iter().any(|&one| super::is_below(class, core::ptr::null(), one as *mut Class))
    {
        return complain(coder, &format!("*** value for key was of unexpected class '{}'", objc::class_name(class)));
    }
    if it.within.borrow().len() >= DEEPEST {
        return complain(coder, "*** objects are too deep in each other");
    }
    let new = send!(class.cast(), "allocWithZone:", null_mut::<u8>());
    it.is_made(n, new);
    it.within.borrow_mut().push(n);
    let reads = objc::responds(new, sel!("initWithCoder:"));
    let whole = if reads { send!(new, "initWithCoder:", coder) } else { send!(new, "init") };
    it.within.borrow_mut().pop();
    // It may have said by itself what is there instead.
    let now = it.made.borrow().get(&n).map_or(null_mut(), Held::get);
    if now == new && whole != new {
        it.is_made(n, whole);
    }
    let last = if whole.is_null() { whole } else { send!(whole, "awakeAfterUsingCoder:", coder) };
    if last != whole {
        it.is_made(n, last);
    }
    // `made` has it as long as it is read.
    objc::autorelease(last)
}

/// What stands under a name.
pub fn get(coder: Id, key: &str) -> Id {
    match reader(coder).value(key) {
        Some(value) => match value.nth() {
            Some(n) => object(coder, n),
            None => bundle::object(&value),
        },
        None => null_mut(),
    }
}
pub fn number_under(coder: Id, key: &str) -> Option<i64> {
    match reader(coder).value(key)? {
        Value::Whole(n) => Some(n),
        Value::Real(n) => Some(n as i64),
        Value::Is(is) => Some(is.into()),
        // Some have it as an object.
        other => {
            let one = object(coder, other.nth()?);
            objc::is_kind(one, objc::class("NSNumber")).then(|| send!(one, "longLongValue"; i64))
        }
    }
}
pub fn real(coder: Id, key: &str) -> Option<f64> {
    match reader(coder).value(key)? {
        Value::Real(n) => Some(n),
        _ => number_under(coder, key).map(|n| n as f64),
    }
}
pub fn truth(coder: Id, key: &str) -> bool {
    number_under(coder, key).is_some_and(|n| n != 0)
}
pub fn words(coder: Id, key: &str) -> Option<String> {
    let it = get(coder, key);
    (!it.is_null() && objc::is_kind(it, objc::class("NSString"))).then(|| text::shown(it))
}
/// The numbers in words, as `{{1, 2}, {3, 4}}` has them.
fn numbers<const N: usize>(words: &str) -> Option<[f64; N]> {
    let mut all = words.split(['{', '}', ',']).filter_map(|one| one.trim().parse::<f64>().ok()).filter(|n| n.is_finite());
    let mut out = [0.; N];
    for one in &mut out {
        *one = all.next()?;
    }
    Some(out)
}
pub fn rect(coder: Id, key: &str) -> Option<Rect> {
    rect_in(&words(coder, key)?)
}
pub fn rect_in(words: &str) -> Option<Rect> {
    numbers(words).map(|[x, y, w, h]| Rect::new(x, y, w, h))
}
pub fn size(coder: Id, key: &str) -> Option<Size> {
    size_in(&words(coder, key)?)
}
pub fn size_in(words: &str) -> Option<Size> {
    numbers(words).map(|[width, height]| Size { width, height })
}
pub fn point(coder: Id, key: &str) -> Option<Point> {
    numbers(&words(coder, key)?).map(|[x, y]| Point { x, y })
}

extern "C" fn has(coder: Id, _: Sel, key: Id) -> bool {
    reader(coder).value(&text::shown(key)).is_some()
}
extern "C" fn get_object(coder: Id, _: Sel, key: Id) -> Id {
    get(coder, &text::shown(key))
}
/// Only of these classes, and what is within it too.
fn only_of(coder: Id, classes: Vec<usize>, key: Id) -> Id {
    let it = reader(coder);
    let before = it.allowed.replace(Some(classes.clone()));
    let found = get(coder, &text::shown(key));
    *it.allowed.borrow_mut() = before;
    if found.is_null() || classes.iter().any(|&one| objc::is_kind(found, one as *mut Class)) {
        return found;
    }
    complain(coder, &format!("*** value for key '{}' was of unexpected class '{}'", text::shown(key), objc::class_name(objc::class_of(found))))
}
extern "C" fn get_of_one(coder: Id, _: Sel, class: Id, key: Id) -> Id {
    only_of(coder, [class as usize].into(), key)
}
extern "C" fn get_of_many(coder: Id, _: Sel, classes: Id, key: Id) -> Id {
    only_of(coder, list::items(classes).iter().map(|&one| one as usize).collect(), key)
}
extern "C" fn get_truth(coder: Id, _: Sel, key: Id) -> bool {
    truth(coder, &text::shown(key))
}
extern "C" fn get_whole(coder: Id, _: Sel, key: Id) -> i64 {
    number_under(coder, &text::shown(key)).unwrap_or(0)
}
extern "C" fn get_real(coder: Id, _: Sel, key: Id) -> f64 {
    real(coder, &text::shown(key)).unwrap_or(0.)
}
extern "C" fn get_short(coder: Id, name: Sel, key: Id) -> f32 {
    get_real(coder, name, key) as f32
}
/// They are the reader's, and are there as long as it is.
extern "C" fn get_bytes(coder: Id, _: Sel, key: Id, count: *mut usize) -> *const u8 {
    maybe(count, 0);
    let Some(Value::Data(bytes)) = reader(coder).value(&text::shown(key)) else { return core::ptr::null() };
    maybe(count, bytes.len());
    let kept = list::data(bytes);
    list::pointer(kept)
}
extern "C" fn get_point(coder: Id, _: Sel, key: Id) -> Point {
    point(coder, &text::shown(key)).unwrap_or_default()
}
extern "C" fn get_size(coder: Id, _: Sel, key: Id) -> Size {
    size(coder, &text::shown(key)).unwrap_or_default()
}
extern "C" fn get_rect(coder: Id, _: Sel, key: Id) -> Rect {
    rect(coder, &text::shown(key)).unwrap_or_default()
}
extern "C" fn delegate(coder: Id, _: Sel) -> Id {
    reader(coder).delegate.get()
}
extern "C" fn set_delegate(coder: Id, _: Sel, new: Id) {
    reader(coder).delegate.set(new);
}
extern "C" fn set_class(coder: Id, _: Sel, class: Id, name: Id) {
    reader(coder).names.borrow_mut().insert(text::shown(name), class as usize);
}
extern "C" fn class_for(coder: Id, _: Sel, name: Id) -> *mut Class {
    reader(coder).names.borrow().get(&text::shown(name)).map_or(null_mut(), |&class| class as *mut Class)
}
static FOR_ALL: crate::lock::Shared<BTreeMap<String, usize>> = crate::lock::Shared::new(BTreeMap::new());
extern "C" fn set_class_for_all(_: Id, _: Sel, class: Id, name: Id) {
    FOR_ALL.take().insert(text::shown(name), class as usize);
}
extern "C" fn class_for_all(_: Id, _: Sel, name: Id) -> *mut Class {
    FOR_ALL.take().get(&text::shown(name)).map_or(null_mut(), |&class| class as *mut Class)
}
extern "C" fn is_strict(coder: Id, _: Sel) -> bool {
    reader(coder).strict.get()
}
extern "C" fn set_strict(coder: Id, _: Sel, on: bool) {
    reader(coder).strict.set(on);
}
extern "C" fn policy(coder: Id, _: Sel) -> isize {
    reader(coder).quiet.get().into()
}
extern "C" fn set_policy(coder: Id, _: Sel, policy: isize) {
    reader(coder).quiet.set(policy == 1);
}
extern "C" fn error(coder: Id, _: Sel) -> Id {
    let mut error = null_mut();
    if reader(coder).wrong.get() {
        put_error(&raw mut error, "NSCocoaErrorDomain", CORRUPT);
    }
    error
}

/// A reader of an archive; None if it is none.
pub fn open(bytes: &[u8]) -> Option<Id> {
    let coder = objc::autorelease(objc::new("NSKeyedUnarchiver"));
    begin(coder, bytes).then_some(coder)
}
fn root(data: Id, classes: Option<Vec<usize>>, error: *mut Id) -> Id {
    let coder = if data.is_null() { None } else { open(&list::bytes_of(data)) };
    let found = coder.map_or(null_mut(), |coder| {
        reader(coder).quiet.set(true);
        reader(coder).strict.set(classes.is_some());
        match classes {
            Some(classes) => only_of(coder, classes, text::make("root")),
            None => get(coder, "root"),
        }
    });
    if coder.is_none_or(|coder| reader(coder).wrong.get()) {
        put_error(error, "NSCocoaErrorDomain", CORRUPT);
        return null_mut();
    }
    found
}
extern "C" fn from_data(_: Id, _: Sel, data: Id) -> Id {
    if data.is_null() {
        return data;
    }
    let Some(coder) = open(&list::bytes_of(data)) else { raise("NSInvalidArgumentException", "*** -[NSKeyedUnarchiver initForReadingWithData:]: incomprehensible archive") };
    get(coder, "root")
}
extern "C" fn from_file(_: Id, _: Sel, path: Id) -> Id {
    list::read_file(&text::shown(path)).and_then(|bytes| open(&bytes)).map_or(null_mut(), |coder| get(coder, "root"))
}
extern "C" fn from_data_or_why(_: Id, _: Sel, data: Id, error: *mut Id) -> Id {
    root(data, None, error)
}
extern "C" fn from_data_one(_: Id, _: Sel, class: Id, data: Id, error: *mut Id) -> Id {
    root(data, Some([class as usize].into()), error)
}
extern "C" fn from_data_many(_: Id, _: Sel, classes: Id, data: Id, error: *mut Id) -> Id {
    root(data, Some(list::items(classes).iter().map(|&one| one as usize).collect()), error)
}

// Nib files.

/// What is to be told to an object once all are there.
pub struct Tie {
    pub kind: String,
    pub from: u64,
    pub to: u64,
    pub name: String,
    pub path: String,
    pub options: Option<u64>,
}
#[derive(Default)]
pub struct Begun {
    /// All objects, and whether nobody else in the file has them.
    pub objects: Vec<(u64, bool)>,
    pub ties: Vec<Tie>,
    pub windows: Vec<u64>,
}
/// One of the archive's as it stands there.
pub struct Fields(Value);
impl Fields {
    pub fn object(&self, coder: Id, key: &str) -> Option<Id> {
        Some(object(coder, self.0.get(key)?.nth()?)).filter(|it| !it.is_null())
    }
    pub fn real(&self, key: &str) -> Option<f64> {
        match self.0.get(key)? {
            Value::Real(n) => Some(*n),
            Value::Whole(n) => Some(*n as f64),
            Value::Is(is) => Some((*is).into()),
            _ => None,
        }
    }
    pub fn whole(&self, key: &str) -> Option<i64> {
        self.real(key).map(|n| n as i64)
    }
}
impl Reader {
    fn at(&self, n: u64) -> Option<Value> {
        self.objects.borrow().get(n as usize).cloned()
    }
    /// The words that one has under a name.
    fn words_at(&self, of: &Value, key: &str) -> Option<String> {
        let found = self.at(of.get(key)?.nth()?)?;
        found.text().map(String::from).or_else(|| self.at(found.get("NS.string")?.nth()?)?.text().map(String::from))
    }
    fn numbers_at(&self, of: &Value, key: &str) -> Vec<u64> {
        let Some(list) = of.get(key).and_then(Value::nth).and_then(|n| self.at(n)) else { return Vec::new() };
        match list.get("NS.objects") {
            Some(Value::List(all)) => all.iter().filter_map(Value::nth).collect(),
            _ => Vec::new(),
        }
    }
}
/// Read what a nib file says of itself; its owner is who is given, not one of its own.
pub fn begin_nib(coder: Id, bundle: Id, owner: Id) -> Option<Begun> {
    let it = reader(coder);
    it.bundle.set(bundle);
    it.is_nib.set(true);
    let root = it.value("IB.objectdata")?.nth()?;
    let data = it.at(root)?;
    let place = |key: &str| data.get(key).and_then(Value::nth).unwrap_or(0);
    let own = place("NSRoot");
    it.is_made(own, owner);
    let (objects, parents) = (it.numbers_at(&data, "NSObjectsKeys"), it.numbers_at(&data, "NSObjectsValues"));
    let objects = objects.into_iter().enumerate().map(|(at, n)| (n, parents.get(at) == Some(&own))).filter(|(n, _)| *n != own).collect();
    let ties = it.numbers_at(&data, "NSConnections").into_iter().filter_map(|n| {
        let one = it.at(n)?;
        let kind = it.at(one.get("$class")?.nth()?)?.get("$classname")?.text()?.to_owned();
        let place = |keys: [&str; 2]| keys.iter().find_map(|key| one.get(key)?.nth());
        Some(Tie {
            from: place(["NSSource", "NSObject"]).unwrap_or(0),
            to: place(["NSDestination", "NSKeyPaths"]).unwrap_or(0),
            name: it.words_at(&one, if kind == "NSNibBindingConnector" { "NSBinding" } else { "NSLabel" }).or_else(|| it.words_at(&one, "NSMarker")).unwrap_or_default(),
            path: it.words_at(&one, "NSKeyPath").unwrap_or_default(),
            options: place(["NSOptions", "NSValues"]),
            kind,
        })
    });
    Some(Begun { objects, ties: ties.collect(), windows: it.numbers_at(&data, "NSVisibleWindows") })
}
pub fn bundle_of(coder: Id) -> Id {
    reader(coder).bundle.get()
}
/// The object that is being made is this one, and no other.
pub fn instead(coder: Id, made: Id) {
    reader(coder).instead(made);
}
/// Those of a list as they stand in the archive.
pub fn fields(coder: Id, key: &str) -> Vec<Fields> {
    let it = reader(coder);
    let Some(list) = it.value(key).and_then(|at| it.at(at.nth()?)) else { return Vec::new() };
    let Some(Value::List(all)) = list.get("NS.objects") else { return Vec::new() };
    all.iter().filter_map(|one| it.at(one.nth()?)).map(Fields).collect()
}
/// What is behind several names, without what lies between.
pub fn far(coder: Id, keys: &[&str]) -> Option<Id> {
    let it = reader(coder);
    let (first, rest) = keys.split_first()?;
    let mut n = it.value(first)?.nth()?;
    for key in rest {
        n = it.at(n)?.get(key)?.nth()?;
    }
    Some(object(coder, n)).filter(|it| !it.is_null())
}
pub fn far_whole(coder: Id, keys: &[&str], last: &str) -> Option<i64> {
    let it = reader(coder);
    let (first, rest) = keys.split_first()?;
    let mut n = it.value(first)?.nth()?;
    for key in rest {
        n = it.at(n)?.get(key)?.nth()?;
    }
    Fields(it.at(n)?).whole(last)
}
/// The words that the archive has under a name for an object that was made of it.
pub fn said_of(coder: Id, made: Id, key: &str) -> Option<String> {
    let it = reader(coder);
    let n = it.made.borrow().iter().find(|(_, one)| one.get() == made).map(|(&n, _)| n)?;
    it.words_at(&it.at(n)?, key)
}

// Writing.

fn writer(object: Id) -> &'static Writer {
    kept::<Writer>(object)
}
impl Writer {
    fn put(&self, key: &str, value: Value) {
        let key = if key.starts_with('$') { format!("${key}") } else { key.to_owned() };
        if let Some(now) = self.within.borrow_mut().last_mut() {
            // The last one said is the one that counts.
            now.retain(|(known, _)| *known != key);
            now.push((key, value));
        }
    }
    fn add(&self, value: Value) -> u64 {
        let mut all = self.objects.borrow_mut();
        all.push(value);
        all.len() as u64 - 1
    }
    fn class(&self, class: *mut Class) -> u64 {
        let own = |class: *mut Class| self.names.borrow().get(&(class as usize)).cloned().unwrap_or_else(|| objc::class_name(class));
        let name = own(class);
        if let Some(&n) = self.classes.borrow().get(&name) {
            return n;
        }
        let mut parents = Vec::new();
        let mut at = class;
        while !at.is_null() {
            parents.push(Value::Text(own(at)));
            at = raw::get(at).parent;
        }
        let n = self.add(Value::Table([("$classname".into(), Value::Text(name.clone())), ("$classes".into(), Value::List(parents))].into()));
        self.classes.borrow_mut().insert(name, n);
        n
    }
}
/// The number an object has in the archive, which it gets if it has none.
fn number_for(coder: Id, object: Id) -> u64 {
    let it = writer(coder);
    if object.is_null() {
        return 0;
    }
    if let Some(&n) = it.known.borrow().get(&(object as usize)) {
        return n;
    }
    let mut meant = send!(object, "replacementObjectForKeyedArchiver:", coder);
    let delegate = it.delegate.get();
    if !delegate.is_null() && objc::responds(delegate, sel!("archiver:willEncodeObject:")) {
        meant = send!(delegate, "archiver:willEncodeObject:", coder, meant);
    }
    if meant.is_null() {
        return 0;
    }
    it.kept.borrow_mut().extend([Held::with(object), Held::with(meant)]);
    let is = |class: &str| objc::is_kind(meant, objc::class(class));
    let class = send!(meant, "classForKeyedArchiver"; *mut Class);
    // Plain ones are in the list as they are.
    let plain = (class == objc::class("NSString")).then(|| Value::Text(text::shown(meant))).or_else(|| is("NSNumber").then(|| bundle::value(meant, 0)).flatten());
    if let Some(plain) = plain {
        let n = it.add(plain);
        it.known.borrow_mut().extend([(object as usize, n), (meant as usize, n)]);
        return n;
    }
    if !objc::responds(meant, sel!("encodeWithCoder:")) {
        raise("NSInvalidArgumentException", &format!("-[{} encodeWithCoder:]: unrecognized selector sent to instance {meant:p}", objc::class_name(objc::class_of(meant))));
    }
    let n = it.add(Value::Is(false));
    it.known.borrow_mut().extend([(object as usize, n), (meant as usize, n)]);
    it.within.borrow_mut().push(Vec::new());
    send!(meant, "encodeWithCoder:", coder; ());
    let mut all = it.within.borrow_mut().pop().unwrap_or_default();
    all.push(("$class".into(), Value::Nth(it.class(class))));
    if let Some(place) = it.objects.borrow_mut().get_mut(n as usize) {
        *place = Value::Table(all);
    }
    n
}
extern "C" fn put_object(coder: Id, _: Sel, object: Id, key: Id) {
    let n = number_for(coder, object);
    writer(coder).put(&text::shown(key), Value::Nth(n));
}
/// Only if somebody else has it in the archive, which is known at the end; until then it
/// is as others are.
extern "C" fn put_known(coder: Id, name: Sel, object: Id, key: Id) {
    let known = writer(coder).known.borrow().contains_key(&(object as usize));
    put_object(coder, name, if known { object } else { null_mut() }, key);
}
fn put(coder: Id, key: Id, value: Value) {
    writer(coder).put(&text::shown(key), value);
}
extern "C" fn put_truth(coder: Id, _: Sel, value: bool, key: Id) {
    put(coder, key, Value::Is(value));
}
extern "C" fn put_int(coder: Id, _: Sel, value: i32, key: Id) {
    put(coder, key, Value::Whole(value.into()));
}
extern "C" fn put_whole(coder: Id, _: Sel, value: i64, key: Id) {
    put(coder, key, Value::Whole(value));
}
extern "C" fn put_short(coder: Id, _: Sel, value: f32, key: Id) {
    put(coder, key, Value::Real(value.into()));
}
extern "C" fn put_real(coder: Id, _: Sel, value: f64, key: Id) {
    put(coder, key, Value::Real(value));
}
extern "C" fn put_bytes(coder: Id, _: Sel, bytes: *const u8, count: usize, key: Id) {
    put(coder, key, Value::Data(raw::bytes(bytes, count).into()));
}
fn put_words(coder: Id, key: Id, words: &str) {
    let n = number_for(coder, text::make(words));
    put(coder, key, Value::Nth(n));
}
extern "C" fn put_point(coder: Id, _: Sel, at: Point, key: Id) {
    put_words(coder, key, &format!("{{{}, {}}}", at.x, at.y));
}
extern "C" fn put_size(coder: Id, _: Sel, size: Size, key: Id) {
    put_words(coder, key, &format!("{{{}, {}}}", size.width, size.height));
}
extern "C" fn put_rect(coder: Id, _: Sel, r: Rect, key: Id) {
    put_words(coder, key, &format!("{{{{{}, {}}}, {{{}, {}}}}}", r.at.x, r.at.y, r.size.width, r.size.height));
}
extern "C" fn init_strict(coder: Id, _: Sel, on: bool) -> Id {
    writer(coder).strict.set(on);
    coder
}
extern "C" fn init_into(coder: Id, _: Sel, data: Id) -> Id {
    writer(coder).into.set(data);
    coder
}
extern "C" fn finish(coder: Id, _: Sel) {
    let it = writer(coder);
    if it.done.replace(true) {
        return;
    }
    let top = it.within.borrow_mut().pop().unwrap_or_default();
    let all = Value::Table([
        ("$archiver".into(), Value::Text("NSKeyedArchiver".into())),
        ("$objects".into(), Value::List(it.objects.take())),
        ("$top".into(), Value::Table(top)),
        ("$version".into(), Value::Whole(100_000)),
    ].into());
    let bytes = if it.xml.get() { plist::write(&all).into_bytes() } else { plist::write_binary(&all) };
    if it.into.get().is_null() {
        it.into.set(list::data(bytes));
    } else {
        send!(it.into.get(), "appendData:", list::data(bytes); ());
    }
    it.kept.take();
}
extern "C" fn whole(coder: Id, name: Sel) -> Id {
    finish(coder, name);
    writer(coder).into.get()
}
/// NSPropertyListXMLFormat_v1_0 or NSPropertyListBinaryFormat_v1_0
extern "C" fn form(coder: Id, _: Sel) -> usize {
    if writer(coder).xml.get() { 100 } else { 200 }
}
extern "C" fn set_form(coder: Id, _: Sel, form: usize) {
    writer(coder).xml.set(form == 100);
}
extern "C" fn writer_delegate(coder: Id, _: Sel) -> Id {
    writer(coder).delegate.get()
}
extern "C" fn set_writer_delegate(coder: Id, _: Sel, new: Id) {
    writer(coder).delegate.set(new);
}
extern "C" fn set_name(coder: Id, _: Sel, name: Id, class: Id) {
    writer(coder).names.borrow_mut().insert(class as usize, text::shown(name));
}
extern "C" fn writer_strict(coder: Id, _: Sel) -> bool {
    writer(coder).strict.get()
}
extern "C" fn set_writer_strict(coder: Id, _: Sel, on: bool) {
    writer(coder).strict.set(on);
}
extern "C" fn to_data(_: Id, name: Sel, object: Id) -> Id {
    let coder = objc::autorelease(objc::new("NSKeyedArchiver"));
    put_object(coder, name, object, text::make("root"));
    objc::autorelease(objc::retain(whole(coder, name)))
}
extern "C" fn to_data_or_why(class: Id, name: Sel, object: Id, _: bool, _: *mut Id) -> Id {
    to_data(class, name, object)
}
extern "C" fn to_file(class: Id, name: Sel, object: Id, path: Id) -> bool {
    list::write_file(&text::shown(path), &list::bytes_of(to_data(class, name, object)))
}

// The plain ones. They ask the coder by messages, as those of a program do.

fn say(coder: Id, key: &str, object: Id) {
    send!(coder, "encodeObject:forKey:", object, text::make(key); ());
}
/// Those of a list, which has its objects' numbers under one name.
fn several(coder: Id, key: &str) -> Vec<Id> {
    match reader(coder).value(key) {
        Some(Value::List(all)) => all.iter().map(|one| one.nth().map_or_else(|| bundle::object(one), |n| object(coder, n))).collect(),
        _ => Vec::new(),
    }
}
fn say_several(coder: Id, key: &str, all: &[Id]) {
    let all = all.iter().map(|&one| Value::Nth(number_for(coder, one))).collect();
    writer(coder).put(key, Value::List(all));
}
extern "C" fn read_text(object: Id, _: Sel, coder: Id) -> Id {
    let words = get(coder, "NS.string");
    let words = if words.is_null() { get(coder, "NS.bytes") } else { words };
    let words = if !words.is_null() && objc::is_kind(words, objc::class("NSData")) { text::make(&String::from_utf8_lossy(&list::bytes_of(words))) } else { words };
    if words.is_null() { send!(object, "init") } else { send!(object, "initWithString:", words) }
}
extern "C" fn write_text(object: Id, _: Sel, coder: Id) {
    say(coder, "NS.string", text::from_units(text::units(object)));
}
extern "C" fn write_plain(object: Id, _: Sel, coder: Id) {
    if let Some(value) = bundle::value(object, 0) {
        writer(coder).put("NS.number", value);
    }
}
extern "C" fn read_nothing(object: Id, _: Sel, _: Id) -> Id {
    objc::release(object);
    objc::retain(number::nothing())
}
extern "C" fn read_list(object: Id, _: Sel, coder: Id) -> Id {
    let all: Vec<Id> = several(coder, "NS.objects").into_iter().filter(|one| !one.is_null()).collect();
    send!(object, "initWithArray:", list::make(&all))
}
extern "C" fn write_list(object: Id, _: Sel, coder: Id) {
    say_several(coder, "NS.objects", &list::items(object));
}
extern "C" fn write_set(object: Id, _: Sel, coder: Id) {
    say_several(coder, "NS.objects", &list::items(send!(object, "allObjects")));
}
extern "C" fn read_table(object: Id, _: Sel, coder: Id) -> Id {
    let all: Vec<(Id, Id)> = several(coder, "NS.keys").into_iter().zip(several(coder, "NS.objects")).filter(|(key, value)| !key.is_null() && !value.is_null()).collect();
    send!(object, "initWithDictionary:", table::make(&all))
}
extern "C" fn write_table(object: Id, _: Sel, coder: Id) {
    let (keys, values): (Vec<Id>, Vec<Id>) = table::pairs(object).into_iter().unzip();
    say_several(coder, "NS.keys", &keys);
    say_several(coder, "NS.objects", &values);
}
extern "C" fn read_data(object: Id, _: Sel, coder: Id) -> Id {
    let bytes = get(coder, "NS.data");
    if bytes.is_null() { send!(object, "init") } else { send!(object, "initWithData:", bytes) }
}
extern "C" fn write_data(object: Id, _: Sel, coder: Id) {
    writer(coder).put("NS.data", Value::Data(list::bytes_of(object)));
}
extern "C" fn read_date(object: Id, _: Sel, coder: Id) -> Id {
    send!(object, "initWithTimeIntervalSinceReferenceDate:", real(coder, "NS.time").unwrap_or(0.))
}
extern "C" fn write_date(object: Id, _: Sel, coder: Id) {
    writer(coder).put("NS.time", Value::Real(dates::seconds(object)));
}
extern "C" fn read_url(object: Id, _: Sel, coder: Id) -> Id {
    let from = get(coder, "NS.base");
    let words = words(coder, "NS.relative").unwrap_or_default();
    // One said from another on: only as far as it says all itself.
    // The folder of the other, and the words.
    let folder = if from.is_null() || words.contains(':') { String::new() } else { text::shown(send!(from, "absoluteString")) };
    let whole = format!("{}{words}", folder.rfind('/').map_or("", |end| &folder[..=end]));
    send!(object, "initWithString:", text::make(&whole))
}
extern "C" fn write_url(object: Id, _: Sel, coder: Id) {
    say(coder, "NS.base", null_mut());
    say(coder, "NS.relative", send!(object, "absoluteString"));
}
extern "C" fn read_styled(object: Id, _: Sel, coder: Id) -> Id {
    let words = get(coder, "NSString");
    let words = if words.is_null() { text::make("") } else { words };
    let looks = get(coder, "NSAttributes");
    let info = get(coder, "NSAttributeInfo");
    if looks.is_null() || objc::is_kind(looks, objc::class("NSDictionary")) {
        return send!(object, "initWithString:attributes:", words, looks);
    }
    // For several there is a list of them, and pairs of how far and which.
    let all = objc::autorelease(objc::new("NSMutableAttributedString"));
    let looks = list::items(looks);
    let mut info = if info.is_null() { Vec::new() } else { list::bytes_of(info) }.into_iter();
    let mut next = || {
        let mut whole = 0usize;
        for shift in (0..56).step_by(7) {
            let byte = info.next()?;
            whole |= usize::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(whole);
            }
        }
        None
    };
    let units = text::units(words);
    let mut at = 0;
    while let (Some(count), Some(which)) = (next(), next()) {
        let end = at + count.min(units.len() - at);
        let part = styled::make(units[at..end].to_vec(), looks.get(which).copied().unwrap_or(null_mut()));
        send!(all, "appendAttributedString:", part; ());
        at = end;
    }
    if at < units.len() {
        send!(all, "appendAttributedString:", styled::make(units[at..].to_vec(), null_mut()); ());
    }
    send!(object, "initWithAttributedString:", all)
}
extern "C" fn write_styled(object: Id, _: Sel, coder: Id) {
    let (units, parts) = styled::parts(object);
    say(coder, "NSString", text::from_units(units));
    if let [(_, looks)] = parts[..] {
        return say(coder, "NSAttributes", looks);
    }
    let mut info = Vec::new();
    let mut put = |mut whole: usize| {
        while whole > 0x7f {
            info.push(whole as u8 | 0x80);
            whole >>= 7;
        }
        info.push(whole as u8);
    };
    for (n, (count, _)) in parts.iter().enumerate() {
        put(*count);
        put(n);
    }
    say(coder, "NSAttributes", list::make(&parts.iter().map(|part| part.1).collect::<Vec<_>>()));
    say(coder, "NSAttributeInfo", list::data(info));
}
extern "C" fn read_places(object: Id, _: Sel, coder: Id) -> Id {
    let count = whole_of(coder, "NSRangeCount");
    let mut all = Vec::new();
    if count == 1 {
        all.push(Range { at: whole_of(coder, "NSLocation"), count: whole_of(coder, "NSLength") });
    } else if count > 1 {
        let bytes = get(coder, "NSRangeData");
        let mut numbers = if bytes.is_null() { Vec::new() } else { list::bytes_of(bytes) }.into_iter();
        let mut next = || {
            let mut whole = 0usize;
            for shift in (0..56).step_by(7) {
                let byte = numbers.next()?;
                whole |= usize::from(byte & 0x7f) << shift;
                if byte < 0x80 {
                    return Some(whole);
                }
            }
            None
        };
        while let (Some(at), Some(count)) = (next(), next()) {
            all.push(Range { at, count });
        }
    }
    let new = objc::autorelease(objc::new("NSMutableIndexSet"));
    for range in all {
        send!(new, "addIndexesInRange:", range; ());
    }
    send!(object, "initWithIndexSet:", new)
}
fn whole_of(coder: Id, key: &str) -> usize {
    whole_number(coder, key).max(0) as usize
}
fn whole_number(coder: Id, key: &str) -> i64 {
    number_under(coder, key).unwrap_or(0)
}
extern "C" fn write_places(object: Id, _: Sel, coder: Id) {
    let mut all: Vec<Range> = Vec::new();
    let mut at = send!(object, "firstIndex"; usize);
    while at != super::NOT_FOUND {
        match all.last_mut() {
            Some(last) if last.end() == at => last.count += 1,
            _ => all.push(Range { at, count: 1 }),
        }
        at = send!(object, "indexGreaterThanIndex:", at; usize);
    }
    let it = writer(coder);
    it.put("NSRangeCount", Value::Whole(all.len() as i64));
    if let [one] = all[..] {
        it.put("NSLocation", Value::Whole(one.at as i64));
        it.put("NSLength", Value::Whole(one.count as i64));
    } else if !all.is_empty() {
        let mut info = Vec::new();
        for mut whole in all.iter().flat_map(|one| [one.at, one.count]) {
            while whole > 0x7f {
                info.push(whole as u8 | 0x80);
                whole >>= 7;
            }
            info.push(whole as u8);
        }
        say(coder, "NSRangeData", list::data(info));
    }
}
extern "C" fn read_wrong(object: Id, _: Sel, coder: Id) -> Id {
    send!(object, "initWithDomain:code:userInfo:", get(coder, "NSDomain"), whole_number(coder, "NSCode"), get(coder, "NSUserInfo"))
}
extern "C" fn write_wrong(object: Id, _: Sel, coder: Id) {
    writer(coder).put("NSCode", Value::Whole(send!(object, "code"; i64)));
    say(coder, "NSDomain", send!(object, "domain"));
    say(coder, "NSUserInfo", send!(object, "userInfo"));
}
