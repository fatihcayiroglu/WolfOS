//! What a control shows is a value of another object, and changes with it (ADR-0581):
//! bindings, `NSValueTransformer` and `NSUserDefaultsController`.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::{cell::Cell, ptr::null_mut};

use crate::{
    found::{Held, archive, list, number, one_for_all, table, text},
    lock::Shared,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

/// One value that is shown somewhere.
#[derive(Default)]
struct Tie {
    /// Whose it is: that one has this, and not the other way.
    object: super::Known,
    name: Held,
    to: Held,
    path: Held,
    options: Held,
    changes: Held,
}
keeps!(Tie);
#[derive(Default)]
struct Turn(Cell<u8>);
keeps!(Turn);
#[derive(Default)]
struct Chosen {
    first: Held,
    values: Held,
    waits: Cell<bool>,
}
keeps!(Chosen);

pub const CLASSES: &[Own] = &[
    Own { name: "WolfTie", parent: "NSObject", keeps: keeping::<Tie>(), does: does! { "observeValueForKeyPath:ofObject:change:context:" seen; "dealloc" end; }, class_does: &[] },
    Own { name: "NSValueTransformer", parent: "NSObject", keeps: None, does: does! { "transformedValue:" same; "reverseTransformedValue:" back; }, class_does: does! {
        "valueTransformerForName:" named; "setValueTransformer:forName:" set_named; "valueTransformerNames" names; "allowsReverseTransformation" super::view::no; "transformedValueClass" text_class;
    } },
    Own { name: "WolfTransformer", parent: "NSValueTransformer", keeps: keeping::<Turn>(), does: does! { "transformedValue:" turn; "reverseTransformedValue:" turn; }, class_does: does! { "allowsReverseTransformation" super::view::yes; } },
    Own { name: "NSUserDefaultsController", parent: "NSObject", keeps: keeping::<Chosen>(), does: does! {
        "initWithCoder:" read; "initWithDefaults:initialValues:" init; "defaults" defaults; "values" values; "initialValues" first; "setInitialValues:" set_first; "save:" save; "revert:" super::view::say_no;
        "revertToInitialValues:" to_first; "appliesImmediately" at_once; "setAppliesImmediately:" set_at_once; "hasUnappliedChanges" super::view::no;
    }, class_does: does! { "sharedUserDefaultsController" shared; } },
    // What the controller has under `values`.
    Own { name: "WolfChosenValues", parent: "NSObject", keeps: None, does: does! { "valueForKey:" value; "setValue:forKey:" set_value; }, class_does: &[] },
];
pub const ADDED: &[(&str, &[objc::Does])] = &[("NSObject", does! { "bind:toObject:withKeyPath:options:" bind_to; "unbind:" unbind_from; "infoForBinding:" info; })];

/// All there are, by the object that shows it.
static TIES: Shared<Vec<(usize, usize)>> = Shared::new(Vec::new());

fn tie(object: Id) -> &'static Tie {
    kept::<Tie>(object)
}
fn ties(object: Id) -> Vec<Id> {
    TIES.take().iter().filter(|one| one.0 == object as usize).map(|one| one.1 as Id).collect()
}
extern "C" fn bind_to(object: Id, _: Sel, what: Id, to: Id, path: Id, options: Id) {
    bind(object, what, to, path, options);
}
pub fn bind(object: Id, what: Id, to: Id, path: Id, options: Id) {
    unbind(object, what);
    if to.is_null() || path.is_null() {
        return;
    }
    let new = objc::new("WolfTie");
    let it = tie(new);
    it.object.set(object);
    it.name.set(what);
    it.to.set(to);
    it.path.set(path);
    it.options.set(options);
    let turns = option(it, "NSValueTransformer").or_else(|| option(it, "NSValueTransformerName").map(|name| named(null_mut(), core::ptr::null(), name)));
    it.changes.set(turns.unwrap_or(null_mut()));
    // The object has it, so that both end together.
    objc::set_bound(object, key(&text::shown(what)), new, 1);
    TIES.take().push((object as usize, new as usize));
    objc::release(new);
    send!(to, "addObserver:forKeyPath:options:context:", new, path, 0usize, 0usize; ());
    show(it);
}
/// A place in memory for each name, which is what objects keep others by.
fn key(name: &str) -> usize {
    objc::name(format!("WolfTie {name}").as_bytes()) as usize
}
pub fn unbind(object: Id, what: Id) {
    objc::set_bound(object, key(&text::shown(what)), null_mut(), 1);
}
extern "C" fn unbind_from(object: Id, _: Sel, what: Id) {
    unbind(object, what);
}
extern "C" fn end(object: Id, name: Sel) {
    TIES.take().retain(|one| one.1 != object as usize);
    let it = tie(object);
    if !it.to.get().is_null() {
        send!(it.to.get(), "removeObserver:forKeyPath:", object, it.path.get(); ());
    }
    objc::plain_dealloc(object, name);
}
/// The names of what is bound, and of how.
pub fn find_name(name: &str) -> Option<*const ()> {
    let name = name.strip_prefix('_')?;
    Some(crate::found::constant(&match name {
        "NSObservedObjectKey" | "NSObservedKeyPathKey" | "NSOptionsKey" => name.strip_suffix("Key")?.into(),
        _ => match name.strip_suffix("BindingOption") {
            Some(name) => alloc::string::String::from(name),
            None => {
                let mut name = alloc::string::String::from(name.strip_prefix("NS")?.strip_suffix("Binding")?);
                name.get_mut(..1)?.make_ascii_lowercase();
                name
            }
        },
    }))
}
extern "C" fn info(object: Id, _: Sel, what: Id) -> Id {
    let found = objc::get_bound(object, key(&text::shown(what)));
    if found.is_null() {
        return found;
    }
    let it = tie(found);
    let options = if it.options.get().is_null() { table::make(&[]) } else { it.options.get() };
    table::make(&[(text::make("NSObservedObject"), it.to.get()), (text::make("NSObservedKeyPath"), it.path.get()), (text::make("NSOptions"), options)])
}
fn option(it: &Tie, name: &str) -> Option<Id> {
    let all = it.options.get();
    if all.is_null() { None } else { Some(send!(all, "objectForKey:", text::make(name))).filter(|it| !it.is_null()) }
}
extern "C" fn seen(object: Id, _: Sel, _: Id, _: Id, _: Id, _: usize) {
    show(tie(object));
}
/// The value as it is to be shown.
fn now(it: &Tie) -> Id {
    let value = send!(it.to.get(), "valueForKeyPath:", it.path.get());
    let value = if it.changes.get().is_null() { value } else { send!(it.changes.get(), "transformedValue:", value) };
    let value = if value == number::nothing() { null_mut() } else { value };
    if value.is_null() { option(it, "NSNullPlaceholder").unwrap_or(value) } else { value }
}
fn is_true(value: Id) -> bool {
    !value.is_null() && objc::responds(value, sel!("boolValue")) && send!(value, "boolValue"; bool)
}
/// `enabled2` is another that has to be so too.
fn plain(name: &str) -> &str {
    name.trim_end_matches(|c: char| c.is_ascii_digit())
}
fn show(it: &Tie) {
    let object = it.object.get();
    let name = text::shown(it.name.get());
    let value = now(it);
    let whole = |or: i64| if value.is_null() { or } else { send!(value, "integerValue"; i64) };
    let all_of = |name: &str| -> Vec<bool> { ties(object).into_iter().map(tie).filter(|other| plain(&text::shown(other.name.get())) == name).map(|other| is_true(now(other))).collect() };
    match plain(&name) {
        "value" | "data" | "attributedString" => {
            let set = if objc::responds(object, sel!("setObjectValue:")) { sel!("setObjectValue:") } else { sel!("setString:") };
            if objc::responds(object, set) {
                let value = if value.is_null() && set == sel!("setString:") { text::make("") } else { value };
                objc::set(object, set, value);
            }
        }
        "enabled" => send!(object, "setEnabled:", all_of("enabled").into_iter().all(|is| is); ()),
        "editable" => send!(object, "setEditable:", all_of("editable").into_iter().all(|is| is); ()),
        "hidden" => send!(object, "setHidden:", all_of("hidden").into_iter().any(|is| is); ()),
        "selectedIndex" => {
            let set = if objc::responds(object, sel!("setSelectedSegment:")) { sel!("setSelectedSegment:") } else { sel!("selectItemAtIndex:") };
            objc::set(object, set, whole(-1));
        }
        "selectedTag" => {
            let set = if objc::responds(object, sel!("selectSegmentWithTag:")) { sel!("selectSegmentWithTag:") } else { sel!("selectItemWithTag:") };
            objc::set(object, set, whole(0));
        }
        "selectedValue" | "selectedObject" if objc::responds(object, sel!("selectItemWithTitle:")) => {
            if !value.is_null() {
                send!(object, "selectItemWithTitle:", send!(value, "description"); ());
            }
        }
        // Whatever else it has: it is set as any value is.
        other => {
            let mut letters = other.chars();
            let set = letters.next().map_or(String::new(), |first| format!("set{}{}:", first.to_ascii_uppercase(), letters.as_str()));
            if objc::responds(object, objc::name(set.as_bytes())) {
                send!(object, "setValue:forKey:", value, text::make(other); ());
            }
        }
    }
}
/// The person has changed what a control shows.
pub fn tell_back(object: Id) {
    for one in ties(object) {
        let it = tie(one);
        let name = text::shown(it.name.get());
        let value = match name.as_str() {
            "value" => send!(object, "objectValue"),
            "selectedIndex" if objc::responds(object, sel!("selectedSegment")) => number::whole(send!(object, "selectedSegment"; i64)),
            "selectedIndex" => number::whole(send!(object, "indexOfSelectedItem"; i64)),
            "selectedTag" => number::whole(send!(object, "selectedTag"; i64)),
            "selectedValue" => send!(object, "titleOfSelectedItem"),
            _ => continue,
        };
        let turns = it.changes.get();
        let value = if turns.is_null() {
            value
        } else if send!(objc::class_of(turns).cast(), "allowsReverseTransformation"; bool) {
            send!(turns, "reverseTransformedValue:", value)
        } else {
            continue;
        };
        objc::retain(one);
        send!(it.to.get(), "setValue:forKeyPath:", value, it.path.get(); ());
        objc::release(one);
    }
}

// Making another value of one.

static NAMED: Shared<BTreeMap<String, usize>> = Shared::new(BTreeMap::new());
const TURNS: [&str; 5] = ["NSNegateBoolean", "NSIsNil", "NSIsNotNil", "NSUnarchiveFromData", "NSKeyedUnarchiveFromData"];

extern "C" fn named(_: Id, _: Sel, name: Id) -> Id {
    let name = text::shown(name);
    if let Some(&known) = NAMED.take().get(&name) {
        return known as Id;
    }
    let new = if let Some(at) = TURNS.iter().position(|one| *one == name) {
        let new = objc::new("WolfTransformer");
        kept::<Turn>(new).0.set(at as u8);
        new
    } else {
        // A class of that name is one, made when it is first asked for.
        let class = objc::class(&name);
        if class.is_null() || !crate::found::is_below(class, core::ptr::null(), objc::class("NSValueTransformer")) {
            return null_mut();
        }
        objc::new(&name)
    };
    NAMED.take().insert(name, new as usize);
    new
}
extern "C" fn set_named(_: Id, _: Sel, new: Id, name: Id) {
    let name = text::shown(name);
    let old = if new.is_null() { NAMED.take().remove(&name) } else { NAMED.take().insert(name, objc::retain(new) as usize) };
    if let Some(old) = old {
        objc::autorelease(old as Id);
    }
}
extern "C" fn names(_: Id, _: Sel) -> Id {
    let mut all: Vec<Id> = TURNS.iter().map(|one| text::make(one)).collect();
    all.extend(NAMED.take().keys().filter(|one| !TURNS.contains(&one.as_str())).map(|one| text::make(one)));
    list::make(&all)
}
extern "C" fn text_class(_: Id, _: Sel) -> Id {
    objc::class("NSString").cast()
}
extern "C" fn same(_: Id, _: Sel, value: Id) -> Id {
    value
}
extern "C" fn back(object: Id, _: Sel, value: Id) -> Id {
    if !send!(objc::class_of(object).cast(), "allowsReverseTransformation"; bool) {
        crate::found::raise("NSInternalInconsistencyException", "this transformer has no way back");
    }
    send!(object, "transformedValue:", value)
}
extern "C" fn turn(object: Id, name: Sel, value: Id) -> Id {
    match kept::<Turn>(object).0.get() {
        0 => number::truth(!is_true(value)),
        1 => number::truth(value.is_null()),
        2 => number::truth(!value.is_null()),
        _ if value.is_null() => value,
        _ if name == sel!("reverseTransformedValue:") => send!(objc::class("NSKeyedArchiver").cast(), "archivedDataWithRootObject:", value),
        _ => archive::open(&list::bytes_of(value)).map_or(null_mut(), |coder| archive::get(coder, "root")),
    }
}

// What the person has chosen, as an object that can be watched.

extern "C" fn shared(_: Id, _: Sel) -> Id {
    one_for_all!("NSUserDefaultsController")
}
extern "C" fn read(object: Id, name: Sel, coder: Id) -> Id {
    if archive::truth(coder, "NSSharedInstance") {
        objc::release(object);
        return objc::retain(shared(null_mut(), name));
    }
    object
}
extern "C" fn init(object: Id, _: Sel, _: Id, first: Id) -> Id {
    kept::<Chosen>(object).first.set(first);
    object
}
extern "C" fn defaults(_: Id, _: Sel) -> Id {
    send!(objc::class("NSUserDefaults").cast(), "standardUserDefaults")
}
extern "C" fn values(object: Id, _: Sel) -> Id {
    let it = kept::<Chosen>(object);
    if it.values.get().is_null() {
        let new = objc::new("WolfChosenValues");
        it.values.set(new);
        objc::release(new);
    }
    it.values.get()
}
extern "C" fn first(object: Id, _: Sel) -> Id {
    kept::<Chosen>(object).first.get()
}
extern "C" fn set_first(object: Id, name: Sel, all: Id) {
    kept::<Chosen>(object).first.set(all);
    // They count where nothing was chosen.
    if !all.is_null() {
        send!(defaults(object, name), "registerDefaults:", all; ());
    }
    chosen_changed();
}
extern "C" fn save(object: Id, name: Sel, _: Id) {
    send!(defaults(object, name), "synchronize"; bool);
}
extern "C" fn to_first(object: Id, name: Sel, _: Id) {
    let first = first(object, name);
    if !first.is_null() {
        for (key, _) in table::pairs(first) {
            send!(defaults(object, name), "removeObjectForKey:", key; ());
        }
    }
}
/// It is always at once here: what is asked for is kept for who asks.
extern "C" fn at_once(object: Id, _: Sel) -> bool {
    !kept::<Chosen>(object).waits.get()
}
extern "C" fn set_at_once(object: Id, _: Sel, on: bool) {
    kept::<Chosen>(object).waits.set(!on);
}
extern "C" fn value(object: Id, name: Sel, key: Id) -> Id {
    send!(defaults(object, name), "objectForKey:", key)
}
extern "C" fn set_value(object: Id, name: Sel, value: Id, key: Id) {
    let all = defaults(object, name);
    if value.is_null() {
        send!(all, "removeObjectForKey:", key; ());
    } else {
        send!(all, "setObject:forKey:", value, key; ());
    }
}
/// Something was chosen otherwise: whoever shows such a value shows the new one.
pub fn chosen_changed() {
    static BUSY: Shared<bool> = Shared::new(false);
    let all: Vec<Id> = TIES.take().iter().map(|one| one.1 as Id).collect();
    if all.is_empty() || core::mem::replace(&mut *BUSY.take(), true) {
        return;
    }
    for one in all.into_iter().filter(|&one| objc::is_kind(tie(one).to.get(), objc::class("NSUserDefaultsController"))) {
        show(tie(one));
    }
    *BUSY.take() = false;
}
