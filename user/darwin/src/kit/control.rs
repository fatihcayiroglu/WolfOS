//! Controls: buttons, sliders, steppers, bars, menus to choose from, colours.

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{
    app, event, event::kind, layout, look, menu, things,
    things::Side,
    view,
    view::{bounds_of, flipped, place_of, redraw},
    window,
};
use crate::{
    found::{Held, alike, list, number, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use wolfos_cocoa::{
    paint::Colour,
    path::Path,
    shape::{Point, Rect, Size},
};

#[derive(Default)]
pub struct Control {
    target: Cell<usize>,
    action: Cell<usize>,
    pub off: Cell<bool>,
    font: Held,
    pub side: Cell<Side>,
    pub form: Held,
    value: Held,
    cell: Held,
    once: Cell<bool>,
    small: Cell<usize>,
}
keeps!(Control);
#[derive(Default)]
struct Cellular(Cell<usize>);
keeps!(Cellular);
#[derive(Default)]
struct Button {
    title: Held,
    other: Held,
    kind: Cell<usize>,
    plain: Cell<bool>,
    unseen: Cell<bool>,
    state: Cell<i64>,
    mixes: Cell<bool>,
    key: Held,
    mask: Cell<usize>,
    held: Cell<bool>,
    image: Held,
}
keeps!(Button);
struct Range {
    least: Cell<f64>,
    most: Cell<f64>,
    now: Cell<f64>,
    step: Cell<f64>,
    marks: Cell<usize>,
    only_marks: Cell<bool>,
    wraps: Cell<bool>,
    /// Which half of a stepper is held.
    held: Cell<Option<bool>>,
    /// A bar that does not know how far it is.
    endless: Cell<bool>,
    moving: Cell<bool>,
    round: Cell<bool>,
}
impl Default for Range {
    fn default() -> Self {
        Self {
            least: Cell::new(0.),
            most: Cell::new(1.),
            now: Cell::new(0.),
            step: Cell::new(1.),
            marks: Cell::new(0),
            only_marks: Cell::new(false),
            wraps: Cell::new(true),
            held: Cell::new(None),
            endless: Cell::new(true),
            moving: Cell::new(false),
            round: Cell::new(false),
        }
    }
}
keeps!(Range);
/// A bar is no control, and so has a place of its own for it.
#[derive(Default)]
struct Bar(Range);
keeps!(Bar);
#[derive(Default)]
struct Choice {
    menu: Held,
    chosen: Cell<Option<usize>>,
    pulls: Cell<bool>,
    list: Cell<usize>,
}
keeps!(Choice);
#[derive(Default)]
struct Well {
    colour: Held,
    on: Cell<bool>,
}
keeps!(Well);
#[derive(Default)]
struct Several {
    all: RefCell<Vec<Id>>,
    chosen: Cell<Option<usize>>,
    /// Who shows them.
    shown: RefCell<Vec<usize>>,
    needs_one: Cell<bool>,
}
keeps!(Several);
#[derive(Default)]
struct Picture(Held);
keeps!(Picture);

pub const CLASSES: &[Own] = &[
    Own { name: "NSControl", parent: "NSView", keeps: keeping::<Control>(), does: does! {
        "target" target; "setTarget:" set_target; "action" action; "setAction:" set_action; "isEnabled" is_on; "setEnabled:" set_on; "font" font; "setFont:" set_font; "alignment" side;
        "setAlignment:" set_side; "formatter" form; "setFormatter:" set_form; "cell" cell; "setCell:" super::ignored; "sendAction:to:" send_action; "performClick:" click;
        "objectValue" value; "setObjectValue:" set_value; "stringValue" text_value; "setStringValue:" set_text_value; "doubleValue" double; "setDoubleValue:" set_double; "floatValue" float;
        "setFloatValue:" set_float; "integerValue" whole; "setIntegerValue:" set_whole; "intValue" int; "setIntValue:" set_int; "takeDoubleValueFrom:" take_double; "takeIntegerValueFrom:" take_whole;
        "takeStringValueFrom:" take_text; "isContinuous" goes_on; "setContinuous:" set_goes_on; "controlSize" small; "setControlSize:" set_small; "sizeToFit" fit; "sizeThatFits:" fits;
        "setLineBreakMode:" super::ignored; "lineBreakMode" no_mode; "setUsesSingleLineMode:" super::ignored; "currentEditor" super::nil; "abortEditing" super::no; "validateEditing" crate::block::nothing;
        "updateCell:" super::ignored; "isHighlighted" super::no; "acceptsFirstMouse:" super::yes; "setRefusesFirstResponder:" super::ignored; "refusesFirstResponder" super::no;
    }, class_does: does! { "cellClass" cell_class; } },
    // What a control's cell is asked for is the control's.
    Own { name: "NSCell", parent: "NSObject", keeps: keeping::<Cellular>(), does: does! { "controlView" cell_control; "forwardingTargetForSelector:" cell_control; "respondsToSelector:" cell_knows; }, class_does: &[] },
    Own { name: "NSButton", parent: "NSControl", keeps: keeping::<Button>(), does: does! {
        "initWithFrame:" button_init; "title" button_title; "setTitle:" button_set_title; "alternateTitle" button_other; "setAlternateTitle:" button_set_other; "setButtonType:" button_set_kind;
        "isBordered" button_bordered; "setBordered:" button_set_bordered; "setBezelStyle:" super::ignored; "bezelStyle" button_style; "isTransparent" button_unseen;
        "setTransparent:" button_set_unseen; "state" button_state; "setState:" button_set_state; "allowsMixedState" button_mixes; "setAllowsMixedState:" button_set_mixes; "setNextState" button_next;
        "objectValue" button_value; "setObjectValue:" button_set_value; "keyEquivalent" button_key; "setKeyEquivalent:" button_set_key; "keyEquivalentModifierMask" button_mask;
        "setKeyEquivalentModifierMask:" button_set_mask; "performKeyEquivalent:" button_key_equivalent; "drawRect:" button_draw; "mouseDown:" button_down; "keyDown:" button_key_down;
        "acceptsFirstResponder" is_on; "performClick:" button_click; "intrinsicContentSize" button_size; "baselineOffsetFromBottom" text_baseline; "image" button_image; "setImage:" button_set_image;
        "setImagePosition:" super::ignored; "highlight:" button_highlight; "isHighlighted" button_is_held; "setShowsBorderOnlyWhileMouseInside:" super::ignored; "setSound:" super::ignored;
    }, class_does: does! {
        "buttonWithTitle:target:action:" button_new; "checkboxWithTitle:target:action:" button_new_check; "radioButtonWithTitle:target:action:" button_new_radio;
    } },
    Own { name: "NSSlider", parent: "NSControl", keeps: keeping::<Range>(), does: does! {
        "initWithFrame:" slider_init; "minValue" least; "setMinValue:" set_least; "maxValue" most; "setMaxValue:" set_most; "objectValue" range_value; "setObjectValue:" range_set_value;
        "isVertical" slider_upright; "numberOfTickMarks" marks; "setNumberOfTickMarks:" set_marks; "allowsTickMarkValuesOnly" only_marks; "setAllowsTickMarkValuesOnly:" set_only_marks;
        "setTickMarkPosition:" super::ignored; "setSliderType:" super::ignored; "altIncrementValue" step; "setAltIncrementValue:" set_step; "drawRect:" slider_draw; "mouseDown:" slider_down;
        "keyDown:" slider_key; "acceptsFirstResponder" is_on; "intrinsicContentSize" slider_size;
    }, class_does: &[] },
    Own { name: "NSStepper", parent: "NSControl", keeps: keeping::<Range>(), does: does! {
        "initWithFrame:" stepper_init; "minValue" least; "setMinValue:" set_least; "maxValue" most; "setMaxValue:" set_most; "increment" step; "setIncrement:" set_step;
        "valueWraps" wraps; "setValueWraps:" set_wraps; "autorepeat" super::yes; "setAutorepeat:" super::ignored; "objectValue" range_value; "setObjectValue:" range_set_value;
        "drawRect:" stepper_draw; "mouseDown:" stepper_down; "intrinsicContentSize" stepper_size;
    }, class_does: &[] },
    Own { name: "NSProgressIndicator", parent: "NSView", keeps: keeping::<Bar>(), does: does! {
        "initWithFrame:" bar_init; "minValue" least; "setMinValue:" set_least; "maxValue" most; "setMaxValue:" set_most; "doubleValue" bar_now; "setDoubleValue:" bar_set; "incrementBy:" bar_more;
        "isIndeterminate" bar_endless; "setIndeterminate:" bar_set_endless; "startAnimation:" bar_start; "stopAnimation:" bar_stop; "style" bar_style; "setStyle:" bar_set_style;
        "setControlSize:" super::ignored; "controlSize" bar_style_none; "setBezeled:" super::ignored; "isBezeled" super::yes; "setDisplayedWhenStopped:" super::ignored; "setUsesThreadedAnimation:" super::ignored;
        "drawRect:" bar_draw; "intrinsicContentSize" bar_size; "sizeToFit" crate::block::nothing;
    }, class_does: &[] },
    Own { name: "NSPopUpButton", parent: "NSButton", keeps: keeping::<Choice>(), does: does! {
        "initWithFrame:pullsDown:" choice_init_pulls; "initWithFrame:" choice_init; "pullsDown" choice_pulls; "setPullsDown:" choice_set_pulls; "menu" choice_menu; "setMenu:" choice_set_menu;
        "addItemWithTitle:" choice_add; "addItemsWithTitles:" choice_add_all; "insertItemWithTitle:atIndex:" choice_insert; "removeItemAtIndex:" choice_remove; "removeItemWithTitle:" choice_remove_title;
        "removeAllItems" choice_remove_all; "itemArray" choice_items; "numberOfItems" choice_count; "itemAtIndex:" choice_at; "itemTitleAtIndex:" choice_title_at; "itemTitles" choice_titles;
        "itemWithTitle:" choice_with_title; "lastItem" choice_last; "indexOfItemWithTitle:" choice_place_of; "indexOfItemWithTag:" choice_place_of_tag; "indexOfItem:" choice_place;
        "indexOfSelectedItem" choice_chosen; "selectedItem" choice_item; "titleOfSelectedItem" choice_title; "selectItemAtIndex:" choice_choose; "selectItem:" choice_choose_item;
        "selectItemWithTitle:" choice_choose_title; "selectItemWithTag:" choice_choose_tag; "selectedTag" choice_tag; "objectValue" choice_value; "setObjectValue:" choice_set_value;
        "title" choice_title; "setTitle:" choice_add_first; "synchronizeTitleAndSelectedItem" crate::block::nothing; "setAutoenablesItems:" super::ignored; "setPreferredEdge:" super::ignored;
        "setArrowPosition:" super::ignored; "drawRect:" choice_draw; "mouseDown:" choice_down; "keyDown:" choice_key; "performClick:" choice_down; "intrinsicContentSize" choice_size;
        "bind:toObject:withKeyPath:options:" choice_bind; "unbind:" choice_unbind; "dealloc" choice_end;
    }, class_does: &[] },
    Own { name: "NSColorWell", parent: "NSControl", keeps: keeping::<Well>(), does: does! {
        "initWithFrame:" well_init; "color" well_colour; "setColor:" well_set; "isActive" well_is_on; "activate:" well_on; "deactivate" well_off; "isBordered" super::yes; "setBordered:" super::ignored;
        "drawRect:" well_draw; "mouseDown:" well_down; "keyDown:" well_key; "acceptsFirstResponder" is_on; "changeColor:" well_change; "takeColorFrom:" well_take; "dealloc" well_end;
    }, class_does: &[] },
    Own { name: "NSImageView", parent: "NSControl", keeps: keeping::<Picture>(), does: does! {
        "image" picture; "setImage:" set_picture; "drawRect:" picture_draw; "intrinsicContentSize" picture_size; "setImageScaling:" super::ignored; "setImageAlignment:" super::ignored;
        "setImageFrameStyle:" super::ignored; "setEditable:" super::ignored; "setAnimates:" super::ignored; "animates" super::no;
    }, class_does: does! { "imageViewWithImage:" picture_new; } },
    Own { name: "NSArrayController", parent: "NSObject", keeps: keeping::<Several>(), does: does! {
        "initWithContent:" several_init; "content" several_all; "setContent:" several_set; "arrangedObjects" several_all; "addObject:" several_add; "addObjects:" several_add_all;
        "insertObject:atArrangedObjectIndex:" several_insert; "removeObject:" several_remove; "removeObjectAtArrangedObjectIndex:" several_remove_at; "selectionIndex" several_chosen;
        "setSelectionIndex:" several_choose; "selectedObjects" several_chosen_all; "setAvoidsEmptySelection:" several_set_needs; "avoidsEmptySelection" several_needs;
        "setSelectsInsertedObjects:" super::ignored; "setAutomaticallyRearrangesObjects:" super::ignored; "setObjectClass:" super::ignored; "setEditable:" super::ignored; "rearrangeObjects" several_tell;
        "dealloc" several_end;
    }, class_does: &[] },
];

pub extern "C" fn ignored_number(_: Id, _: Sel, _: f64) {}
extern "C" fn no_mode(_: Id, _: Sel) -> usize {
    0
}

pub fn of(control: Id) -> &'static Control {
    kept::<Control>(control)
}
extern "C" fn target(object: Id, _: Sel) -> Id {
    of(object).target.get() as Id
}
extern "C" fn set_target(object: Id, _: Sel, new: Id) {
    of(object).target.set(new as usize);
}
extern "C" fn action(object: Id, _: Sel) -> Sel {
    of(object).action.get() as Sel
}
extern "C" fn set_action(object: Id, _: Sel, new: Sel) {
    of(object).action.set(new as usize);
}
pub extern "C" fn is_on(object: Id, _: Sel) -> bool {
    !of(object).off.get()
}
extern "C" fn set_on(object: Id, _: Sel, on: bool) {
    of(object).off.set(!on);
    redraw(object);
}
pub extern "C" fn font(object: Id, _: Sel) -> Id {
    let font = of(object).font.get();
    if font.is_null() { things::new_font(if of(object).small.get() == 0 { 13. } else { 11. }, false, false, false) } else { font }
}
pub fn font_of(control: Id) -> Id {
    font(control, core::ptr::null())
}
extern "C" fn set_font(object: Id, _: Sel, new: Id) {
    of(object).font.set(new);
    layout::needs(object);
    redraw(object);
}
extern "C" fn side(object: Id, _: Sel) -> usize {
    of(object).side.get().number()
}
extern "C" fn set_side(object: Id, _: Sel, side: usize) {
    of(object).side.set(Side::of(side));
    redraw(object);
}
extern "C" fn form(object: Id, _: Sel) -> Id {
    of(object).form.get()
}
extern "C" fn set_form(object: Id, _: Sel, new: Id) {
    of(object).form.set(new);
}
extern "C" fn small(object: Id, _: Sel) -> usize {
    of(object).small.get()
}
extern "C" fn set_small(object: Id, _: Sel, small: usize) {
    of(object).small.set(small);
    layout::needs(object);
}
extern "C" fn goes_on(object: Id, _: Sel) -> bool {
    !of(object).once.get()
}
extern "C" fn set_goes_on(object: Id, _: Sel, on: bool) {
    of(object).once.set(!on);
}
extern "C" fn cell(object: Id, _: Sel) -> Id {
    let kept = of(object);
    if kept.cell.get().is_null() {
        kept.cell.set(cell_for(object));
    }
    kept.cell.get()
}
/// A cell of which everything is asked of `object`.
pub fn cell_for(object: Id) -> Id {
    let new = objc::create(objc::class("NSCell"), 0);
    kept::<Cellular>(new).0.set(object as usize);
    objc::autorelease(new)
}
extern "C" fn cell_control(object: Id, _: Sel) -> Id {
    kept::<Cellular>(object).0.get() as Id
}
extern "C" fn cell_knows(object: Id, _: Sel, name: Sel) -> bool {
    objc::responds(object, name) || objc::responds(kept::<Cellular>(object).0.get() as Id, name)
}
extern "C" fn cell_class(_: Id, _: Sel) -> Id {
    objc::class("NSCell").cast()
}
extern "C" fn send_action(object: Id, _: Sel, name: Sel, to: Id) -> bool {
    send!(app::shared(), "sendAction:to:from:", name, to, object; bool)
}
pub fn act(control: Id) {
    let kept = of(control);
    if kept.action.get() != 0 {
        send!(control, "sendAction:to:", kept.action.get() as Sel, kept.target.get() as Id; bool);
    }
}
extern "C" fn click(object: Id, _: Sel, _: Id) {
    if !of(object).off.get() {
        act(object);
    }
}
extern "C" fn fit(object: Id, _: Sel) {
    let (wants, now) = (view::wants(object), view::of(object).frame.get().size);
    let to = Size { width: if wants.width >= 0. { wants.width } else { now.width }, height: if wants.height >= 0. { wants.height } else { now.height } };
    send!(object, "setFrameSize:", to; ());
}
extern "C" fn fits(object: Id, _: Sel, _: Size) -> Size {
    view::wants(object)
}

// Values: one of them has all the others.

extern "C" fn value(object: Id, _: Sel) -> Id {
    of(object).value.get()
}
extern "C" fn set_value(object: Id, _: Sel, new: Id) {
    of(object).value.set(new);
    redraw(object);
}
/// A value as a text, as its formatter has it.
pub fn written(control: Id, value: Id) -> Vec<u16> {
    let form = of(control).form.get();
    if value.is_null() {
        return Vec::new();
    }
    if !form.is_null() {
        let said = send!(form, "stringForObjectValue:", value);
        if !said.is_null() {
            return text::units(said);
        }
    }
    if objc::is_kind(value, objc::class("NSString")) { text::units(value) } else { text::units(send!(value, "description")) }
}
extern "C" fn text_value(object: Id, _: Sel) -> Id {
    text::from_units(written(object, send!(object, "objectValue")))
}
extern "C" fn set_text_value(object: Id, _: Sel, new: Id) {
    let new = if new.is_null() { text::make("") } else { objc::autorelease(send!(new, "copy")) };
    send!(object, "setObjectValue:", new; ());
}
extern "C" fn double(object: Id, _: Sel) -> f64 {
    send!(send!(object, "objectValue"), "doubleValue"; f64)
}
extern "C" fn float(object: Id, name: Sel) -> f32 {
    double(object, name) as f32
}
extern "C" fn whole(object: Id, _: Sel) -> i64 {
    send!(send!(object, "objectValue"), "integerValue"; i64)
}
extern "C" fn int(object: Id, name: Sel) -> i32 {
    whole(object, name) as i32
}
extern "C" fn set_double(object: Id, _: Sel, new: f64) {
    send!(object, "setObjectValue:", number::real(new); ());
}
extern "C" fn set_float(object: Id, name: Sel, new: f32) {
    set_double(object, name, new.into());
}
extern "C" fn set_whole(object: Id, _: Sel, new: i64) {
    send!(object, "setObjectValue:", number::whole(new); ());
}
extern "C" fn set_int(object: Id, name: Sel, new: i32) {
    set_whole(object, name, new.into());
}
extern "C" fn take_double(object: Id, _: Sel, from: Id) {
    send!(object, "setDoubleValue:", send!(from, "doubleValue"; f64); ());
}
extern "C" fn take_whole(object: Id, _: Sel, from: Id) {
    send!(object, "setIntegerValue:", send!(from, "integerValue"; i64); ());
}
extern "C" fn take_text(object: Id, _: Sel, from: Id) {
    send!(object, "setStringValue:", send!(from, "stringValue"); ());
}

/// Whether what is typed goes to it now.
pub fn has_keys(view: Id) -> bool {
    let window = view::of(view).window.get();
    !window.is_null() && app::state().key == window && window::first_of(window) == view
}
/// Draw into a view, in its places.
pub fn paint(what: impl FnOnce(&graph::Context)) {
    things::with_context(|context| what(graph::of(context)));
}
pub fn ring(view: Id, place: Rect, by: f64) {
    if has_keys(view) {
        paint(|to| to.frame(place, by, 2., Colour::of(look::ACCENT)));
    }
}
extern "C" fn text_baseline(object: Id, _: Sel) -> f64 {
    let height = view::of(object).frame.get().size.height.max(0.);
    let height = if height == 0. { view::wants(object).height } else { height };
    let (up, down) = things::height_of(font_of(object));
    height - libm::floor((height - up - down) / 2.) - up
}

// Buttons.

const CHECK: usize = 3;
const RADIO: usize = 4;

fn button(object: Id) -> &'static Button {
    kept::<Button>(object)
}
extern "C" fn button_init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    view::of(object).hug.set([250., 750.]);
    let kept = button(object);
    kept.title.set(text::make("Button"));
    kept.key.set(text::make(""));
    kept.kind.set(7);
    of(object).side.set(Side::Middle);
    object
}
pub fn button_with(title: Id, target: Id, action: Sel, kind: usize) -> Id {
    let new = objc::autorelease(objc::new("NSButton"));
    button_set_title(new, core::ptr::null(), title);
    button(new).kind.set(kind);
    button(new).plain.set(kind == CHECK || kind == RADIO);
    of(new).target.set(target as usize);
    of(new).action.set(action as usize);
    fit(new, core::ptr::null());
    new
}
extern "C" fn button_new(_: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    button_with(title, target, action, 7)
}
extern "C" fn button_new_check(_: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    button_with(title, target, action, CHECK)
}
extern "C" fn button_new_radio(_: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    button_with(title, target, action, RADIO)
}
extern "C" fn button_title(object: Id, _: Sel) -> Id {
    button(object).title.get()
}
extern "C" fn button_set_title(object: Id, _: Sel, title: Id) {
    button(object).title.set_copy(title);
    layout::needs(object);
    redraw(object);
}
extern "C" fn button_other(object: Id, _: Sel) -> Id {
    button(object).other.get()
}
extern "C" fn button_set_other(object: Id, _: Sel, title: Id) {
    button(object).other.set_copy(title);
}
extern "C" fn button_set_kind(object: Id, _: Sel, kind: usize) {
    button(object).kind.set(kind);
    layout::needs(object);
    redraw(object);
}
extern "C" fn button_bordered(object: Id, _: Sel) -> bool {
    !button(object).plain.get()
}
extern "C" fn button_set_bordered(object: Id, _: Sel, on: bool) {
    button(object).plain.set(!on);
    redraw(object);
}
extern "C" fn button_style(_: Id, _: Sel) -> usize {
    1
}
extern "C" fn button_unseen(object: Id, _: Sel) -> bool {
    button(object).unseen.get()
}
extern "C" fn button_set_unseen(object: Id, _: Sel, on: bool) {
    button(object).unseen.set(on);
    redraw(object);
}
extern "C" fn button_state(object: Id, _: Sel) -> i64 {
    button(object).state.get()
}
extern "C" fn button_set_state(object: Id, _: Sel, state: i64) {
    let state = if state < 0 && !button(object).mixes.get() { 1 } else { state.clamp(-1, 1) };
    button(object).state.set(state);
    if state == 1 {
        alone(object);
    }
    redraw(object);
}
/// Of those that belong together only one is chosen: they are in one view, and
/// say the same.
fn alone(object: Id) {
    let parent = view::of(object).parent.get();
    if button(object).kind.get() != RADIO || parent.is_null() {
        return;
    }
    let action = of(object).action.get();
    for other in view::children_of(parent) {
        if other != object && objc::is_kind(other, objc::class("NSButton")) && button(other).kind.get() == RADIO && of(other).action.get() == action && action != 0 {
            button(other).state.set(0);
            redraw(other);
        }
    }
}
extern "C" fn button_mixes(object: Id, _: Sel) -> bool {
    button(object).mixes.get()
}
extern "C" fn button_set_mixes(object: Id, _: Sel, on: bool) {
    button(object).mixes.set(on);
}
extern "C" fn button_next(object: Id, name: Sel) {
    let kept = button(object);
    let next = match (kept.kind.get(), kept.state.get()) {
        (RADIO, _) => 1,
        (1 | 2 | CHECK | 6, 0) => 1,
        (1 | 2 | CHECK | 6, 1) => if kept.mixes.get() { -1 } else { 0 },
        _ => 0,
    };
    button_set_state(object, name, next);
}
extern "C" fn button_value(object: Id, _: Sel) -> Id {
    number::whole(button(object).state.get())
}
extern "C" fn button_set_value(object: Id, name: Sel, value: Id) {
    button_set_state(object, name, send!(value, "integerValue"; i64));
}
extern "C" fn button_key(object: Id, _: Sel) -> Id {
    button(object).key.get()
}
extern "C" fn button_set_key(object: Id, _: Sel, key: Id) {
    button(object).key.set_copy(key);
    redraw(object);
}
extern "C" fn button_mask(object: Id, _: Sel) -> usize {
    button(object).mask.get()
}
extern "C" fn button_set_mask(object: Id, _: Sel, mask: usize) {
    button(object).mask.set(mask);
}
extern "C" fn button_key_equivalent(object: Id, _: Sel, event: Id) -> bool {
    let kept = button(object);
    let meant = menu::is_key(&text::shown(kept.key.get()), kept.mask.get(), event) && !of(object).off.get();
    if meant {
        send!(object, "performClick:", object; ());
    }
    meant
}
extern "C" fn button_image(object: Id, _: Sel) -> Id {
    button(object).image.get()
}
extern "C" fn button_set_image(object: Id, _: Sel, image: Id) {
    button(object).image.set(image);
    layout::needs(object);
    redraw(object);
}
extern "C" fn button_highlight(object: Id, _: Sel, on: bool) {
    button(object).held.set(on);
    redraw(object);
}
extern "C" fn button_is_held(object: Id, _: Sel) -> bool {
    button(object).held.get()
}
extern "C" fn button_click(object: Id, _: Sel, _: Id) {
    if !of(object).off.get() {
        send!(object, "setNextState"; ());
        act(object);
    }
}
extern "C" fn button_down(object: Id, _: Sel, _: Id) {
    if of(object).off.get() {
        return;
    }
    objc::retain(object);
    let held = &button(object).held;
    held.set(true);
    redraw(object);
    let mut inside = true;
    app::follow(|event, _| {
        if event.is_null() {
            return;
        }
        inside = bounds_of(object).has(place_of(object, event));
        if held.replace(inside) != inside {
            redraw(object);
        }
    });
    held.set(false);
    redraw(object);
    if inside && !view::of(object).window.get().is_null() {
        button_click(object, sel!("performClick:"), object);
    }
    objc::autorelease(object);
}
extern "C" fn button_key_down(object: Id, name: Sel, event: Id) {
    match event::units(event).first() {
        Some(0x20) => send!(object, "performClick:", object; ()),
        _ => view::pass(object, name, event),
    }
}
fn is_mark(object: Id) -> bool {
    matches!(button(object).kind.get(), CHECK | RADIO)
}
extern "C" fn button_size(object: Id, _: Sel) -> Size {
    let font = font_of(object);
    let (up, down) = things::height_of(font);
    let wide = libm::ceil(things::width_of(&text::units(button(object).title.get()), font));
    let image = button(object).image.get();
    if !image.is_null() {
        let size = send!(image, "size"; Size);
        return Size { width: size.width + wide + 12., height: size.height.max(up + down) + 8. };
    }
    if is_mark(object) { Size { width: wide + 24., height: (up + down).max(18.) } } else { Size { width: wide + 30., height: up + down + 10. } }
}
/// The box of a button that is like all others here.
pub fn face(place: Rect, held: bool, accent: bool, off: bool) {
    let fill = match (accent && !off, held) {
        (true, false) => Colour::of(look::ACCENT),
        (true, true) => Colour::of(look::ACCENT).mixed(&Colour::of(0), 0.2),
        (false, true) => Colour::of(look::HELD),
        (false, false) => Colour::of(look::FACE),
    };
    paint(|to| {
        to.fill_round(place, 6., fill);
        if !accent || off {
            to.frame(place, 6., 1., Colour::of(look::EDGE));
        }
    });
}
extern "C" fn button_draw(object: Id, _: Sel, _: Rect) {
    let kept = button(object);
    if kept.unseen.get() {
        return;
    }
    let (place, off, up) = (bounds_of(object), of(object).off.get(), flipped(object));
    let title = text::units(if kept.state.get() == 1 && !kept.other.get().is_null() { kept.other.get() } else { kept.title.get() });
    let (font, ink) = (font_of(object), view::ink(!off));
    if is_mark(object) {
        let size = 15.;
        let mark = Rect::new(place.at.x + 1., place.at.y + libm::floor((place.size.height - size) / 2.), size, size);
        let by = if kept.kind.get() == RADIO { size / 2. } else { 4. };
        let on = kept.state.get() != 0;
        paint(|to| {
            let fill = match (on, off, kept.held.get()) {
                (true, false, _) => look::ACCENT,
                (true, true, _) => look::OFF,
                (false, _, true) => look::HELD,
                _ => look::PAPER,
            };
            to.fill_round(mark, by, Colour::of(fill));
            if !on {
                to.frame(mark, by, 1., Colour::of(look::EDGE));
                return;
            }
            let white = Colour::of(look::PAPER);
            if kept.kind.get() == RADIO {
                to.fill_round(mark.within(5., 5.), 2.5, white);
                return;
            }
            let (x, y, down) = (mark.at.x, mark.at.y + size / 2., if up { 1. } else { -1. });
            if kept.state.get() < 0 {
                to.line((x + 4., y), (x + 11., y), 1.8, white);
            } else {
                to.line((x + 3.5, y), (x + 6.5, y + 3. * down), 1.8, white);
                to.line((x + 6.5, y + 3. * down), (x + 11.5, y - 3.5 * down), 1.8, white);
            }
        });
        ring(object, mark.within(-2., -2.), by + 2.);
        let room = Rect::new(place.at.x + 22., place.at.y, place.size.width - 22., place.size.height);
        things::draw_in(&title, font, room, Side::Left, up, ink);
        return;
    }
    let accent = text::units(kept.key.get()) == [13];
    let held = kept.held.get() || (matches!(kept.kind.get(), 1 | 2 | 6) && kept.state.get() != 0);
    if !kept.plain.get() {
        face(place.within(1., 1.), held, accent, off);
        ring(object, place, 7.);
    }
    let image = kept.image.get();
    if !image.is_null() {
        let size = send!(image, "size"; Size);
        let to = Rect::new(place.at.x + libm::floor((place.size.width - size.width) / 2.), place.at.y + libm::floor((place.size.height - size.height) / 2.), size.width, size.height);
        things::image_draw(image, core::ptr::null(), to);
        return;
    }
    things::draw_in(&title, font, place.within(6., 0.), of(object).side.get(), up, if accent && !off && !kept.plain.get() { Colour::of(look::PAPER) } else { ink });
}

// What has a least and a most.

fn range(object: Id) -> &'static Range {
    if objc::is_kind(object, objc::class("NSProgressIndicator")) { &kept::<Bar>(object).0 } else { kept::<Range>(object) }
}
extern "C" fn least(object: Id, _: Sel) -> f64 {
    range(object).least.get()
}
extern "C" fn set_least(object: Id, _: Sel, new: f64) {
    range(object).least.set(new);
    put(object, range(object).now.get());
}
extern "C" fn most(object: Id, _: Sel) -> f64 {
    range(object).most.get()
}
extern "C" fn set_most(object: Id, _: Sel, new: f64) {
    range(object).most.set(new);
    put(object, range(object).now.get());
}
extern "C" fn step(object: Id, _: Sel) -> f64 {
    range(object).step.get()
}
extern "C" fn set_step(object: Id, _: Sel, new: f64) {
    range(object).step.set(new);
}
extern "C" fn wraps(object: Id, _: Sel) -> bool {
    range(object).wraps.get()
}
extern "C" fn set_wraps(object: Id, _: Sel, on: bool) {
    range(object).wraps.set(on);
}
extern "C" fn marks(object: Id, _: Sel) -> usize {
    range(object).marks.get()
}
extern "C" fn set_marks(object: Id, _: Sel, count: usize) {
    range(object).marks.set(count);
    redraw(object);
}
extern "C" fn only_marks(object: Id, _: Sel) -> bool {
    range(object).only_marks.get()
}
extern "C" fn set_only_marks(object: Id, _: Sel, on: bool) {
    range(object).only_marks.set(on);
}
fn put(object: Id, new: f64) {
    let kept = range(object);
    let (least, most) = (kept.least.get(), kept.most.get());
    let mut new = if new.is_nan() { least } else { new.min(most).max(least) };
    if kept.only_marks.get() && kept.marks.get() > 1 && most > least {
        let each = (most - least) / (kept.marks.get() - 1) as f64;
        new = least + libm::round((new - least) / each) * each;
    }
    if kept.now.replace(new) != new {
        redraw(object);
    }
}
extern "C" fn range_value(object: Id, _: Sel) -> Id {
    number::real(range(object).now.get())
}
extern "C" fn range_set_value(object: Id, _: Sel, value: Id) {
    put(object, send!(value, "doubleValue"; f64));
}
/// How far it is, from 0 to 1.
fn share(object: Id) -> f64 {
    let kept = range(object);
    let all = kept.most.get() - kept.least.get();
    if all > 0. { ((kept.now.get() - kept.least.get()) / all).clamp(0., 1.) } else { 0. }
}

const KNOB: f64 = 16.;
extern "C" fn slider_init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    view::of(object).hug.set([250., 750.]);
    object
}
extern "C" fn slider_upright(object: Id, _: Sel) -> bool {
    let size = view::of(object).frame.get().size;
    size.height > size.width
}
extern "C" fn slider_size(object: Id, name: Sel) -> Size {
    if slider_upright(object, name) { Size { width: 22., height: -1. } } else { Size { width: -1., height: 22. } }
}
extern "C" fn slider_draw(object: Id, name: Sel, _: Rect) {
    let (place, share, off) = (bounds_of(object), share(object), of(object).off.get());
    let upright = slider_upright(object, name);
    let length = if upright { place.size.height } else { place.size.width } - KNOB;
    let at = libm::round(KNOB / 2. + length * share);
    let middle = place.at.x + if upright { place.size.width / 2. } else { 0. };
    let down = upright && flipped(object);
    let along = |from: f64, to: f64| {
        if upright {
            let (from, to) = if down { (place.size.height - to, place.size.height - from) } else { (from, to) };
            Rect::new(middle - 2., place.at.y + from, 4., to - from)
        } else {
            Rect::new(place.at.x + from, place.at.y + place.size.height / 2. - 2., to - from, 4.)
        }
    };
    paint(|to| {
        to.fill_round(along(KNOB / 2., KNOB / 2. + length), 2., Colour::of(look::EDGE));
        for n in 0..range(object).marks.get() {
            let at = libm::round(KNOB / 2. + length * n as f64 / (range(object).marks.get() - 1).max(1) as f64);
            to.fill_rect(along(at - 0.5, at + 0.5).within(if upright { -3. } else { 0. }, if upright { 0. } else { -3. }), Colour::of(look::OFF));
        }
        let accent = Colour::of(if off { look::OFF } else { look::ACCENT });
        to.fill_round(along(KNOB / 2., at), 2., accent);
        let spot = along(at, at);
        let knob = Rect::new(spot.at.x + spot.size.width / 2. - KNOB / 2., spot.at.y + spot.size.height / 2. - KNOB / 2., KNOB, KNOB);
        to.fill_round(knob, KNOB / 2., Colour::of(look::FACE));
        to.frame(knob, KNOB / 2., if has_keys(object) { 2.5 } else { 1.5 }, accent);
    });
}
extern "C" fn slider_down(object: Id, name: Sel, event: Id) {
    if of(object).off.get() {
        return;
    }
    objc::retain(object);
    let (upright, down) = (slider_upright(object, name), flipped(object));
    let go = |event: Id| {
        let (at, place) = (place_of(object, event), bounds_of(object));
        let (at, length) = if upright { (if down { place.top() - at.y } else { at.y - place.at.y }, place.size.height) } else { (at.x - place.at.x, place.size.width) };
        let share = ((at - KNOB / 2.) / (length - KNOB).max(1.)).clamp(0., 1.);
        let kept = range(object);
        let before = kept.now.get();
        put(object, kept.least.get() + share * (kept.most.get() - kept.least.get()));
        kept.now.get() != before
    };
    let once = of(object).once.get();
    if go(event) && !once {
        act(object);
    }
    app::follow(|event, done| {
        if !event.is_null() && ((go(event) && !once) || (done && once)) {
            act(object);
        }
    });
    objc::autorelease(object);
}
extern "C" fn slider_key(object: Id, name: Sel, event: Id) {
    let kept = range(object);
    let all = kept.most.get() - kept.least.get();
    let step = if kept.marks.get() > 1 { all / (kept.marks.get() - 1) as f64 } else if all <= 2. { all / 20. } else { (all / 20.).max(1.) };
    let to = match event::units(event).first() {
        Some(0xf702 | 0xf701) => kept.now.get() - step,
        Some(0xf703 | 0xf700) => kept.now.get() + step,
        Some(0xf729) => kept.least.get(),
        Some(0xf72b) => kept.most.get(),
        _ => return view::pass(object, name, event),
    };
    let before = kept.now.get();
    put(object, to);
    if kept.now.get() != before {
        act(object);
    }
}

extern "C" fn stepper_init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    view::of(object).hug.set([750., 750.]);
    range(object).most.set(59.);
    object
}
extern "C" fn stepper_size(_: Id, _: Sel) -> Size {
    Size { width: 19., height: 26. }
}
/// The upper half, and the lower one.
fn halves(object: Id) -> [Rect; 2] {
    let place = bounds_of(object).within(1., 1.);
    let half = libm::floor(place.size.height / 2.);
    let low = Rect::new(place.at.x, place.at.y, place.size.width, half);
    let high = Rect::new(place.at.x, place.at.y + half, place.size.width, place.size.height - half);
    if flipped(object) { [low, high] } else { [high, low] }
}
extern "C" fn stepper_draw(object: Id, _: Sel, _: Rect) {
    let (off, halves, down) = (of(object).off.get(), halves(object), flipped(object));
    face(bounds_of(object).within(1., 1.), false, false, off);
    paint(|to| {
        for (n, half) in halves.into_iter().enumerate() {
            if range(object).held.get() == Some(n == 0) {
                to.fill_round(half.within(1., 1.), 4., Colour::of(look::HELD));
            }
            let (x, y) = (half.at.x + half.size.width / 2., half.at.y + half.size.height / 2.);
            let up = if (n == 0) == down { -1.5 } else { 1.5 };
            let ink = view::ink(!off);
            to.line((x - 3., y - up), (x, y + up), 1.5, ink);
            to.line((x, y + up), (x + 3., y - up), 1.5, ink);
        }
    });
}
fn go_step(object: Id, up: bool) {
    let kept = range(object);
    let (least, most) = (kept.least.get(), kept.most.get());
    let mut to = kept.now.get() + if up { kept.step.get() } else { -kept.step.get() };
    if kept.wraps.get() {
        if to > most {
            to = least;
        } else if to < least {
            to = most;
        }
    }
    put(object, to);
    act(object);
}
extern "C" fn stepper_down(object: Id, _: Sel, event: Id) {
    if of(object).off.get() {
        return;
    }
    objc::retain(object);
    let up = halves(object)[0].has(place_of(object, event));
    range(object).held.set(Some(up));
    redraw(object);
    go_step(object, up);
    let mut next = app::uptime() + 0.5;
    app::follow(|event, _| {
        if event.is_null() && app::uptime() >= next {
            next = app::uptime() + 0.05;
            go_step(object, up);
        }
    });
    range(object).held.set(None);
    redraw(object);
    objc::autorelease(object);
}

// How far something is.

extern "C" fn bar_init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    view::of(object).hug.set([250., 750.]);
    range(object).most.set(100.);
    object
}
extern "C" fn bar_now(object: Id, _: Sel) -> f64 {
    range(object).now.get()
}
extern "C" fn bar_set(object: Id, _: Sel, new: f64) {
    put(object, new);
}
extern "C" fn bar_more(object: Id, _: Sel, by: f64) {
    put(object, range(object).now.get() + by);
}
extern "C" fn bar_endless(object: Id, _: Sel) -> bool {
    range(object).endless.get()
}
extern "C" fn bar_set_endless(object: Id, _: Sel, on: bool) {
    range(object).endless.set(on);
    redraw(object);
}
extern "C" fn bar_start(object: Id, _: Sel, _: Id) {
    range(object).moving.set(true);
    app::moves(object, true);
}
extern "C" fn bar_stop(object: Id, _: Sel, _: Id) {
    range(object).moving.set(false);
    app::moves(object, false);
}
extern "C" fn bar_style(object: Id, _: Sel) -> usize {
    range(object).round.get().into()
}
extern "C" fn bar_style_none(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn bar_set_style(object: Id, _: Sel, style: usize) {
    range(object).round.set(style == 1);
    layout::needs(object);
}
extern "C" fn bar_size(object: Id, _: Sel) -> Size {
    if range(object).round.get() { Size { width: 32., height: 32. } } else { Size { width: -1., height: 12. } }
}
extern "C" fn bar_draw(object: Id, _: Sel, _: Rect) {
    let (kept, place) = (range(object), bounds_of(object));
    let turn = libm::fmod(app::uptime(), 1.5) / 1.5;
    if kept.round.get() {
        let (middle, radius) = (Point { x: place.at.x + place.size.width / 2., y: place.at.y + place.size.height / 2. }, place.size.width.min(place.size.height) / 2. - 3.);
        let from = if kept.endless.get() { turn * 6.283 } else { 1.571 };
        let much = if kept.endless.get() { 1.6 } else { share(object) * 6.283 };
        for (much, colour) in [(6.283, look::EDGE), (much, look::ACCENT)] {
            let mut path = Path::default();
            path.arc(middle, radius, from, from - much, true);
            paint(|to| to.stroke(&path, Colour::of(colour), &wolfos_cocoa::path::Stroke { width: 3., ..Default::default() }));
        }
        return;
    }
    let bar = Rect::new(place.at.x, place.at.y + libm::floor((place.size.height - 8.) / 2.), place.size.width, 8.);
    paint(|to| {
        to.fill_round(bar, 4., Colour::of(look::HELD));
        let on = Colour::of(look::ACCENT);
        if kept.endless.get() {
            if kept.moving.get() {
                let part = bar.size.width / 3.;
                let from = turn * (bar.size.width + part) - part;
                to.fill_round(Rect::new(bar.at.x + from, bar.at.y, part, 8.).common(&bar), 4., on);
            }
        } else if share(object) > 0. {
            to.fill_round(Rect::new(bar.at.x, bar.at.y, (bar.size.width * share(object)).max(8.), 8.), 4., on);
        }
    });
}

// One of several, from a menu.

fn choice(object: Id) -> &'static Choice {
    let kept = kept::<Choice>(object);
    if kept.menu.get().is_null() {
        kept.menu.set(objc::autorelease(objc::new("NSMenu")));
    }
    kept
}
fn choices(object: Id) -> Vec<Id> {
    menu::items_of(choice(object).menu.get())
}
extern "C" fn choice_init(object: Id, name: Sel, frame: Rect) -> Id {
    button_init(object, name, frame)
}
extern "C" fn choice_init_pulls(object: Id, _: Sel, frame: Rect, pulls: bool) -> Id {
    let object = send!(object, "initWithFrame:", frame);
    choice(object).pulls.set(pulls);
    object
}
extern "C" fn choice_end(object: Id, name: Sel) {
    choice_unbind(object, name, null_mut());
    view::end(object, name);
}
extern "C" fn choice_pulls(object: Id, _: Sel) -> bool {
    choice(object).pulls.get()
}
extern "C" fn choice_set_pulls(object: Id, _: Sel, on: bool) {
    choice(object).pulls.set(on);
}
extern "C" fn choice_menu(object: Id, _: Sel) -> Id {
    choice(object).menu.get()
}
extern "C" fn choice_set_menu(object: Id, _: Sel, menu: Id) {
    choice(object).menu.set(menu);
    choice(object).chosen.set(None);
    choices_changed(object);
}
/// As long as there is something, something is chosen.
fn choices_changed(object: Id) {
    let count = choices(object).len();
    let kept = choice(object);
    kept.chosen.set(if count == 0 { None } else { Some(kept.chosen.get().unwrap_or(0).min(count - 1)) });
    layout::needs(object);
    redraw(object);
}
extern "C" fn choice_insert(object: Id, name: Sel, title: Id, at: i64) {
    let old = choice_place_of(object, name, title);
    if old >= 0 {
        choice_remove(object, name, old);
    }
    let new = menu::new_item(title, core::ptr::null(), text::make(""));
    let chosen = choice(object).chosen.get();
    send!(choice(object).menu.get(), "insertItem:atIndex:", new, at; ());
    if let Some(n) = chosen.filter(|&n| at >= 0 && at as usize <= n) {
        choice(object).chosen.set(Some(n + 1));
    }
    choices_changed(object);
}
extern "C" fn choice_add(object: Id, name: Sel, title: Id) {
    choice_insert(object, name, title, i64::MAX);
}
extern "C" fn choice_add_all(object: Id, name: Sel, all: Id) {
    for one in list::items(all) {
        choice_add(object, name, one);
    }
}
extern "C" fn choice_add_first(object: Id, name: Sel, title: Id) {
    if choice_place_of(object, name, title) < 0 {
        choice_add(object, name, title);
    }
    choice_choose_title(object, name, title);
}
extern "C" fn choice_remove(object: Id, _: Sel, at: i64) {
    send!(choice(object).menu.get(), "removeItemAtIndex:", at; ());
    if let Some(n) = choice(object).chosen.get().filter(|&n| (at as usize) < n) {
        choice(object).chosen.set(Some(n - 1));
    }
    choices_changed(object);
}
extern "C" fn choice_remove_title(object: Id, name: Sel, title: Id) {
    let at = choice_place_of(object, name, title);
    if at >= 0 {
        choice_remove(object, name, at);
    }
}
extern "C" fn choice_remove_all(object: Id, _: Sel) {
    send!(choice(object).menu.get(), "removeAllItems"; ());
    choices_changed(object);
}
extern "C" fn choice_items(object: Id, _: Sel) -> Id {
    list::make(&choices(object))
}
extern "C" fn choice_count(object: Id, _: Sel) -> usize {
    choices(object).len()
}
extern "C" fn choice_at(object: Id, _: Sel, at: i64) -> Id {
    choices(object).get(at as usize).copied().unwrap_or(null_mut())
}
extern "C" fn choice_title_at(object: Id, name: Sel, at: i64) -> Id {
    text::from_units(menu::title_of(choice_at(object, name, at)))
}
extern "C" fn choice_titles(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = choices(object).into_iter().map(|one| text::from_units(menu::title_of(one))).collect();
    list::make(&all)
}
extern "C" fn choice_with_title(object: Id, name: Sel, title: Id) -> Id {
    choice_at(object, name, choice_place_of(object, name, title))
}
extern "C" fn choice_last(object: Id, _: Sel) -> Id {
    choices(object).last().copied().unwrap_or(null_mut())
}
extern "C" fn choice_place_of(object: Id, _: Sel, title: Id) -> i64 {
    send!(choice(object).menu.get(), "indexOfItemWithTitle:", title; i64)
}
extern "C" fn choice_place_of_tag(object: Id, _: Sel, tag: i64) -> i64 {
    send!(choice(object).menu.get(), "indexOfItemWithTag:", tag; i64)
}
extern "C" fn choice_place(object: Id, _: Sel, one: Id) -> i64 {
    send!(choice(object).menu.get(), "indexOfItem:", one; i64)
}
extern "C" fn choice_chosen(object: Id, _: Sel) -> i64 {
    choice(object).chosen.get().map_or(-1, |n| n as i64)
}
extern "C" fn choice_item(object: Id, name: Sel) -> Id {
    choice_at(object, name, choice_chosen(object, name))
}
extern "C" fn choice_title(object: Id, name: Sel) -> Id {
    let one = choice_item(object, name);
    if one.is_null() { null_mut() } else { text::from_units(menu::title_of(one)) }
}
extern "C" fn choice_tag(object: Id, name: Sel) -> i64 {
    send!(choice_item(object, name), "tag"; i64)
}
extern "C" fn choice_choose(object: Id, _: Sel, at: i64) {
    let new = usize::try_from(at).ok().filter(|&n| n < choices(object).len());
    choice(object).chosen.set(new);
    let list = choice(object).list.get() as Id;
    if !list.is_null() {
        kept::<Several>(list).chosen.set(new);
    }
    redraw(object);
}
extern "C" fn choice_choose_item(object: Id, name: Sel, one: Id) {
    choice_choose(object, name, choice_place(object, name, one));
}
extern "C" fn choice_choose_title(object: Id, name: Sel, title: Id) {
    choice_choose(object, name, choice_place_of(object, name, title));
}
extern "C" fn choice_choose_tag(object: Id, name: Sel, tag: i64) -> bool {
    let at = choice_place_of_tag(object, name, tag);
    if at >= 0 {
        choice_choose(object, name, at);
    }
    at >= 0
}
extern "C" fn choice_value(object: Id, name: Sel) -> Id {
    number::whole(choice_chosen(object, name))
}
extern "C" fn choice_set_value(object: Id, name: Sel, value: Id) {
    choice_choose(object, name, send!(value, "integerValue"; i64));
}
extern "C" fn choice_size(object: Id, _: Sel) -> Size {
    let font = font_of(object);
    let (up, down) = things::height_of(font);
    let wide = choices(object).into_iter().map(|one| things::width_of(&menu::title_of(one), font)).fold(30., f64::max);
    Size { width: libm::ceil(wide) + 40., height: up + down + 10. }
}
extern "C" fn choice_draw(object: Id, name: Sel, _: Rect) {
    let (place, off, up) = (bounds_of(object), of(object).off.get(), flipped(object));
    face(place.within(1., 1.), button(object).held.get(), false, off);
    ring(object, place, 7.);
    let ink = view::ink(!off);
    let title = if choice(object).pulls.get() { menu::title_of(choice_at(object, name, 0)) } else { menu::title_of(choice_item(object, name)) };
    things::draw_in(&title, font_of(object), Rect::new(place.at.x + 10., place.at.y, place.size.width - 32., place.size.height), Side::Left, up, ink);
    arrow(Rect::new(place.right() - 22., place.at.y, 16., place.size.height), up, ink);
}
/// That something opens below.
pub fn arrow(place: Rect, up: bool, ink: Colour) {
    let (x, y, down) = (place.at.x + place.size.width / 2., place.at.y + place.size.height / 2., if up { 2. } else { -2. });
    paint(|to| {
        to.line((x - 4., y - down), (x, y + down), 1.6, ink);
        to.line((x, y + down), (x + 4., y - down), 1.6, ink);
    });
}
extern "C" fn choice_down(object: Id, name: Sel, _: Id) {
    if of(object).off.get() {
        return;
    }
    objc::retain(object);
    let kept = choice(object);
    let all = choices(object);
    let chosen = kept.chosen.get().filter(|_| !kept.pulls.get());
    let marked = chosen.and_then(|n| all.get(n).copied());
    let before = marked.map_or(0, |one| send!(one, "state"; i64));
    if let Some(one) = marked {
        send!(one, "setState:", 1i64; ());
    }
    send!(kept.menu.get(), "setAutoenablesItems:", false; ());
    let place = view::frame_in_window(object);
    let picked = menu::pick(view::of(object).window.get(), kept.menu.get(), Point { x: place.at.x, y: place.at.y - 1. }, place.size.width, chosen);
    if let Some(one) = marked {
        send!(one, "setState:", before; ());
    }
    if let Some(one) = picked {
        choice_choose_item(object, name, one);
        // An item with an action of its own does that.
        let own = send!(one, "action"; Sel);
        if own.is_null() {
            act(object);
        } else {
            send!(app::shared(), "sendAction:to:from:", own, send!(one, "target"), one; bool);
        }
    }
    redraw(object);
    objc::autorelease(object);
}
extern "C" fn choice_key(object: Id, name: Sel, event: Id) {
    let count = choices(object).len();
    let now = choice(object).chosen.get();
    let to = match event::units(event).first() {
        Some(0xf701) if count > 0 => now.map_or(0, |n| (n + 1).min(count - 1)),
        Some(0xf700) if count > 0 => now.map_or(0, |n| n.saturating_sub(1)),
        Some(0x20) => return choice_down(object, name, event),
        _ => return view::pass(object, name, event),
    };
    if Some(to) != now {
        choice_choose(object, name, to as i64);
        act(object);
    }
}
/// The items and the chosen one may be a list's: that is the one kind of
/// binding there is.
extern "C" fn choice_bind(object: Id, _: Sel, what: Id, to: Id, path: Id, _: Id) {
    let (what, path) = (text::shown(what), text::shown(path));
    let known = matches!((&*what, &*path), ("contentValues" | "content", "arrangedObjects") | ("selectedIndex", "selectionIndex"));
    if !known || !objc::is_kind(to, objc::class("NSArrayController")) {
        crate::found::raise("NSInternalInconsistencyException", &alloc::format!("A binding of {what} to {path} is not there."));
    }
    choice(object).list.set(to as usize);
    let shown = &kept::<Several>(to).shown;
    if !shown.borrow().contains(&(object as usize)) {
        shown.borrow_mut().push(object as usize);
    }
    several_tell(to, core::ptr::null());
}
extern "C" fn choice_unbind(object: Id, _: Sel, _: Id) {
    let list = choice(object).list.replace(0) as Id;
    if !list.is_null() {
        kept::<Several>(list).shown.borrow_mut().retain(|&one| one != object as usize);
    }
}

// A list others show.

extern "C" fn several_init(object: Id, name: Sel, all: Id) -> Id {
    several_set(object, name, all);
    object
}
extern "C" fn several_end(object: Id, name: Sel) {
    let kept = kept::<Several>(object);
    for one in kept.shown.take() {
        choice(one as Id).list.set(0);
    }
    for one in kept.all.take() {
        objc::release(one);
    }
    objc::plain_dealloc(object, name);
}
extern "C" fn several_tell(object: Id, name: Sel) {
    let kept = kept::<Several>(object);
    let (all, shown) = (kept.all.borrow().clone(), kept.shown.borrow().clone());
    if kept.chosen.get().is_none() && kept.needs_one.get() && !all.is_empty() {
        kept.chosen.set(Some(0));
    }
    let chosen = kept.chosen.get();
    for one in shown {
        let one = one as Id;
        choice_remove_all(one, name);
        for &value in &all {
            let title = text::from_units(written(one, value));
            send!(choice(one).menu.get(), "addItem:", menu::new_item(title, core::ptr::null(), text::make("")); ());
        }
        choice(one).chosen.set(chosen.filter(|&n| n < all.len()));
        layout::needs(one);
        redraw(one);
    }
}
extern "C" fn several_all(object: Id, _: Sel) -> Id {
    let all = kept::<Several>(object).all.borrow().clone();
    list::make(&all)
}
extern "C" fn several_set(object: Id, name: Sel, all: Id) {
    let new = list::items(all);
    for &one in &new {
        objc::retain(one);
    }
    for one in kept::<Several>(object).all.replace(new) {
        objc::release(one);
    }
    kept::<Several>(object).chosen.set(None);
    several_tell(object, name);
}
extern "C" fn several_insert(object: Id, name: Sel, new: Id, at: usize) {
    let kept = kept::<Several>(object);
    let count = kept.all.borrow().len();
    kept.all.borrow_mut().insert(at.min(count), objc::retain(new));
    several_tell(object, name);
}
extern "C" fn several_add(object: Id, name: Sel, new: Id) {
    several_insert(object, name, new, usize::MAX);
}
extern "C" fn several_add_all(object: Id, name: Sel, all: Id) {
    for one in list::items(all) {
        several_add(object, name, one);
    }
}
extern "C" fn several_remove_at(object: Id, name: Sel, at: usize) {
    let kept = kept::<Several>(object);
    if at < kept.all.borrow().len() {
        let old = kept.all.borrow_mut().remove(at);
        objc::autorelease(old);
        kept.chosen.set(kept.chosen.get().and_then(|n| if n == at { None } else if n > at { Some(n - 1) } else { Some(n) }));
        several_tell(object, name);
    }
}
extern "C" fn several_remove(object: Id, name: Sel, old: Id) {
    loop {
        let all = kept::<Several>(object).all.borrow().clone();
        let Some(at) = all.iter().position(|&one| alike(one, old)) else { return };
        several_remove_at(object, name, at);
    }
}
extern "C" fn several_chosen(object: Id, _: Sel) -> usize {
    kept::<Several>(object).chosen.get().unwrap_or(crate::found::NOT_FOUND)
}
extern "C" fn several_choose(object: Id, name: Sel, at: usize) -> bool {
    let kept = kept::<Several>(object);
    let good = at < kept.all.borrow().len();
    kept.chosen.set(good.then_some(at));
    several_tell(object, name);
    good
}
extern "C" fn several_chosen_all(object: Id, _: Sel) -> Id {
    let kept = kept::<Several>(object);
    let one: Vec<Id> = kept.chosen.get().and_then(|n| kept.all.borrow().get(n).copied()).into_iter().collect();
    list::make(&one)
}
extern "C" fn several_needs(object: Id, _: Sel) -> bool {
    kept::<Several>(object).needs_one.get()
}
extern "C" fn several_set_needs(object: Id, _: Sel, on: bool) {
    kept::<Several>(object).needs_one.set(on);
}

// A colour one may change.

extern "C" fn well_init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    send!(object, "setColor:", graph::new_colour(Colour::of(0xffffff)); ());
    object
}
extern "C" fn well_end(object: Id, name: Sel) {
    super::panels::forget_well(object);
    view::end(object, name);
}
extern "C" fn well_colour(object: Id, _: Sel) -> Id {
    kept::<Well>(object).colour.get()
}
extern "C" fn well_set(object: Id, _: Sel, colour: Id) {
    kept::<Well>(object).colour.set(colour);
    redraw(object);
}
extern "C" fn well_is_on(object: Id, _: Sel) -> bool {
    kept::<Well>(object).on.get()
}
extern "C" fn well_on(object: Id, _: Sel, alone: bool) {
    kept::<Well>(object).on.set(true);
    super::panels::well_on(object, alone);
    redraw(object);
}
extern "C" fn well_off(object: Id, _: Sel) {
    kept::<Well>(object).on.set(false);
    super::panels::forget_well(object);
    redraw(object);
}
extern "C" fn well_change(object: Id, _: Sel, from: Id) {
    send!(object, "setColor:", send!(from, "color"); ());
    act(object);
}
extern "C" fn well_take(object: Id, _: Sel, from: Id) {
    send!(object, "setColor:", send!(from, "color"); ());
}
extern "C" fn well_down(object: Id, _: Sel, _: Id) {
    if of(object).off.get() {
        return;
    }
    if kept::<Well>(object).on.get() {
        send!(object, "deactivate"; ());
    } else {
        send!(object, "activate:", true; ());
    }
}
extern "C" fn well_key(object: Id, name: Sel, event: Id) {
    if event::of(event).kind.get() == kind::KEY_DOWN && event::units(event) == [0x20] {
        well_down(object, name, event);
    } else {
        view::pass(object, name, event);
    }
}
extern "C" fn well_draw(object: Id, _: Sel, _: Rect) {
    let place = bounds_of(object);
    face(place.within(1., 1.), kept::<Well>(object).on.get(), false, of(object).off.get());
    ring(object, place, 7.);
    let inner = place.within(5., 5.);
    paint(|to| {
        // What lets something through shows it.
        to.fill_round(inner, 3., Colour::of(look::PAPER));
        to.fill_rect(Rect::new(inner.at.x, inner.at.y, inner.size.width / 2., inner.size.height / 2.), Colour::of(0xc0c0c0));
        to.fill_rect(Rect::new(inner.at.x + inner.size.width / 2., inner.at.y + inner.size.height / 2., inner.size.width / 2., inner.size.height / 2.), Colour::of(0xc0c0c0));
        to.fill_round(inner, 3., graph::colour_of(kept::<Well>(object).colour.get()));
        to.frame(inner, 3., 1., Colour::of(look::EDGE));
    });
}

// Pictures.

extern "C" fn picture(object: Id, _: Sel) -> Id {
    kept::<Picture>(object).0.get()
}
extern "C" fn set_picture(object: Id, _: Sel, image: Id) {
    kept::<Picture>(object).0.set(image);
    layout::needs(object);
    redraw(object);
}
extern "C" fn picture_new(_: Id, name: Sel, image: Id) -> Id {
    let new = objc::autorelease(objc::new("NSImageView"));
    set_picture(new, name, image);
    fit(new, name);
    new
}
extern "C" fn picture_size(object: Id, _: Sel) -> Size {
    let image = kept::<Picture>(object).0.get();
    if image.is_null() { Size { width: -1., height: -1. } } else { send!(image, "size"; Size) }
}
/// Made smaller if it has to be, never larger.
extern "C" fn picture_draw(object: Id, name: Sel, _: Rect) {
    let image = kept::<Picture>(object).0.get();
    if image.is_null() {
        return;
    }
    let (size, place) = (picture_size(object, name), bounds_of(object));
    let by = (place.size.width / size.width.max(1.)).min(place.size.height / size.height.max(1.)).min(1.);
    let (width, height) = (size.width * by, size.height * by);
    things::image_draw(image, name, Rect::new(place.at.x + libm::floor((place.size.width - width) / 2.), place.at.y + libm::floor((place.size.height - height) / 2.), width, height));
}
