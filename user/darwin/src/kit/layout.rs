//! Where views go by constraints: `NSLayoutConstraint`, and what a view says of
//! its own size.

use alloc::{collections::BTreeMap, vec::Vec};
use core::{cell::Cell, ptr::null_mut};

use super::{
    holders,
    view::{self, children_of, flipped, of},
    window,
};
use crate::{
    found::{Held, list},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};
use wolfos_cocoa::{
    shape::{Rect, Size},
    solve::{Is, MUST, Solver},
};

#[derive(Default)]
struct Tie {
    /// The two views, as numbers: they are not kept by us.
    one: Cell<usize>,
    other: Cell<usize>,
    what: Cell<(i64, i64)>,
    is: Cell<i64>,
    by: Cell<f64>,
    plus: Cell<f64>,
    matters: Cell<f32>,
    name: Held,
    /// Who has it.
    at: Cell<usize>,
}
keeps!(Tie);
#[derive(Default)]
struct Anchor(Cell<usize>, Cell<i64>);
keeps!(Anchor);

pub const CLASSES: &[Own] = &[
    Own { name: "NSLayoutConstraint", parent: "NSObject", keeps: keeping::<Tie>(), does: does! {
        "firstItem" first; "secondItem" second; "firstAttribute" first_what; "secondAttribute" second_what; "relation" relation; "multiplier" multiplier; "constant" constant;
        "setConstant:" set_constant; "priority" priority; "setPriority:" set_priority; "identifier" name; "setIdentifier:" set_name; "isActive" active; "setActive:" set_active;
    }, class_does: does! {
        "constraintWithItem:attribute:relatedBy:toItem:attribute:multiplier:constant:" make; "activateConstraints:" activate; "deactivateConstraints:" deactivate;
    } },
    Own { name: "NSLayoutAnchor", parent: "NSObject", keeps: keeping::<Anchor>(), does: does! {
        "constraintEqualToAnchor:" tie_plain::<0>; "constraintGreaterThanOrEqualToAnchor:" tie_plain::<1>; "constraintLessThanOrEqualToAnchor:" tie_plain::<-1>;
        "constraintEqualToAnchor:constant:" tie_plus::<0>; "constraintGreaterThanOrEqualToAnchor:constant:" tie_plus::<1>; "constraintLessThanOrEqualToAnchor:constant:" tie_plus::<-1>;
        "constraintEqualToConstant:" tie_size::<0>; "constraintGreaterThanOrEqualToConstant:" tie_size::<1>; "constraintLessThanOrEqualToConstant:" tie_size::<-1>;
        "constraintEqualToAnchor:multiplier:" tie_by::<0>; "constraintGreaterThanOrEqualToAnchor:multiplier:" tie_by::<1>; "constraintLessThanOrEqualToAnchor:multiplier:" tie_by::<-1>;
        "constraintEqualToAnchor:multiplier:constant:" tie_by_plus::<0>; "constraintGreaterThanOrEqualToAnchor:multiplier:constant:" tie_by_plus::<1>;
        "constraintLessThanOrEqualToAnchor:multiplier:constant:" tie_by_plus::<-1>;
    }, class_does: &[] },
];

mod what {
    pub const LEFT: i64 = 1;
    pub const RIGHT: i64 = 2;
    pub const TOP: i64 = 3;
    pub const BOTTOM: i64 = 4;
    pub const LEADING: i64 = 5;
    pub const TRAILING: i64 = 6;
    pub const WIDTH: i64 = 7;
    pub const HEIGHT: i64 = 8;
    pub const MIDDLE_X: i64 = 9;
    pub const MIDDLE_Y: i64 = 10;
    pub const BASELINE: i64 = 11;
    pub const FIRST_BASELINE: i64 = 12;
}

fn tie(one: Id, a: i64, is: i64, other: Id, b: i64, by: f64, plus: f64) -> Id {
    let new = objc::create(objc::class("NSLayoutConstraint"), 0);
    let kept = kept::<Tie>(new);
    kept.one.set(one as usize);
    kept.other.set(other as usize);
    kept.what.set((a, b));
    kept.is.set(is);
    kept.by.set(by);
    kept.plus.set(plus);
    kept.matters.set(1000.);
    objc::autorelease(new)
}
#[allow(clippy::too_many_arguments)] // Apple's method has as many.
extern "C" fn make(_: Id, _: Sel, one: Id, a: i64, is: i64, other: Id, b: i64, by: f64, plus: f64) -> Id {
    tie(one, a, is, other, b, by, plus)
}
extern "C" fn first(object: Id, _: Sel) -> Id {
    kept::<Tie>(object).one.get() as Id
}
extern "C" fn second(object: Id, _: Sel) -> Id {
    kept::<Tie>(object).other.get() as Id
}
extern "C" fn first_what(object: Id, _: Sel) -> i64 {
    kept::<Tie>(object).what.get().0
}
extern "C" fn second_what(object: Id, _: Sel) -> i64 {
    kept::<Tie>(object).what.get().1
}
extern "C" fn relation(object: Id, _: Sel) -> i64 {
    kept::<Tie>(object).is.get()
}
extern "C" fn multiplier(object: Id, _: Sel) -> f64 {
    kept::<Tie>(object).by.get()
}
extern "C" fn constant(object: Id, _: Sel) -> f64 {
    kept::<Tie>(object).plus.get()
}
extern "C" fn set_constant(object: Id, _: Sel, plus: f64) {
    kept::<Tie>(object).plus.set(plus);
    needs(kept::<Tie>(object).at.get() as Id);
}
extern "C" fn priority(object: Id, _: Sel) -> f32 {
    kept::<Tie>(object).matters.get()
}
extern "C" fn set_priority(object: Id, _: Sel, matters: f32) {
    kept::<Tie>(object).matters.set(matters);
    needs(kept::<Tie>(object).at.get() as Id);
}
extern "C" fn name(object: Id, _: Sel) -> Id {
    kept::<Tie>(object).name.get()
}
extern "C" fn set_name(object: Id, _: Sel, name: Id) {
    kept::<Tie>(object).name.set_copy(name);
}
extern "C" fn active(object: Id, _: Sel) -> bool {
    kept::<Tie>(object).at.get() != 0
}
extern "C" fn set_active(object: Id, name: Sel, on: bool) {
    let kept = kept::<Tie>(object);
    let at = kept.at.get() as Id;
    if on && at.is_null() {
        let (one, other) = (kept.one.get() as Id, kept.other.get() as Id);
        let place = if other.is_null() { one } else { view::shared(one, name, other) };
        if place.is_null() {
            crate::found::raise("NSGenericException", "Unable to activate constraint with anchors because they have no common ancestor.");
        }
        add(place, name, object);
    } else if !on && !at.is_null() {
        remove(at, name, object);
    }
}
extern "C" fn activate(_: Id, name: Sel, all: Id) {
    for one in list::items(all) {
        set_active(one, name, true);
    }
}
extern "C" fn deactivate(_: Id, name: Sel, all: Id) {
    for one in list::items(all) {
        set_active(one, name, false);
    }
}

pub extern "C" fn anchor<const N: i64>(object: Id, _: Sel) -> Id {
    let new = objc::create(objc::class("NSLayoutAnchor"), 0);
    kept::<Anchor>(new).0.set(object as usize);
    kept::<Anchor>(new).1.set(N);
    objc::autorelease(new)
}
fn ends(anchor: Id) -> (Id, i64) {
    if anchor.is_null() { (null_mut(), 0) } else { (kept::<Anchor>(anchor).0.get() as Id, kept::<Anchor>(anchor).1.get()) }
}
extern "C" fn tie_by_plus<const IS: i64>(object: Id, _: Sel, other: Id, by: f64, plus: f64) -> Id {
    let ((one, a), (other, b)) = (ends(object), ends(other));
    tie(one, a, IS, other, b, by, plus)
}
extern "C" fn tie_plain<const IS: i64>(object: Id, name: Sel, other: Id) -> Id {
    tie_by_plus::<IS>(object, name, other, 1., 0.)
}
extern "C" fn tie_plus<const IS: i64>(object: Id, name: Sel, other: Id, plus: f64) -> Id {
    tie_by_plus::<IS>(object, name, other, 1., plus)
}
extern "C" fn tie_by<const IS: i64>(object: Id, name: Sel, other: Id, by: f64) -> Id {
    tie_by_plus::<IS>(object, name, other, by, 0.)
}
extern "C" fn tie_size<const IS: i64>(object: Id, name: Sel, plus: f64) -> Id {
    tie_by_plus::<IS>(object, name, null_mut(), 1., plus)
}

// What a view knows of them.

pub extern "C" fn add(object: Id, _: Sel, tie: Id) {
    if tie.is_null() || of(object).ties.borrow().contains(&tie) {
        return;
    }
    of(object).ties.borrow_mut().push(objc::retain(tie));
    kept::<Tie>(tie).at.set(object as usize);
    needs(object);
}
pub extern "C" fn add_all(object: Id, name: Sel, all: Id) {
    for one in list::items(all) {
        add(object, name, one);
    }
}
pub extern "C" fn remove(object: Id, _: Sel, tie: Id) {
    let mut all = of(object).ties.borrow_mut();
    if let Some(at) = all.iter().position(|&one| one == tie) {
        all.remove(at);
        drop(all);
        kept::<Tie>(tie).at.set(0);
        objc::autorelease(tie);
        needs(object);
    }
}
pub extern "C" fn remove_all(object: Id, name: Sel, all: Id) {
    for one in list::items(all) {
        remove(object, name, one);
    }
}
pub extern "C" fn all(object: Id, _: Sel) -> Id {
    let all = of(object).ties.borrow().clone();
    list::make(&all)
}
/// A view is no more in another: what tied it to what is outside goes.
pub fn left(from: Id, view: Id) {
    let mut one = from;
    while !one.is_null() {
        let gone: Vec<Id> = of(one).ties.borrow().iter().copied().filter(|&tie| {
            let kept = kept::<Tie>(tie);
            [kept.one.get(), kept.other.get()].iter().any(|&end| end != 0 && view::inside(end as Id, view))
        }).collect();
        for tie in gone {
            remove(one, core::ptr::null(), tie);
        }
        one = of(one).parent.get();
    }
}
pub extern "C" fn is_free(object: Id, _: Sel) -> bool {
    !of(object).tied.get()
}
pub extern "C" fn set_free(object: Id, _: Sel, on: bool) {
    of(object).tied.set(!on);
    needs(object);
}
pub extern "C" fn no_size(_: Id, _: Sel) -> Size {
    Size { width: -1., height: -1. }
}
pub extern "C" fn changed(object: Id, _: Sel) {
    needs(object);
}
pub extern "C" fn set_needs(object: Id, _: Sel, on: bool) {
    if on {
        needs(object);
    }
}
pub fn needs(view: Id) {
    if !view.is_null() {
        window::needs_layout(of(view).window.get());
    }
}
pub extern "C" fn now(object: Id, _: Sel) {
    window::lay_out(of(object).window.get());
}
/// 0 across, 1 down.
pub extern "C" fn hugs(object: Id, _: Sel, way: usize) -> f32 {
    of(object).hug.get()[way & 1]
}
pub extern "C" fn set_hugs(object: Id, _: Sel, much: f32, way: usize) {
    let mut now = of(object).hug.get();
    now[way & 1] = much;
    of(object).hug.set(now);
    needs(object);
}
pub extern "C" fn resists(object: Id, _: Sel, way: usize) -> f32 {
    of(object).resist.get()[way & 1]
}
pub extern "C" fn set_resists(object: Id, _: Sel, much: f32, way: usize) {
    let mut now = of(object).resist.get();
    now[way & 1] = much;
    of(object).resist.set(now);
    needs(object);
}
pub extern "C" fn no_baseline(_: Id, _: Sel) -> f64 {
    0.
}
pub extern "C" fn no_insets(_: Id, _: Sel) -> Rect {
    Rect::default()
}
pub extern "C" fn fitting(object: Id, _: Sel) -> Size {
    if !has_ties(object) {
        return of(object).frame.get().size;
    }
    let mut plan = Plan::new(object);
    plan.go(object);
    for part in [2, 3] {
        plan.solver.add(&[(part, 1.)], 0., Is::Equal, 50);
    }
    plan.finish();
    let whole = |n| libm::ceil(plan.solver.value(n) - 0.01);
    Size { width: whole(2), height: whole(3) }
}

/// Whether constraints have a say in it.
pub fn has_ties(view: Id) -> bool {
    let kept = of(view);
    kept.tied.get() || !kept.ties.borrow().is_empty() || (!kept.apart.get() && children_of(view).into_iter().any(has_ties))
}

/// Each view has four numbers: left and top from those of the first, downwards,
/// and its width and height.
struct Plan {
    solver: Solver,
    first: Id,
    known: BTreeMap<usize, u32>,
    order: Vec<Id>,
    /// What does not have to be: it is said after what has to.
    should: Vec<(Vec<(u32, f64)>, f64, Is, u16)>,
}
impl Plan {
    fn new(first: Id) -> Self {
        let mut solver = Solver::new();
        for part in [0, 1] {
            solver.add(&[(part, 1.)], 0., Is::Equal, MUST);
        }
        for part in [2, 3] {
            solver.add(&[(part, 1.)], 0., Is::More, MUST);
        }
        Self { solver, first, known: [(first as usize, 0)].into(), order: Vec::new(), should: Vec::new() }
    }
    fn say(&mut self, parts: &[(u32, f64)], plus: f64, is: Is, matters: f32) -> bool {
        if matters >= 1000. {
            return self.solver.add(parts, plus, is, MUST);
        }
        if matters > 0. {
            self.should.push((parts.to_vec(), plus, is, matters as u16));
        }
        true
    }
    fn finish(&mut self) {
        for (parts, plus, is, matters) in core::mem::take(&mut self.should) {
            self.solver.add(&parts, plus, is, matters);
        }
    }
    /// The first of a view's numbers.
    fn of(&mut self, one: Id) -> Option<u32> {
        if let Some(&known) = self.known.get(&(one as usize)) {
            return Some(known);
        }
        if !view::inside(one, self.first) {
            return None;
        }
        let parent = of(one).parent.get();
        let outer = self.of(parent)?;
        let n = self.known.len() as u32 * 4;
        self.known.insert(one as usize, n);
        self.order.push(one);
        for part in [2, 3] {
            self.solver.add(&[(n + part, 1.)], 0., Is::More, MUST);
        }
        if let Some((left, top, right, bottom)) = holders::insets(parent, one) {
            self.solver.add(&[(n, 1.), (outer, -1.)], -left, Is::Equal, MUST);
            self.solver.add(&[(n + 1, 1.), (outer + 1, -1.)], -top, Is::Equal, MUST);
            self.solver.add(&[(n + 2, 1.), (outer + 2, -1.)], left + right, Is::Equal, MUST);
            self.solver.add(&[(n + 3, 1.), (outer + 3, -1.)], top + bottom, Is::Equal, MUST);
        } else if !of(one).tied.get() {
            self.free(one, n, outer, parent);
        }
        Some(n)
    }
    /// One that says itself where it is, by what may grow with its parent.
    fn free(&mut self, one: Id, n: u32, outer: u32, parent: Id) {
        let (frame, room, mask) = (of(one).frame.get(), view::bounds_of(parent), of(one).mask.get());
        let top = if flipped(parent) { frame.at.y - room.at.y } else { room.top() - frame.top() };
        // Upwards, what is before it is below.
        let (above, below) = if flipped(parent) { (mask >> 3 & 1, mask >> 5 & 1) } else { (mask >> 5 & 1, mask >> 3 & 1) };
        for (part, at, size, room, before, grows, after) in [
            (0, frame.at.x - room.at.x, frame.size.width, room.size.width, mask & 1, mask >> 1 & 1, mask >> 2 & 1),
            (1, top, frame.size.height, room.size.height, above, mask >> 4 & 1, below),
        ] {
            let after_it = room - at - size;
            if before == 0 || (grows == 0 && after != 0) {
                self.solver.add(&[(n + part, 1.), (outer + part, -1.)], -at, Is::Equal, MUST);
            }
            if grows == 0 {
                self.solver.add(&[(n + part + 2, 1.)], -size, Is::Equal, MUST);
            }
            if (grows != 0 || before != 0) && (after == 0 || grows != 0) && !(grows == 0 && before == 0) {
                self.solver.add(&[(n + part, 1.), (n + part + 2, 1.), (outer + part, -1.), (outer + part + 2, -1.)], after_it, Is::Equal, MUST);
            }
            if grows != 0 && before != 0 {
                self.solver.add(&[(n + part, 1.), (outer + part, -1.)], -at, Is::Equal, MUST);
            }
        }
    }
    fn place(&self) {
        let whole = |n| libm::round(self.solver.value(n));
        for &one in &self.order {
            let (Some(&n), parent) = (self.known.get(&(one as usize)), of(one).parent.get()) else { continue };
            let Some(&outer) = self.known.get(&(parent as usize)) else { continue };
            let edge = |n: u32, size: u32| libm::round(self.solver.value(n) + self.solver.value(size));
            let (left, top) = (whole(n) - whole(outer), whole(n + 1) - whole(outer + 1));
            let size = Size { width: (edge(n, n + 2) - whole(n)).max(0.), height: (edge(n + 1, n + 3) - whole(n + 1)).max(0.) };
            let room = view::bounds_of(parent);
            let y = if flipped(parent) { room.at.y + top } else { room.top() - top - size.height };
            let to = Rect::new(room.at.x + left, y, size.width, size.height);
            if to != of(one).frame.get() {
                send!(one, "setFrame:", to; ());
            }
        }
        for &one in &self.order {
            send!(one, "layout"; ());
        }
    }
    /// What an attribute is: parts of numbers, and a sum with them.
    fn what(&mut self, one: Id, which: i64) -> Option<(Vec<(u32, f64)>, f64)> {
        let n = self.of(one)?;
        Some(match which {
            what::LEFT | what::LEADING => ([(n, 1.)].to_vec(), 0.),
            what::RIGHT | what::TRAILING => ([(n, 1.), (n + 2, 1.)].to_vec(), 0.),
            what::TOP => ([(n + 1, 1.)].to_vec(), 0.),
            what::BOTTOM => ([(n + 1, 1.), (n + 3, 1.)].to_vec(), 0.),
            what::WIDTH => ([(n + 2, 1.)].to_vec(), 0.),
            what::HEIGHT => ([(n + 3, 1.)].to_vec(), 0.),
            what::MIDDLE_X => ([(n, 1.), (n + 2, 0.5)].to_vec(), 0.),
            what::MIDDLE_Y => ([(n + 1, 1.), (n + 3, 0.5)].to_vec(), 0.),
            what::BASELINE | what::FIRST_BASELINE => ([(n + 1, 1.), (n + 3, 1.)].to_vec(), -send!(one, "baselineOffsetFromBottom"; f64)),
            _ => return None,
        })
    }
    fn go(&mut self, one: Id) {
        if one != self.first && !has_ties(one) && holders::insets(of(one).parent.get(), one).is_none() {
            return;
        }
        let Some(n) = self.of(one) else { return };
        let ties = of(one).ties.borrow().clone();
        for tie in ties {
            self.tie(tie);
        }
        if one != self.first && of(one).tied.get() {
            let (size, hug, resist) = (view::wants(one), of(one).hug.get(), of(one).resist.get());
            for (part, size, way) in [(2, size.width, 0), (3, size.height, 1)] {
                if size >= 0. {
                    self.say(&[(n + part, 1.)], -size, Is::Less, hug[way]);
                    self.say(&[(n + part, 1.)], -size, Is::More, resist[way]);
                }
            }
        }
        if !of(one).apart.get() {
            for child in children_of(one) {
                self.go(child);
            }
        }
    }
    fn tie(&mut self, tie: Id) {
        let kept = kept::<Tie>(tie);
        let (a, b) = kept.what.get();
        let Some((mut parts, mut plus)) = self.what(kept.one.get() as Id, a) else { return };
        if kept.other.get() != 0 {
            let Some((others, more)) = self.what(kept.other.get() as Id, b) else { return };
            let by = kept.by.get();
            for (part, factor) in others {
                match parts.iter_mut().find(|known| known.0 == part) {
                    Some(known) => known.1 -= factor * by,
                    None => parts.push((part, -factor * by)),
                }
            }
            plus -= more * by;
        }
        // Down is less for what the program counts, as for us.
        let is = match kept.is.get() {
            0 => Is::Equal,
            n if n > 0 => Is::More,
            _ => Is::Less,
        };
        if !self.say(&parts, plus - kept.plus.get(), is, kept.matters.get()) {
            crate::say(&alloc::format!("a constraint can not be kept to: {}", crate::found::text_of(kept.name.get())));
        }
    }
}

/// Put all views of a window where they go. What size it has to have for that,
/// if it is another than now.
pub fn lay_out(first: Id, least: Size) -> Option<Size> {
    if !has_ties(first) {
        return None;
    }
    let size = of(first).frame.get().size;
    let mut plan = Plan::new(first);
    plan.solver.add(&[(2, 1.)], -least.width, Is::More, MUST);
    plan.solver.add(&[(3, 1.)], -least.height, Is::More, MUST);
    plan.go(first);
    // That the window stays as it is.
    plan.should.push(([(2, 1.)].to_vec(), -size.width, Is::Equal, 500));
    plan.should.push(([(3, 1.)].to_vec(), -size.height, Is::Equal, 500));
    plan.finish();
    let whole = |n| libm::round(plan.solver.value(n));
    let new = Size { width: whole(2), height: whole(3) };
    if new != size {
        return Some(new);
    }
    plan.place();
    None
}
/// Put what is in a view where it goes, whose size is not to change for it.
pub fn settle(first: Id) {
    if !has_ties(first) {
        return;
    }
    let size = of(first).frame.get().size;
    let mut plan = Plan::new(first);
    plan.go(first);
    for (part, size) in [(2, size.width), (3, size.height)] {
        plan.should.push(([(part, 1.)].to_vec(), -size, Is::Equal, 999));
    }
    plan.finish();
    plan.place();
}
