//! `NSLayoutConstraint`: what is said about where views are, and putting them
//! there (`wolfos_cocoa::solve`).

use alloc::{collections::BTreeMap, vec::Vec};
use core::{
    cell::Cell,
    ptr::null_mut,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use wolfos_cocoa::{
    shape::{Rect, Size},
    solve::{Is, MUST, Said, solve},
};

use super::{
    Known,
    view::{self, View, view},
    window,
};
use crate::{
    found::{Held, list, table, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};

/// `a = b * times + plus`, or at most or at least that.
struct Rule {
    a: Known,
    of_a: Cell<isize>,
    is: Cell<isize>,
    b: Known,
    of_b: Cell<isize>,
    times: Cell<f64>,
    plus: Cell<f64>,
    matters: Cell<f32>,
    /// The view that has it.
    at: Known,
    name: Held,
}
impl Default for Rule {
    fn default() -> Self {
        Self {
            a: Known::default(),
            of_a: Cell::default(),
            is: Cell::default(),
            b: Known::default(),
            of_b: Cell::default(),
            times: Cell::new(1.),
            plus: Cell::default(),
            matters: Cell::new(1000.),
            at: Known::default(),
            name: Held::default(),
        }
    }
}
keeps!(Rule);

/// One side, middle or length of a view (`NSLayoutAnchor`), to make rules of.
#[derive(Default)]
struct Anchor {
    of: Known,
    side: Cell<isize>,
}
keeps!(Anchor);

pub const CLASSES: &[Own] = &[Own { name: "NSLayoutConstraint", parent: "NSObject", keeps: keeping::<Rule>(), does: does! {
    "firstItem" first; "secondItem" second; "firstAttribute" of_first; "secondAttribute" of_second; "relation" relation; "multiplier" times; "constant" plus; "setConstant:" set_plus; "priority" matters;
    "setPriority:" set_matters; "isActive" is_active; "setActive:" set_active; "identifier" name; "setIdentifier:" set_name; "shouldBeArchived" view::no; "setShouldBeArchived:" ignored;
}, class_does: does! {
    "constraintWithItem:attribute:relatedBy:toItem:attribute:multiplier:constant:" new; "constraintsWithVisualFormat:options:metrics:views:" by_picture; "activateConstraints:" activate; "deactivateConstraints:" deactivate;
} },
Own { name: "NSLayoutAnchor", parent: "NSObject", keeps: keeping::<Anchor>(), does: does! {
    "constraintEqualToAnchor:" tie::<0>; "constraintGreaterThanOrEqualToAnchor:" tie::<1>; "constraintLessThanOrEqualToAnchor:" tie::<-1>;
    "constraintEqualToAnchor:constant:" tie_plus::<0>; "constraintGreaterThanOrEqualToAnchor:constant:" tie_plus::<1>; "constraintLessThanOrEqualToAnchor:constant:" tie_plus::<-1>;
    "item" anchored; "name" anchor_name;
}, class_does: &[] },
Own { name: "NSLayoutXAxisAnchor", parent: "NSLayoutAnchor", keeps: None, does: &[], class_does: &[] },
Own { name: "NSLayoutYAxisAnchor", parent: "NSLayoutAnchor", keeps: None, does: &[], class_does: &[] },
Own { name: "NSLayoutDimension", parent: "NSLayoutAnchor", keeps: None, does: does! {
    "constraintEqualToConstant:" tie_length::<0>; "constraintGreaterThanOrEqualToConstant:" tie_length::<1>; "constraintLessThanOrEqualToConstant:" tie_length::<-1>;
    "constraintEqualToAnchor:multiplier:" tie_times::<0>; "constraintGreaterThanOrEqualToAnchor:multiplier:" tie_times::<1>; "constraintLessThanOrEqualToAnchor:multiplier:" tie_times::<-1>;
    "constraintEqualToAnchor:multiplier:constant:" tie_all::<0>; "constraintGreaterThanOrEqualToAnchor:multiplier:constant:" tie_all::<1>;
    "constraintLessThanOrEqualToAnchor:multiplier:constant:" tie_all::<-1>;
}, class_does: &[] }];

/// What the sides are called, from `NSLayoutAttributeLeft` = 1 on.
const SIDES: [&str; 12] = ["left", "right", "top", "bottom", "leading", "trailing", "width", "height", "centerX", "centerY", "lastBaseline", "firstBaseline"];
/// A view's anchor of `SIDE`: a new one each time, alike all of them.
pub extern "C" fn anchor<const SIDE: isize>(object: Id, _: Sel) -> Id {
    let class = match SIDE {
        7 | 8 => "NSLayoutDimension",
        3 | 4 | 10..=12 => "NSLayoutYAxisAnchor",
        _ => "NSLayoutXAxisAnchor",
    };
    let new = objc::create(objc::class(class), 0);
    kept::<Anchor>(new).of.set(object);
    kept::<Anchor>(new).side.set(SIDE);
    objc::autorelease(new)
}
extern "C" fn anchored(object: Id, _: Sel) -> Id {
    kept::<Anchor>(object).of.get()
}
extern "C" fn anchor_name(object: Id, _: Sel) -> Id {
    text::make(SIDES[kept::<Anchor>(object).side.get() as usize - 1])
}
extern "C" fn tie_all<const IS: isize>(object: Id, _: Sel, other: Id, times: f64, plus: f64) -> Id {
    let (a, b) = (kept::<Anchor>(object), kept::<Anchor>(other));
    make(a.of.get(), a.side.get(), IS, b.of.get(), b.side.get(), times, plus)
}
extern "C" fn tie<const IS: isize>(object: Id, name: Sel, other: Id) -> Id {
    tie_all::<IS>(object, name, other, 1., 0.)
}
extern "C" fn tie_plus<const IS: isize>(object: Id, name: Sel, other: Id, plus: f64) -> Id {
    tie_all::<IS>(object, name, other, 1., plus)
}
extern "C" fn tie_times<const IS: isize>(object: Id, name: Sel, other: Id, times: f64) -> Id {
    tie_all::<IS>(object, name, other, times, 0.)
}
extern "C" fn tie_length<const IS: isize>(object: Id, _: Sel, plus: f64) -> Id {
    let a = kept::<Anchor>(object);
    make(a.of.get(), a.side.get(), IS, null_mut(), 0, 1., plus)
}

extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
fn rule(object: Id) -> &'static Rule {
    kept::<Rule>(object)
}
/// A new one: `a`'s, how, `b`'s, how many times and how much more.
pub fn make(a: Id, of_a: isize, is: isize, b: Id, of_b: isize, times: f64, plus: f64) -> Id {
    let new = objc::create(objc::class("NSLayoutConstraint"), 0);
    let it = rule(new);
    it.a.set(a);
    it.of_a.set(of_a);
    it.is.set(is);
    it.b.set(b);
    it.of_b.set(of_b);
    it.times.set(times);
    it.plus.set(plus);
    objc::autorelease(new)
}
#[allow(clippy::too_many_arguments)] // Apple's method has as many.
extern "C" fn new(_: Id, _: Sel, a: Id, of_a: isize, is: isize, b: Id, of_b: isize, times: f64, plus: f64) -> Id {
    make(a, of_a, is, b, of_b, times, plus)
}
extern "C" fn first(object: Id, _: Sel) -> Id {
    rule(object).a.get()
}
extern "C" fn second(object: Id, _: Sel) -> Id {
    rule(object).b.get()
}
extern "C" fn of_first(object: Id, _: Sel) -> isize {
    rule(object).of_a.get()
}
extern "C" fn of_second(object: Id, _: Sel) -> isize {
    rule(object).of_b.get()
}
extern "C" fn relation(object: Id, _: Sel) -> isize {
    rule(object).is.get()
}
extern "C" fn times(object: Id, _: Sel) -> f64 {
    rule(object).times.get()
}
extern "C" fn plus(object: Id, _: Sel) -> f64 {
    rule(object).plus.get()
}
fn changed(object: Id) {
    let at = rule(object).at.get();
    if !at.is_null() {
        wanted(at);
    }
}
extern "C" fn set_plus(object: Id, _: Sel, plus: f64) {
    if rule(object).plus.replace(plus) != plus {
        changed(object);
    }
}
extern "C" fn matters(object: Id, _: Sel) -> f32 {
    rule(object).matters.get()
}
extern "C" fn set_matters(object: Id, _: Sel, matters: f32) {
    if rule(object).matters.replace(matters) != matters {
        changed(object);
    }
}
extern "C" fn name(object: Id, _: Sel) -> Id {
    rule(object).name.get()
}
extern "C" fn set_name(object: Id, _: Sel, name: Id) {
    rule(object).name.set_copy(name);
}
extern "C" fn is_active(object: Id, _: Sel) -> bool {
    !rule(object).at.get().is_null()
}
extern "C" fn set_active(object: Id, name: Sel, is: bool) {
    let it = rule(object);
    if is && it.at.get().is_null() {
        let (a, b) = (it.a.get(), it.b.get());
        let to = if b.is_null() { a } else { send!(a, "ancestorSharedWithView:", b) };
        if to.is_null() {
            crate::found::raise("NSGenericException", "Unable to activate constraint with items which have no common ancestor");
        }
        send!(to, "addConstraint:", object; ());
    } else if !is && !it.at.get().is_null() {
        view::remove_rule(it.at.get(), name, object);
        it.at.set(null_mut());
    }
}
extern "C" fn activate(_: Id, name: Sel, all: Id) {
    list::items(all).into_iter().for_each(|one| set_active(one, name, true));
}
extern "C" fn deactivate(_: Id, name: Sel, all: Id) {
    list::items(all).into_iter().for_each(|one| set_active(one, name, false));
}
/// A view has it now.
pub fn added(object: Id, new: Id) {
    rule(new).at.set(object);
    wanted(object);
}
/// What a view has about one that is not in it any more goes.
pub fn drop_about(object: Id, gone: Id) {
    let all: Vec<Id> = view(object).rules.borrow().iter().copied().filter(|&one| [rule(one).a.get(), rule(one).b.get()].into_iter().any(|side| !side.is_null() && side != object && view::is_view(side) && within(side, gone))).collect();
    for one in all {
        view::remove_rule(object, core::ptr::null(), one);
        rule(one).at.set(null_mut());
    }
}
fn within(object: Id, other: Id) -> bool {
    view::is_in(object, core::ptr::null(), other)
}
/// How often something changed in views that are in no window.
static UNSEEN: AtomicUsize = AtomicUsize::new(0);
pub fn unseen() -> usize {
    UNSEEN.load(Relaxed)
}
/// The window this is in is to be laid out before it is drawn.
pub fn wanted(object: Id) {
    let window = view(object).window.get();
    if window.is_null() {
        UNSEEN.fetch_add(1, Relaxed);
    } else {
        window::it(window).unlaid.set(true);
    }
}

// Pictures of rules: "H:|-[a(>=20)]-8-[b]-|".

/// Between views, and between a view and its parent's edge.
const SPACE: f64 = 8.;
const EDGE: f64 = 20.;
struct Picture<'a> {
    left: &'a str,
    sizes: Id,
}
/// How much, as what, how much it matters, and of which view if it is its size.
type Amount = (isize, f64, f32, Option<alloc::string::String>);
impl Picture<'_> {
    fn eat(&mut self, what: &str) -> bool {
        self.left.strip_prefix(what).map(|rest| self.left = rest).is_some()
    }
    fn word(&mut self) -> &str {
        let end = self.left.find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '.')).unwrap_or(self.left.len());
        let (word, rest) = self.left.split_at(end);
        self.left = rest;
        word
    }
    fn amount(&mut self, word: &str) -> Option<f64> {
        word.parse().ok().or_else(|| {
            let known = if self.sizes.is_null() { null_mut() } else { table::get_value(self.sizes, word) };
            (!known.is_null()).then(|| send!(known, "doubleValue"; f64))
        })
    }
    fn part(&mut self) -> Option<Amount> {
        let is = if self.eat(">=") {
            1
        } else if self.eat("<=") {
            -1
        } else {
            self.eat("==");
            0
        };
        let word = alloc::string::String::from(self.word());
        let much = self.amount(&word);
        let matters = if self.eat("@") {
            let word = alloc::string::String::from(self.word());
            self.amount(&word)? as f32
        } else {
            1000.
        };
        Some(match much {
            Some(much) => (is, much, matters, None),
            None if !word.is_empty() => (is, 0., matters, Some(word)),
            None => return None,
        })
    }
    /// All of them in brackets.
    fn parts(&mut self) -> Option<Vec<Amount>> {
        let mut all = Vec::new();
        loop {
            all.push(self.part()?);
            if self.eat(")") {
                return Some(all);
            }
            if !self.eat(",") {
                return None;
            }
        }
    }
}
extern "C" fn by_picture(_: Id, _: Sel, form: Id, options: usize, sizes: Id, views: Id) -> Id {
    let form: alloc::string::String = text::shown(form).chars().filter(|ch| !ch.is_whitespace()).collect();
    let all = read_picture(&form, options, sizes, views);
    all.map_or_else(|| crate::found::raise("NSInvalidArgumentException", &alloc::format!("Unable to parse constraint format: {form}")), |all| list::make(&all))
}
fn read_picture(form: &str, options: usize, sizes: Id, views: Id) -> Option<Vec<Id>> {
    let mut at = Picture { left: form, sizes };
    let up = at.eat("V:");
    if !up {
        at.eat("H:");
    }
    let (begin, end, long) = if up { (3, 4, 8) } else { (5, 6, 7) };
    let mut all = Vec::new();
    let mut shown: Vec<Id> = Vec::new();
    let mut add = |a, of_a, amount: &Amount, b, of_b| {
        let new = make(a, of_a, amount.0, b, of_b, 1., amount.1);
        rule(new).matters.set(amount.2);
        all.push(new);
    };
    // What the next view is after, if not the parent's edge, and how far.
    let mut last: Option<Id> = None;
    let mut space: Option<Vec<Amount>> = None;
    let mut from_edge = at.eat("|");
    loop {
        if at.eat("-") {
            space = Some(if at.eat("(") {
                at.parts()?
            } else if at.left.starts_with(['[', '|']) {
                alloc::vec![(0, if from_edge || at.left.starts_with('|') { EDGE } else { SPACE }, 1000., None)]
            } else {
                alloc::vec![at.part()?]
            });
            if !(at.left.starts_with(['[', '|'])) && !at.eat("-") {
                return None;
            }
        }
        if at.eat("[") {
            let word = alloc::string::String::from(at.word());
            let one = Some(table::get_value(views, &word)).filter(|one| !one.is_null())?;
            if at.eat("(") {
                for amount in at.parts()? {
                    let other = match &amount.3 {
                        Some(word) => Some(table::get_value(views, word)).filter(|one| !one.is_null())?,
                        None => null_mut(),
                    };
                    add(one, long, &amount, other, if other.is_null() { 0 } else { long });
                }
            }
            if !at.eat("]") {
                return None;
            }
            for amount in space.take().unwrap_or_else(|| alloc::vec![(0, 0., 1000., None)]) {
                match last {
                    Some(last) => add(one, begin, &amount, last, end),
                    None if from_edge => add(one, begin, &amount, send!(one, "superview"), begin),
                    None => {}
                }
            }
            last = Some(one);
            shown.push(one);
        } else if at.eat("|") {
            let last = last?;
            for amount in space.take().unwrap_or_else(|| alloc::vec![(0, 0., 1000., None)]) {
                add(send!(last, "superview"), end, &amount, last, end);
            }
        } else {
            break;
        }
        from_edge = false;
    }
    if !at.left.is_empty() {
        return None;
    }
    // `NSLayoutFormatOptions`: bits for what all have the same.
    for of in 1..=11 {
        if options & 1 << of != 0 {
            for pair in shown.windows(2) {
                add(pair[0], of, &(0, 0., 1000., None), pair[1], of);
            }
        }
    }
    Some(all)
}

// Solving.

/// Each view has four numbers: left, top, width and height, from the upper left
/// corner of all.
#[derive(Default)]
struct Plan {
    said: Vec<Said>,
    values: Vec<f64>,
    numbers: BTreeMap<usize, u32>,
    all: Vec<Id>,
}
/// Nearly has to be, but can give way instead of nothing being right.
const NEARLY: u16 = 999;
type Parts = Vec<(u32, f64)>;

fn collect(at: Id, to: &mut Vec<Id>) {
    to.push(at);
    for child in view::children_of(at) {
        collect(child, to);
    }
}
impl Plan {
    fn new(root: Id) -> Self {
        let mut it = Self::default();
        collect(root, &mut it.all);
        it.numbers = it.all.iter().enumerate().map(|(n, &one)| (one as usize, n as u32 * 4)).collect();
        it
    }
    /// Whether there is anything to be solved.
    fn is_wanted(&self) -> bool {
        self.all.iter().any(|&one| !view(one).by_frame.get() || !view(one).rules.borrow().is_empty())
    }
    fn say(&mut self, parts: &[(u32, f64)], plus: f64, is: Is, matters: u16) {
        self.said.push(Said { parts: parts.to_vec(), plus, is, matters });
    }
    /// What an `NSLayoutAttribute` of a view is, by its numbers.
    fn part(&self, object: Id, of: isize) -> Option<(Parts, f64)> {
        let n = *self.numbers.get(&(object as usize))?;
        let (left, top, width, height) = (n, n + 1, n + 2, n + 3);
        Some(match of {
            1 | 5 => (alloc::vec![(left, 1.)], 0.),
            2 | 6 => (alloc::vec![(left, 1.), (width, 1.)], 0.),
            3 => (alloc::vec![(top, 1.)], 0.),
            4 => (alloc::vec![(top, 1.), (height, 1.)], 0.),
            7 => (alloc::vec![(width, 1.)], 0.),
            8 => (alloc::vec![(height, 1.)], 0.),
            9 => (alloc::vec![(left, 1.), (width, 0.5)], 0.),
            10 => (alloc::vec![(top, 1.), (height, 0.5)], 0.),
            11 => (alloc::vec![(top, 1.), (height, 1.)], -send!(object, "baselineOffsetFromBottom"; f64)),
            12 => (alloc::vec![(top, 1.)], send!(object, "firstBaselineOffsetFromTop"; f64)),
            _ => return None,
        })
    }
    fn rule(&mut self, one: Id) {
        let it = rule(one);
        let Some((mut parts, mut plus)) = self.part(it.a.get(), it.of_a.get()) else { return };
        if it.of_b.get() != 0 && !it.b.get().is_null() {
            let times = it.times.get();
            let Some((other, more)) = self.part(it.b.get(), it.of_b.get()) else { return };
            for (n, much) in other {
                match parts.iter_mut().find(|part| part.0 == n) {
                    Some(part) => part.1 -= much * times,
                    None => parts.push((n, -much * times)),
                }
            }
            plus -= more * times;
        }
        plus -= it.plus.get();
        let is = match it.is.get() {
            -1 => Is::Less,
            0 => Is::Equal,
            _ => Is::More,
        };
        parts.retain(|part| part.1 != 0.);
        self.say(&parts, plus, is, (it.matters.get() as u16).clamp(1, MUST));
    }
    /// All that is said about all views but the outermost one's size.
    fn all_rules(&mut self) {
        for (n, one) in self.all.clone().into_iter().enumerate() {
            let it = view(one);
            let own = n as u32 * 4;
            self.say(&[(own + 2, 1.)], 0., Is::More, MUST);
            self.say(&[(own + 3, 1.)], 0., Is::More, MUST);
            if n == 0 {
                self.say(&[(own, 1.)], 0., Is::Equal, MUST);
                self.say(&[(own + 1, 1.)], 0., Is::Equal, MUST);
            } else {
                self.by_frame(own, it);
            }
            if !it.by_frame.get() {
                self.own_size(one, own, it);
            }
        }
        for one in self.all.clone() {
            for one in view(one).rules.borrow().clone() {
                self.rule(one);
            }
        }
    }
    fn by_frame(&mut self, own: u32, it: &View) {
        let parent = it.parent.get();
        let Some(&up) = self.numbers.get(&(parent as usize)) else { return };
        if let Some([left, top, right, bottom]) = it.inside.get() {
            self.say(&[(own, 1.), (up, -1.)], -left, Is::Equal, NEARLY);
            self.say(&[(own + 1, 1.), (up + 1, -1.)], -top, Is::Equal, NEARLY);
            self.say(&[(own, 1.), (own + 2, 1.), (up, -1.), (up + 2, -1.)], right, Is::Equal, NEARLY);
            self.say(&[(own + 1, 1.), (own + 3, 1.), (up + 1, -1.), (up + 3, -1.)], bottom, Is::Equal, NEARLY);
            return;
        }
        if !it.by_frame.get() {
            return;
        }
        let (r, around, mask) = (it.frame.get(), view::area(parent), it.mask.get());
        let (x, right) = (r.at.x - around.at.x, around.right() - r.right());
        let flipped = view::flipped(parent);
        let (y, bottom) = if flipped { (r.at.y - around.at.y, around.top() - r.top()) } else { (around.top() - r.top(), r.at.y - around.at.y) };
        // The bits: before it, itself, after it; upwards the other way round.
        let up_bits = mask >> 3 & 7;
        let up_bits = if flipped { up_bits } else { up_bits & 2 | up_bits >> 2 | (up_bits & 1) << 2 };
        for (bits, at, before, after, long) in [(mask & 7, 0, x, right, r.size.width), (up_bits, 1, y, bottom, r.size.height)] {
            let begin = [(own + at, 1.), (up + at, -1.)];
            let end = [(own + at, 1.), (own + at + 2, 1.), (up + at, -1.), (up + at + 2, -1.)];
            match bits {
                2 => {
                    self.say(&begin, -before, Is::Equal, NEARLY);
                    self.say(&end, after, Is::Equal, NEARLY);
                }
                1 => {
                    self.say(&end, after, Is::Equal, NEARLY);
                    self.say(&[(own + at + 2, 1.)], -long, Is::Equal, NEARLY);
                }
                _ => {
                    self.say(&begin, -before, Is::Equal, NEARLY);
                    self.say(&[(own + at + 2, 1.)], -long, Is::Equal, NEARLY);
                }
            }
        }
    }
    fn own_size(&mut self, one: Id, own: u32, it: &View) {
        let size = view::own_size(one);
        for (n, long) in [size.width, size.height].into_iter().enumerate() {
            if long >= 0. {
                let of = own + 2 + n as u32;
                self.say(&[(of, 1.)], -long, Is::More, (it.resist[n].get() as u16).clamp(1, MUST));
                self.say(&[(of, 1.)], -long, Is::Less, (it.hug[n].get() as u16).clamp(1, MUST));
            }
        }
    }
    /// The outermost is this large, as far as that can be; that is all.
    fn sized(&mut self, size: Size, matters: u16) {
        self.say(&[(2, 1.)], -size.width, Is::Equal, matters);
        self.say(&[(3, 1.)], -size.height, Is::Equal, matters);
        self.values = solve(self.all.len() * 4, &self.said);
    }
    fn place(&self, n: usize) -> [f64; 4] {
        [0, 1, 2, 3].map(|of| self.values[n * 4 + of])
    }
    /// Put all views where they are to be.
    fn apply(&self) {
        for (n, &one) in self.all.iter().enumerate().skip(1) {
            let it = view(one);
            if it.by_frame.get() && it.inside.get().is_none() {
                continue;
            }
            let parent = it.parent.get();
            let Some(&up) = self.numbers.get(&(parent as usize)) else { continue };
            let (own, around) = (self.place(n), self.place(up as usize / 4));
            // Whole pixels, so that edges that meet still do.
            let round = |at: f64| libm::round(at);
            let (left, top) = (round(own[0]) - round(around[0]), round(own[1]) - round(around[1]));
            let (width, height) = (round(own[0] + own[2]) - round(own[0]), round(own[1] + own[3]) - round(own[1]));
            let from = it_from(parent);
            let y = if view::flipped(parent) { from.1 + top } else { from.1 + view::size(parent).height - top - height };
            view::place(one, Rect::new(from.0 + left, y, width.max(0.), height.max(0.)));
        }
    }
}
/// A parent that is scrolled has other places, but what is in it does not move
/// by that.
fn it_from(parent: Id) -> (f64, f64) {
    if objc::is_kind(parent, objc::class("NSClipView")) { (0., 0.) } else { (view(parent).from.get().x, view(parent).from.get().y) }
}
fn tell(all: &[Id]) {
    for &one in all {
        send!(one, "updateConstraints"; ());
    }
}
fn told(all: &[Id]) {
    for &one in all {
        send!(one, "layout"; ());
    }
}
/// Lay out what is in a window of this size: how large it has to be.
pub fn window(root: Id, size: Size) -> Size {
    let mut plan = Plan::new(root);
    tell(&plan.all);
    if !plan.is_wanted() {
        told(&plan.all);
        return size;
    }
    plan.all_rules();
    // A window stays as large as it is, unless what is in it does not fit.
    plan.sized(size, 500);
    let new = plan.place(0);
    let new = Size { width: libm::ceil(new[2] - 0.01), height: libm::ceil(new[3] - 0.01) };
    view::place(root, Rect { size: new, ..Rect::default() });
    plan.apply();
    told(&plan.all);
    new
}
/// The same for views that are in no window.
pub fn alone(root: Id) {
    objc::pooled(|| {
        let mut plan = Plan::new(root);
        if plan.is_wanted() {
            plan.all_rules();
            plan.sized(view::size(root), NEARLY);
            plan.apply();
        }
    });
}
/// The smallest a view can be, by what is in it.
pub fn least(root: Id) -> Size {
    let mut plan = Plan::new(root);
    objc::pooled(|| plan.all_rules());
    if view(root).by_frame.get() {
        plan.own_size(root, 0, view(root));
    }
    plan.sized(Size::default(), 50);
    let all = plan.place(0);
    Size { width: libm::ceil(all[2] - 0.01), height: libm::ceil(all[3] - 0.01) }
}

text::with_words! { views_by_name views_by_name_words 2 "rdx"; }
extern "C" fn views_by_name_words(names: Id, first: Id, words: *mut crate::stdio::Rest) -> Id {
    let all = list::words_until_null(first, words);
    let names = text::shown(names);
    let pairs: Vec<(Id, Id)> = names.split(',').zip(all).map(|(name, one)| (text::make(name.trim()), one)).collect();
    table::make(&pairs)
}
pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_NSViewNoInstrinsicMetric" | "_NSViewNoIntrinsicMetric" => crate::found::value(-1.0f64),
        "__NSDictionaryOfVariableBindings" => views_by_name as *const (),
        _ => return None,
    })
}
