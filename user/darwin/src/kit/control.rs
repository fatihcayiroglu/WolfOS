//! `NSControl` and the plain ones: buttons, menus one chooses from, sliders,
//! steppers, bars that show how far something is, colours and pictures.

use alloc::{string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

use super::{
    Known, app, bind,
    colour::{self, look},
    event,
    holds, menu, props,
    view::{self, changed, redraw, view},
    window,
};
use crate::{
    block,
    draw::{self, letters},
    found::{self, Held, list, number, styled, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

pub struct Control {
    /// What it says or how much it is, as an object.
    pub value: Held,
    pub font: Held,
    pub target: Known,
    pub action: Cell<usize>,
    pub enabled: Cell<bool>,
    /// The action is sent all the while something changes.
    pub always: Cell<bool>,
    /// `NSTextAlignment` and `NSLineBreakMode`.
    pub align: Cell<usize>,
    pub ends: Cell<usize>,
    pub format: Held,
    pub cell: Held,
    pub size: Cell<usize>,
    pub object: Held,
    pub tag: Cell<isize>,
    /// The mouse holds it down, or is over it.
    pub down: Cell<bool>,
    pub refuses: Cell<bool>,
}
impl Default for Control {
    fn default() -> Self {
        Self {
            value: Held::default(),
            font: Held::default(),
            target: Known::default(),
            action: Cell::default(),
            enabled: Cell::new(true),
            always: Cell::default(),
            align: Cell::new(4),
            ends: Cell::default(),
            format: Held::default(),
            cell: Held::default(),
            size: Cell::default(),
            object: Held::default(),
            tag: Cell::default(),
            down: Cell::default(),
            refuses: Cell::default(),
        }
    }
}
keeps!(Control);
/// What a cell stands for: a control that has it, or one of its own.
#[derive(Default)]
struct Cell_(Known, Held, Cell<isize>);
keeps!(Cell_);
struct Button {
    title: Held,
    other: Held,
    styled: Held,
    image: Held,
    other_image: Held,
    state: Cell<isize>,
    mixed: Cell<bool>,
    /// `NSButtonType` and `NSBezelStyle`.
    kind: Cell<usize>,
    bezel: Cell<usize>,
    bordered: Cell<bool>,
    clear: Cell<bool>,
    key: Held,
    keys: Cell<usize>,
    place: Cell<usize>,
}
impl Default for Button {
    fn default() -> Self {
        Self {
            title: Held::default(),
            other: Held::default(),
            styled: Held::default(),
            image: Held::default(),
            other_image: Held::default(),
            state: Cell::default(),
            mixed: Cell::default(),
            kind: Cell::default(),
            bezel: Cell::new(1),
            bordered: Cell::new(true),
            clear: Cell::default(),
            key: Held::default(),
            keys: Cell::default(),
            place: Cell::default(),
        }
    }
}
keeps!(Button);
#[derive(Default)]
struct PopUp {
    menu: Held,
    chosen: Held,
    pulls: Cell<bool>,
    of: Held,
}
keeps!(PopUp);
struct Slider {
    least: Cell<f64>,
    most: Cell<f64>,
    marks: Cell<isize>,
    only_marks: Cell<bool>,
    mark_place: Cell<usize>,
    kind: Cell<usize>,
    vertical: Cell<bool>,
    other: Cell<f64>,
    step: Cell<f64>,
    wraps: Cell<bool>,
    /// Which half of a stepper is pressed.
    half: Cell<i8>,
}
impl Default for Slider {
    fn default() -> Self {
        Self {
            least: Cell::default(),
            most: Cell::new(1.),
            marks: Cell::default(),
            only_marks: Cell::default(),
            mark_place: Cell::default(),
            kind: Cell::default(),
            vertical: Cell::default(),
            other: Cell::default(),
            step: Cell::new(1.),
            wraps: Cell::new(true),
            half: Cell::default(),
        }
    }
}
keeps!(Slider);
struct Bar {
    least: Cell<f64>,
    most: Cell<f64>,
    now: Cell<f64>,
    unknown: Cell<bool>,
    style: Cell<usize>,
    size: Cell<usize>,
    runs: Cell<bool>,
    hides: Cell<bool>,
    timer: Held,
    at: Cell<f64>,
}
impl Default for Bar {
    fn default() -> Self {
        Self {
            least: Cell::default(),
            most: Cell::new(100.),
            now: Cell::default(),
            unknown: Cell::new(true),
            style: Cell::default(),
            size: Cell::default(),
            runs: Cell::default(),
            hides: Cell::new(true),
            timer: Held::default(),
            at: Cell::default(),
        }
    }
}
keeps!(Bar);
#[derive(Default)]
struct Well {
    colour: Held,
    active: Cell<bool>,
    plain: Cell<bool>,
}
keeps!(Well);
#[derive(Default)]
struct Picture {
    image: Held,
    scaling: Cell<usize>,
    place: Cell<usize>,
    frame: Cell<usize>,
}
keeps!(Picture);

pub const CLASSES: &[Own] = &[
    Own { name: "NSControl", parent: "NSView", keeps: keeping::<Control>(), does: does! {
        "isFlipped" view::yes; "target" target; "setTarget:" set_target; "action" action; "setAction:" set_action; "sendAction:to:" send_action; "performClick:" click; "isEnabled" enabled; "setEnabled:" set_enabled;
        "isContinuous" always; "setContinuous:" set_always; "sendActionOn:" zero_with; "tag" tag; "setTag:" set_tag; "font" font_of; "setFont:" set_font; "alignment" align; "setAlignment:" set_align; "lineBreakMode" ends;
        "setLineBreakMode:" set_ends; "formatter" format; "setFormatter:" set_format; "objectValue" value; "setObjectValue:" set_value; "stringValue" text_value; "setStringValue:" set_text_value;
        "attributedStringValue" styled_value; "setAttributedStringValue:" set_styled_value; "doubleValue" real; "setDoubleValue:" set_real; "floatValue" short_real; "setFloatValue:" set_short_real; "intValue" int; "setIntValue:" set_int;
        "integerValue" whole; "setIntegerValue:" set_whole; "takeStringValueFrom:" take_text; "takeDoubleValueFrom:" take_real; "takeIntegerValueFrom:" take_whole; "takeIntValueFrom:" take_whole; "takeFloatValueFrom:" take_real;
        "takeObjectValueFrom:" take_value; "cell" cell; "setCell:" view::say_no; "selectedCell" cell; "controlSize" size; "setControlSize:" set_size; "sizeToFit" size_to_fit; "sizeThatFits:" size_that_fits; "representedObject" object;
        "setRepresentedObject:" set_object; "acceptsFirstResponder" can_work; "refusesFirstResponder" refuses; "setRefusesFirstResponder:" set_refuses; "abortEditing" view::no; "currentEditor" found::none; "validateEditing" block::nothing;
        "updateCell:" view::say_no; "baselineOffsetFromBottom" baseline; "firstBaselineOffsetFromTop" first_baseline; "isHighlighted" is_down; "setHighlighted:" set_down; "highlight:" set_down; "initWithFrame:" init_frame;
        "controlView" block::same; "setWraps:" set_wraps; "setTruncatesLastVisibleLine:" ignored; "setUsesSingleLineMode:" set_single; "setScrollable:" ignored; "setLineBreakStrategy:" zero_set; "allowsExpansionToolTips" view::no;
        "setAllowsExpansionToolTips:" ignored; "setSendsActionOnEndEditing:" ignored;
    }, class_does: does! { "cellClass" cell_class; "setCellClass:" view::say_no; } },
    Own { name: "NSCell", parent: "NSObject", keeps: keeping::<Cell_>(), does: does! {
        "backgroundStyle" cell_ground; "setBackgroundStyle:" cell_set_ground; "interiorBackgroundStyle" cell_ground; "showsFirstResponder" view::no; "setShowsFirstResponder:" ignored; "wraps" cell_wraps;
        "drawingRectForBounds:" cell_room; "titleRectForBounds:" cell_room; "imageRectForBounds:" cell_room; "cellSizeForBounds:" cell_size_in; "highlight:withFrame:inView:" cell_draw_lit;
        "setControlView:" view::say_no; "setImportsGraphics:" ignored; "setAllowsUndo:" ignored; "setAllowsEditingTextAttributes:" ignored; "setUserInterfaceLayoutDirection:" zero_set; "type" cell_type; "setType:" zero_set;
        "init" cell_init; "initTextCell:" cell_init_text; "initImageCell:" cell_init_image; "drawWithFrame:inView:" cell_draw; "drawInteriorWithFrame:inView:" cell_draw; "cellSize" cell_size; "forwardingTargetForSelector:" cell_for; "respondsToSelector:" cell_responds; "controlView" cell_view; "copyWithZone:" found::copy_is_itself;
    }, class_does: &[] },
    Own { name: "NSActionCell", parent: "NSCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSTextFieldCell", parent: "NSActionCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSTableHeaderCell", parent: "NSTextFieldCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSSecureTextFieldCell", parent: "NSTextFieldCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSSearchFieldCell", parent: "NSTextFieldCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSComboBoxCell", parent: "NSTextFieldCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSButtonCell", parent: "NSActionCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSPopUpButtonCell", parent: "NSButtonCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSSliderCell", parent: "NSActionCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSStepperCell", parent: "NSActionCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSDatePickerCell", parent: "NSActionCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSImageCell", parent: "NSCell", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSButton", parent: "NSControl", keeps: keeping::<Button>(), does: does! {
        "title" title; "setTitle:" set_title; "alternateTitle" other; "setAlternateTitle:" set_other; "attributedTitle" styled_title; "setAttributedTitle:" set_styled_title; "image" image; "setImage:" set_image;
        "alternateImage" other_image; "setAlternateImage:" set_other_image; "imagePosition" place; "setImagePosition:" set_place; "imageScaling" zero; "setImageScaling:" zero_set; "imageHugsTitle" view::no; "setImageHugsTitle:" ignored;
        "state" state; "setState:" set_state; "allowsMixedState" mixed; "setAllowsMixedState:" set_mixed; "setNextState" next_state; "setButtonType:" set_kind; "bezelStyle" bezel; "setBezelStyle:" set_bezel; "isBordered" bordered;
        "setBordered:" set_bordered; "isTransparent" clear; "setTransparent:" set_clear; "showsBorderOnlyWhileMouseInside" view::no; "setShowsBorderOnlyWhileMouseInside:" ignored; "keyEquivalent" key; "setKeyEquivalent:" set_key;
        "keyEquivalentModifierMask" keys; "setKeyEquivalentModifierMask:" set_keys; "performKeyEquivalent:" button_key; "drawRect:" button_draw; "mouseDown:" button_pressed; "keyDown:" button_typed; "intrinsicContentSize" button_size;
        "performClick:" button_click; "integerValue" state; "setIntegerValue:" set_state; "intValue" int_state; "setIntValue:" set_int_state; "stringValue" state_text; "objectValue" state_object; "setObjectValue:" set_state_object;
        "doubleValue" state_real; "setHighlightsBy:" zero_set; "setShowsStateBy:" zero_set; "setPeriodicDelay:interval:" no_period; "setSound:" view::say_no; "bezelColor" found::none; "setBezelColor:" view::say_no;
        "contentTintColor" found::none; "setContentTintColor:" view::say_no; "setBackgroundColor:" view::say_no; "highlight:" set_down; "isSpringLoaded" view::no;
    }, class_does: does! {
        "buttonWithTitle:target:action:" new_button; "checkboxWithTitle:target:action:" new_check; "radioButtonWithTitle:target:action:" new_radio; "buttonWithImage:target:action:" new_picture;
        "buttonWithTitle:image:target:action:" new_both;
    } },
    Own { name: "NSPopUpButton", parent: "NSButton", keeps: keeping::<PopUp>(), does: does! {
        "initWithFrame:" pop_init_plain; "initWithFrame:pullsDown:" pop_init; "menu" pop_menu; "setMenu:" pop_set_menu; "dealloc" pop_end; "pullsDown" pop_pulls; "setPullsDown:" pop_set_pulls; "addItemWithTitle:" pop_add; "addItemsWithTitles:" pop_add_all;
        "insertItemWithTitle:atIndex:" pop_insert; "removeItemAtIndex:" pop_remove_at; "removeItemWithTitle:" pop_remove; "removeAllItems" pop_remove_all; "itemArray" pop_items; "numberOfItems" pop_count; "itemAtIndex:" pop_at;
        "itemWithTitle:" pop_titled; "lastItem" pop_last; "itemTitles" pop_titles; "itemTitleAtIndex:" pop_title_at; "indexOfItem:" pop_index; "indexOfItemWithTitle:" pop_index_titled; "indexOfItemWithTag:" pop_index_tagged;
        "indexOfItemWithRepresentedObject:" pop_index_object; "selectItem:" pop_choose; "selectItemAtIndex:" pop_choose_at; "selectItemWithTitle:" pop_choose_titled; "selectItemWithTag:" pop_choose_tagged; "selectedItem" pop_chosen;
        "indexOfSelectedItem" pop_chosen_at; "titleOfSelectedItem" pop_chosen_title; "selectedTag" pop_chosen_tag; "synchronizeTitleAndSelectedItem" block::nothing; "setTitle:" pop_set_title; "title" pop_title; "drawRect:" pop_draw;
        "mouseDown:" pop_pressed; "keyDown:" pop_typed; "performClick:" pop_click; "intrinsicContentSize" pop_size; "bind:toObject:withKeyPath:options:" pop_bind; "unbind:" pop_unbind; "setPreferredEdge:" zero_set;
        "setAutoenablesItems:" pop_by_itself; "setArrowPosition:" zero_set; "setAltersStateOfSelectedItem:" ignored; "setUsesItemFromMenu:" ignored; "objectValue" pop_value; "integerValue" pop_chosen_at; "setIntegerValue:" pop_choose_at;
        "stringValue" pop_chosen_title;
    }, class_does: &[] },
    Own { name: "NSSlider", parent: "NSControl", keeps: keeping::<Slider>(), does: does! {
        "minValue" least; "setMinValue:" set_least; "maxValue" most; "setMaxValue:" set_most; "setDoubleValue:" set_within; "setIntegerValue:" set_whole_within; "setIntValue:" set_int_within; "setFloatValue:" set_short_within;
        "numberOfTickMarks" marks; "setNumberOfTickMarks:" set_marks; "allowsTickMarkValuesOnly" only_marks; "setAllowsTickMarkValuesOnly:" set_only_marks; "tickMarkPosition" mark_place; "setTickMarkPosition:" set_mark_place;
        "sliderType" slider_kind; "setSliderType:" set_slider_kind; "isVertical" slider_up; "setVertical:" set_slider_up; "altIncrementValue" slider_other; "setAltIncrementValue:" set_slider_other; "drawRect:" slider_draw;
        "mouseDown:" slider_pressed; "keyDown:" slider_typed; "intrinsicContentSize" slider_size; "tickMarkValueAtIndex:" mark_value; "closestTickMarkValueToValue:" near_mark; "knobThickness" knob; "scrollWheel:" slider_turned;
    }, class_does: does! { "sliderWithTarget:action:" new_slider; "sliderWithValue:minValue:maxValue:target:action:" new_slider_with; } },
    Own { name: "NSStepper", parent: "NSControl", keeps: keeping::<Slider>(), does: does! {
        "minValue" least; "setMinValue:" set_least; "maxValue" most; "setMaxValue:" set_most; "increment" step; "setIncrement:" set_step; "valueWraps" wraps; "setValueWraps:" set_wraps_round; "autorepeat" view::yes;
        "setAutorepeat:" ignored; "setDoubleValue:" set_within; "setIntegerValue:" set_whole_within; "setIntValue:" set_int_within; "setFloatValue:" set_short_within; "drawRect:" stepper_draw; "mouseDown:" stepper_pressed;
        "keyDown:" stepper_typed; "intrinsicContentSize" stepper_size;
    }, class_does: &[] },
    Own { name: "NSProgressIndicator", parent: "NSView", keeps: keeping::<Bar>(), does: does! {
        "minValue" bar_least; "setMinValue:" set_bar_least; "maxValue" bar_most; "setMaxValue:" set_bar_most; "doubleValue" bar_now; "setDoubleValue:" set_bar_now; "incrementBy:" bar_more; "isIndeterminate" bar_unknown;
        "setIndeterminate:" set_bar_unknown; "style" bar_style; "setStyle:" set_bar_style; "controlSize" bar_size; "setControlSize:" set_bar_size; "startAnimation:" bar_start; "stopAnimation:" bar_stop; "isDisplayedWhenStopped" bar_hides;
        "setDisplayedWhenStopped:" set_bar_hides; "isBezeled" view::yes; "setBezeled:" ignored; "usesThreadedAnimation" view::no; "setUsesThreadedAnimation:" ignored; "drawRect:" bar_draw; "intrinsicContentSize" bar_own_size;
        "sizeToFit" size_to_fit; "wolfStep:" bar_step; "setControlTint:" zero_set; "viewDidMoveToWindow" bar_moved;
    }, class_does: &[] },
    Own { name: "NSColorWell", parent: "NSControl", keeps: keeping::<Well>(), does: does! {
        "color" well_colour; "setColor:" well_set; "takeColorFrom:" well_take; "isActive" well_active; "activate:" well_activate; "deactivate" well_deactivate; "isBordered" well_bordered; "setBordered:" well_set_bordered;
        "drawRect:" well_draw; "drawWellInside:" well_inside; "mouseDown:" well_pressed; "intrinsicContentSize" well_size; "supportsAlpha" view::yes; "setSupportsAlpha:" ignored;
    }, class_does: &[] },
    Own { name: "NSImageView", parent: "NSControl", keeps: keeping::<Picture>(), does: does! {
        "image" picture; "setImage:" set_picture; "imageScaling" scaling; "setImageScaling:" set_scaling; "imageAlignment" picture_place; "setImageAlignment:" set_picture_place; "imageFrameStyle" picture_frame;
        "setImageFrameStyle:" set_picture_frame; "isEditable" view::no; "setEditable:" ignored; "animates" view::no; "setAnimates:" ignored; "allowsCutCopyPaste" view::no; "setAllowsCutCopyPaste:" ignored; "drawRect:" picture_draw;
        "intrinsicContentSize" picture_size; "acceptsFirstResponder" view::no; "setContentTintColor:" view::say_no;
    }, class_does: does! { "imageViewWithImage:" new_image_view; } },
    Own { name: "NSArrayController", parent: "NSObject", keeps: keeping::<Objects>(), does: does! {
        "init" objects_init; "initWithContent:" objects_with; "content" objects_all; "setContent:" objects_set; "arrangedObjects" objects_all; "addObject:" objects_add; "addObjects:" objects_add_all; "insertObject:atArrangedObjectIndex:" objects_insert;
        "removeObject:" objects_remove; "removeObjectAtArrangedObjectIndex:" objects_remove_at; "selectionIndex" objects_chosen; "setSelectionIndex:" objects_choose; "setAvoidsEmptySelection:" ignored; "setSelectsInsertedObjects:" ignored;
        "setAutomaticallyRearrangesObjects:" ignored; "rearrangeObjects" block::nothing; "setPreservesSelection:" ignored; "setAutomaticallyPreparesContent:" ignored;
    }, class_does: &[] },
];

extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn no_period(_: Id, _: Sel, _: f32, _: f32) {}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn zero_set(_: Id, _: Sel, _: usize) {}
extern "C" fn zero_with(_: Id, _: Sel, _: usize) -> usize {
    0
}

// Text for all of them.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left = 0,
    Right = 1,
    Middle = 2,
}
pub fn font(size: f64, bold: bool) -> Id {
    letters::font(wolfos_cocoa::letters::Look { em: size, bold, ..Default::default() })
}
pub fn text_width(what: &str, font: Id) -> f64 {
    let units: Vec<u16> = what.encode_utf16().collect();
    let count = units.len();
    letters::lay(&units, &[(count, letters::looks(font, null_mut(), letters::paragraph(0, 2)))], 1e7).size().width
}
/// One line in the middle of an area, with dots if it does not fit.
pub fn draw_text(what: &str, font: Id, ink: Colour, r: Rect, align: Align) {
    let units: Vec<u16> = what.encode_utf16().collect();
    draw_units(&units, font, ink, r, align as usize, 4);
}
pub fn draw_units(units: &[u16], font: Id, ink: Colour, r: Rect, align: usize, ends: usize) {
    let Some((context, flipped)) = draw::current() else { return };
    let laid = letters::lay(units, &[(units.len(), letters::looks(font, null_mut(), letters::paragraph(align, ends)))], r.size.width.max(0.));
    let spare = libm::floor((r.size.height - laid.size().height) / 2.);
    let y = if flipped { r.at.y + spare } else { r.top() - spare };
    context.save();
    context.clip_to(&colour::rect(r), false);
    laid.draw(context, Point { x: r.at.x, y }, flipped, ink);
    context.restore();
}
/// The line around what has the keyboard.
pub fn ring(object: Id, r: Rect, by: f64) {
    if window::has_keys(object) && view(object).next_ring() {
        colour::line(&colour::round(r.within(1., 1.), by), Colour { alpha: 0.75, ..colour::ink(look::ACCENT) }, 2.);
    }
}

// What all controls do.

pub fn control(object: Id) -> &'static Control {
    kept::<Control>(object)
}
/// A view that has no cell of its own does what a cell would.
pub extern "C" fn same_view(object: Id, _: Sel) -> Id {
    object
}
extern "C" fn init_frame(object: Id, name: Sel, r: Rect) -> Id {
    // They want to be as high as they are, and no more.
    view(object).hug[1].set(750.);
    view::init_frame(object, name, r)
}
props! { Control;
    enabled_only set_enabled enabled bool;
    always set_always always bool;
    align set_align align usize;
    ends set_ends ends usize;
    size set_size size usize;
    is_down set_down down bool;
    refuses set_refuses refuses bool;
    tag set_tag tag isize;
}
holds! { Control;
    font_or_none set_font font set;
    format set_format format set;
    object set_object object set;
}
pub extern "C" fn enabled(object: Id, name: Sel) -> bool {
    enabled_only(object, name)
}
pub extern "C" fn font_of(object: Id, name: Sel) -> Id {
    let own = font_or_none(object, name);
    if own.is_null() { font(if control(object).size.get() == 0 { 13. } else { 11. }, false) } else { own }
}
/// Whom one tells what when it is used.
pub fn sends(object: Id, to: Id, what: Sel) {
    send!(object, "setTarget:", to; ());
    send!(object, "setAction:", what; ());
}
extern "C" fn target(object: Id, _: Sel) -> Id {
    control(object).target.get()
}
extern "C" fn set_target(object: Id, _: Sel, who: Id) {
    control(object).target.set(who);
}
extern "C" fn action(object: Id, _: Sel) -> Sel {
    control(object).action.get() as Sel
}
extern "C" fn set_action(object: Id, _: Sel, what: Sel) {
    control(object).action.set(what as usize);
}
extern "C" fn send_action(object: Id, _: Sel, what: Sel, who: Id) -> bool {
    app::act(what, who, object)
}
/// Do what it is for.
pub fn act(object: Id) -> bool {
    bind::tell_back(object);
    let it = control(object);
    send!(object, "sendAction:to:", it.action.get() as Sel, it.target.get(); bool)
}
extern "C" fn click(object: Id, _: Sel, _: Id) {
    act(object);
}
extern "C" fn can_work(object: Id, _: Sel) -> bool {
    control(object).enabled.get() && !control(object).refuses.get()
}
/// Those that a click does not give the keyboard to.
pub fn only_by_keys(object: Id) -> bool {
    objc::is_kind(object, objc::class("NSControl")) && !super::field::writes(object) && !objc::is_kind(object, objc::class("NSTableView")) && !objc::is_kind(object, objc::class("NSDatePicker"))
}
extern "C" fn set_wraps(object: Id, name: Sel, is: bool) {
    set_ends(object, name, if is { 0 } else { 2 });
}
extern "C" fn set_single(object: Id, name: Sel, is: bool) {
    if is && control(object).ends.get() < 2 {
        set_ends(object, name, 2);
    }
}
extern "C" fn baseline(object: Id, _: Sel) -> f64 {
    let font = font_of(object, core::ptr::null());
    let (up, down) = (send!(font, "ascender"; f64), -send!(font, "descender"; f64));
    let high = view::size(object).height;
    let high = if high > 0. { high } else { view::own_size(object).height };
    libm::floor((high - up - down) / 2.) + down
}
extern "C" fn first_baseline(object: Id, name: Sel) -> f64 {
    let high = view::size(object).height;
    (if high > 0. { high } else { view::own_size(object).height }) - baseline(object, name)
}

// Its value.

extern "C" fn value(object: Id, _: Sel) -> Id {
    control(object).value.get()
}
extern "C" fn set_value(object: Id, _: Sel, new: Id) {
    control(object).value.set_copy(new);
    changed(object);
}
extern "C" fn text_value(object: Id, _: Sel) -> Id {
    let it = control(object);
    let value = send!(object, "objectValue");
    let format = it.format.get();
    if !format.is_null() && !value.is_null() {
        let shown = send!(format, "stringForObjectValue:", value);
        if !shown.is_null() {
            return shown;
        }
    }
    if value.is_null() {
        text::make("")
    } else if objc::is_kind(value, objc::class("NSString")) {
        value
    } else if objc::is_kind(value, objc::class("NSAttributedString")) {
        send!(value, "string")
    } else {
        send!(value, "description")
    }
}
/// What a text means to who formats it; none if it means nothing.
pub fn read(object: Id, new: Id) -> Option<Id> {
    let format = control(object).format.get();
    if format.is_null() || objc::responds(format, sel!("getObjectValue:forString:errorDescription:")) && {
        let mut out: Id = null_mut();
        let good = send!(format, "getObjectValue:forString:errorDescription:", &raw mut out, new, null_mut::<Id>(); bool);
        if good && !out.is_null() {
            return Some(out);
        }
        !good
    } {
        return if format.is_null() { Some(new) } else { None };
    }
    if objc::responds(format, sel!("numberFromString:")) {
        let out = send!(format, "numberFromString:", new);
        return (!out.is_null()).then_some(out);
    }
    Some(new)
}
extern "C" fn set_text_value(object: Id, _: Sel, new: Id) {
    let read = read(object, new).unwrap_or(new);
    send!(object, "setObjectValue:", read; ());
}
extern "C" fn styled_value(object: Id, _: Sel) -> Id {
    let value = control(object).value.get();
    if objc::is_kind(value, objc::class("NSAttributedString")) {
        return value;
    }
    styled::make(text::units(send!(object, "stringValue")), letters::looks(font_of(object, core::ptr::null()), null_mut::<u8>(), null_mut::<u8>()))
}
extern "C" fn set_styled_value(object: Id, _: Sel, new: Id) {
    send!(object, "setObjectValue:", new; ());
}
extern "C" fn real(object: Id, _: Sel) -> f64 {
    let value = send!(object, "objectValue");
    if objc::is_kind(value, objc::class("NSNumber")) { send!(value, "doubleValue"; f64) } else { send!(send!(object, "stringValue"), "doubleValue"; f64) }
}
extern "C" fn set_real(object: Id, _: Sel, new: f64) {
    send!(object, "setObjectValue:", number::real(new); ());
}
extern "C" fn whole(object: Id, name: Sel) -> isize {
    real(object, name) as isize
}
extern "C" fn set_whole(object: Id, _: Sel, new: isize) {
    send!(object, "setObjectValue:", number::whole(new as i64); ());
}
extern "C" fn int(object: Id, name: Sel) -> i32 {
    real(object, name) as i32
}
extern "C" fn set_int(object: Id, name: Sel, new: i32) {
    set_whole(object, name, new as isize);
}
extern "C" fn short_real(object: Id, name: Sel) -> f32 {
    real(object, name) as f32
}
extern "C" fn set_short_real(object: Id, name: Sel, new: f32) {
    set_real(object, name, new.into());
}
extern "C" fn take_text(object: Id, _: Sel, from: Id) {
    send!(object, "setStringValue:", send!(from, "stringValue"); ());
}
extern "C" fn take_real(object: Id, _: Sel, from: Id) {
    send!(object, "setDoubleValue:", send!(from, "doubleValue"; f64); ());
}
extern "C" fn take_whole(object: Id, _: Sel, from: Id) {
    send!(object, "setIntegerValue:", send!(from, "integerValue"; isize); ());
}
extern "C" fn take_value(object: Id, _: Sel, from: Id) {
    send!(object, "setObjectValue:", send!(from, "objectValue"); ());
}
extern "C" fn size_to_fit(object: Id, _: Sel) {
    let size = view::own_size(object);
    let old = view::size(object);
    send!(object, "setFrameSize:", Size { width: if size.width < 0. { old.width } else { size.width }, height: if size.height < 0. { old.height } else { size.height } }; ());
}
extern "C" fn size_that_fits(object: Id, _: Sel, most: Size) -> Size {
    let size = view::own_size(object);
    Size { width: if size.width < 0. { most.width } else { size.width }, height: if size.height < 0. { most.height } else { size.height } }
}

/// What programs of older days ask a control's cell, the control itself does.
extern "C" fn cell(object: Id, _: Sel) -> Id {
    let it = control(object);
    if it.cell.get().is_null() {
        let class = CELLS.iter().find(|one| objc::is_kind(object, objc::class(one.1))).map_or("NSActionCell", |one| one.0);
        let new = objc::create(objc::class(class), 0);
        kept::<Cell_>(new).0.set(object);
        it.cell.set(new);
        objc::release(new);
    }
    it.cell.get()
}
/// Which cells are which controls'. Those that are more than another are first.
const CELLS: &[(&str, &str)] = &[
    ("NSSecureTextFieldCell", "NSSecureTextField"), ("NSSearchFieldCell", "NSSearchField"), ("NSComboBoxCell", "NSComboBox"), ("NSTextFieldCell", "NSTextField"), ("NSPopUpButtonCell", "NSPopUpButton"),
    ("NSButtonCell", "NSButton"), ("NSSliderCell", "NSSlider"), ("NSStepperCell", "NSStepper"), ("NSDatePickerCell", "NSDatePicker"), ("NSImageCell", "NSImageView"),
];
extern "C" fn cell_class(_: Id, _: Sel) -> Id {
    objc::class("NSActionCell").cast()
}
/// One that no control has is drawn as a control of its own is.
pub extern "C" fn cell_init(object: Id, _: Sel) -> Id {
    let class = CELLS.iter().find(|one| objc::is_kind(object, objc::class(one.0))).map_or("NSTextField", |one| one.1);
    let new = objc::new(class);
    if objc::is_kind(new, objc::class("NSTextField")) {
        send!(new, "setBezeled:", false; ());
        send!(new, "setDrawsBackground:", false; ());
        send!(new, "setEditable:", false; ());
        control(new).ends.set(4);
    }
    let it = kept::<Cell_>(object);
    it.0.set(new);
    it.1.set(new);
    objc::release(new);
    object
}
/// A cell from a file is the one that its control has.
pub fn be_cell_of(cell: Id, object: Id) -> bool {
    // Those of a table's columns are in the table, but none is the table's own.
    let is = objc::is_kind(object, objc::class("NSControl")) && !objc::is_kind(object, objc::class("NSTableView"));
    if is {
        kept::<Cell_>(cell).0.set(object);
        control(object).cell.set(cell);
    }
    is
}
extern "C" fn cell_init_text(object: Id, name: Sel, title: Id) -> Id {
    cell_init(object, name);
    let own = control_of(object);
    if objc::is_kind(own, objc::class("NSButton")) {
        send!(own, "setTitle:", title; ());
    } else {
        send!(own, "setStringValue:", title; ());
    }
    object
}
extern "C" fn cell_init_image(object: Id, name: Sel, image: Id) -> Id {
    cell_init(object, name);
    let own = control_of(object);
    if objc::responds(own, sel!("setImage:")) {
        send!(own, "setImage:", image; ());
    }
    object
}
/// The control a cell stands for.
pub fn control_of(cell: Id) -> Id {
    if objc::is_kind(cell, objc::class("NSCell")) { kept::<Cell_>(cell).0.get() } else { cell }
}
/// Draw a control that is in no window in an area of what is drawn now.
pub fn draw_in(object: Id, r: Rect, ink: Option<Colour>) {
    let Some((context, _)) = draw::current() else { return };
    view(object).frame.set(Rect { at: Point::default(), size: r.size });
    let is_field = ink.is_some() && objc::is_kind(object, objc::class("NSTextField"));
    let old = if is_field { send!(object, "textColor") } else { null_mut::<u8>() };
    if let Some(ink) = ink.filter(|_| is_field) {
        send!(object, "setTextColor:", colour::make(ink); ());
    }
    if objc::is_kind(object, objc::class("NSTextField")) {
        super::writing::relay(object);
    }
    context.save();
    context.go_by(&wolfos_cocoa::shape::Matrix { tx: r.at.x, ty: r.at.y, ..wolfos_cocoa::shape::Matrix::SAME });
    context.clip_to(&colour::rect(view::area(object)), false);
    send!(object, "drawRect:", view::area(object); ());
    context.restore();
    if is_field {
        send!(object, "setTextColor:", old; ());
    }
}
extern "C" fn cell_draw(object: Id, _: Sel, r: Rect, _: Id) {
    let own = control_of(object);
    if !own.is_null() {
        draw_in(own, r, None);
    }
}
extern "C" fn cell_size(object: Id, _: Sel) -> Size {
    let own = control_of(object);
    if own.is_null() { Size::default() } else { view::own_size(own) }
}
/// It is told what it is drawn on, and may say so again.
extern "C" fn cell_ground(object: Id, _: Sel) -> isize {
    kept::<Cell_>(object).2.get()
}
extern "C" fn cell_set_ground(object: Id, _: Sel, ground: isize) {
    kept::<Cell_>(object).2.set(ground);
}
/// The first two ways of `NSLineBreakMode` go on in another line.
extern "C" fn cell_wraps(object: Id, _: Sel) -> bool {
    control(control_of(object)).ends.get() < 2
}
/// 0 is one with nothing, 1 one with text and 2 one with an image.
extern "C" fn cell_type(object: Id, _: Sel) -> usize {
    if objc::is_kind(control_of(object), objc::class("NSImageView")) { 2 } else { 1 }
}
extern "C" fn cell_room(_: Id, _: Sel, r: Rect) -> Rect {
    r
}
extern "C" fn cell_size_in(object: Id, name: Sel, _: Rect) -> Size {
    cell_size(object, name)
}
extern "C" fn cell_draw_lit(object: Id, name: Sel, lit: bool, r: Rect, view: Id) {
    let own = control_of(object);
    if objc::responds(own, sel!("highlight:")) {
        send!(own, "highlight:", lit; ());
    }
    cell_draw(object, name, r, view);
}
extern "C" fn cell_view(object: Id, _: Sel) -> Id {
    let it = kept::<Cell_>(object);
    if it.1.get().is_null() { it.0.get() } else { null_mut() }
}
extern "C" fn cell_for(object: Id, _: Sel, _: Sel) -> Id {
    kept::<Cell_>(object).0.get()
}
extern "C" fn cell_responds(object: Id, _: Sel, what: Sel) -> bool {
    objc::responds(object, what) || objc::responds(kept::<Cell_>(object).0.get(), what)
}

/// Whether the pointer is over it still when the button goes up; `each` is told
/// when that changes.
fn held(object: Id, event: Id) -> bool {
    held_in(object, event, view::area(object))
}
/// The same for a part of it.
pub fn held_in(object: Id, event_: Id, r: Rect) -> bool {
    let it = control(object);
    let is_over = |event: Id| r.has(view::place_of(object, event));
    let mut over = is_over(event_);
    it.down.set(over);
    redraw(object);
    app::follow(|event| {
        if view(object).window.get().is_null() {
            over = false;
            return false;
        }
        over = is_over(event);
        if it.down.replace(over) != over {
            redraw(object);
        }
        true
    });
    it.down.set(false);
    redraw(object);
    over
}

// Buttons.

fn button(object: Id) -> &'static Button {
    kept::<Button>(object)
}
props! { Button;
    state_only set_state_only state isize;
    mixed set_mixed mixed bool;
    bezel set_bezel bezel usize;
    bordered set_bordered bordered bool;
    clear set_clear clear bool;
    keys set_keys keys usize;
    place set_place place usize;
}
holds! { Button;
    title_or_none set_title title set_copy;
    other set_other other set_copy;
    styled_or_none set_styled_title styled set_copy;
    image set_image image set;
    other_image set_other_image other_image set;
    key_or_none set_key key set_copy;
}
extern "C" fn title(object: Id, name: Sel) -> Id {
    let own = title_or_none(object, name);
    let styled = button(object).styled.get();
    if !styled.is_null() {
        send!(styled, "string")
    } else if own.is_null() {
        text::make("")
    } else {
        own
    }
}
extern "C" fn styled_title(object: Id, name: Sel) -> Id {
    let own = styled_or_none(object, name);
    if own.is_null() { styled::make(text::units(title(object, name)), letters::looks(font_of(object, name), null_mut(), null_mut())) } else { own }
}
extern "C" fn key(object: Id, name: Sel) -> Id {
    let own = key_or_none(object, name);
    if own.is_null() { text::make("") } else { own }
}
extern "C" fn state(object: Id, name: Sel) -> isize {
    state_only(object, name)
}
extern "C" fn set_state(object: Id, name: Sel, new: isize) {
    let new = if new < 0 && button(object).mixed.get() { -1 } else { isize::from(new != 0) };
    set_state_only(object, name, new);
}
extern "C" fn int_state(object: Id, name: Sel) -> i32 {
    state(object, name) as i32
}
extern "C" fn set_int_state(object: Id, name: Sel, new: i32) {
    set_state(object, name, new as isize);
}
extern "C" fn state_real(object: Id, name: Sel) -> f64 {
    state(object, name) as f64
}
extern "C" fn state_object(object: Id, name: Sel) -> Id {
    number::whole(state(object, name) as i64)
}
extern "C" fn state_text(object: Id, name: Sel) -> Id {
    text::make(&alloc::format!("{}", state(object, name)))
}
extern "C" fn set_state_object(object: Id, name: Sel, new: Id) {
    let new = if new.is_null() { 0 } else { send!(new, "integerValue"; isize) };
    set_state(object, name, new);
}
extern "C" fn next_state(object: Id, name: Sel) {
    let it = button(object);
    set_state_only(object, name, match (it.state.get(), it.mixed.get()) {
        (1, _) => 0,
        (0, true) => -1,
        _ => 1,
    });
}
const CHECK: usize = 3;
const RADIO: usize = 4;
extern "C" fn set_kind(object: Id, _: Sel, kind: usize) {
    button(object).kind.set(kind);
    view::changed(object);
}
fn is_marked(object: Id) -> bool {
    matches!(button(object).kind.get(), CHECK | RADIO)
}
fn new_button_as(title: Id, target: Id, action: Sel, kind: usize) -> Id {
    let new = objc::autorelease(objc::new("NSButton"));
    set_title(new, core::ptr::null(), title);
    control(new).target.set(target);
    control(new).action.set(action as usize);
    button(new).kind.set(kind);
    size_to_fit(new, core::ptr::null());
    new
}
extern "C" fn new_button(_: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    new_button_as(title, target, action, 7)
}
extern "C" fn new_check(_: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    new_button_as(title, target, action, CHECK)
}
extern "C" fn new_radio(_: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    new_button_as(title, target, action, RADIO)
}
extern "C" fn new_picture(_: Id, name: Sel, image: Id, target: Id, action: Sel) -> Id {
    let new = new_button_as(null_mut(), target, action, 7);
    set_image(new, name, image);
    button(new).place.set(1);
    size_to_fit(new, name);
    new
}
extern "C" fn new_both(_: Id, name: Sel, title: Id, image: Id, target: Id, action: Sel) -> Id {
    let new = new_button_as(title, target, action, 7);
    set_image(new, name, image);
    button(new).place.set(2);
    size_to_fit(new, name);
    new
}
/// Those next to it that send the same go off.
fn only_one(object: Id) {
    let parent = view(object).parent.get();
    if parent.is_null() {
        return;
    }
    for other in view::children_of(parent) {
        if other != object && objc::is_kind(other, objc::class("NSButton")) && button(other).kind.get() == RADIO && control(other).action.get() == control(object).action.get() {
            set_state_only(other, core::ptr::null(), 0);
        }
    }
}
/// As if it were pressed and let go.
fn press(object: Id) {
    objc::retain(object);
    match button(object).kind.get() {
        RADIO => {
            set_state_only(object, core::ptr::null(), 1);
            only_one(object);
        }
        // Those that only do something stay as they are.
        0 | 5 | 7 => {}
        _ => send!(object, "setNextState"; ()),
    }
    act(object);
    objc::release(object);
}
extern "C" fn button_pressed(object: Id, _: Sel, event: Id) {
    if control(object).enabled.get() && held(object, event) {
        press(object);
    }
}
extern "C" fn button_click(object: Id, _: Sel, _: Id) {
    if control(object).enabled.get() {
        press(object);
    }
}
extern "C" fn button_typed(object: Id, _: Sel, event: Id) {
    if event::event(event).plain_is(' ') && control(object).enabled.get() {
        press(object);
    } else {
        send!(send!(object, "nextResponder"), "keyDown:", event; ());
    }
}
/// It is pressed by a key of its own.
extern "C" fn button_key(object: Id, _: Sel, event: Id) -> bool {
    let (it, its) = (button(object), event::event(event));
    let wanted = text::units(it.key.get());
    if wanted.is_empty() || !control(object).enabled.get() || view(object).hidden.get() {
        return false;
    }
    let written = text::units(its.plain.get());
    let held = its.flags.get() & event::ALL;
    // The other Enter is one too.
    let same = written == wanted || wanted == [13] && written == [3];
    if same && held == it.keys.get() & event::ALL {
        press(object);
        return true;
    }
    false
}
/// The size of what is drawn, for buttons with a picture.
fn image_size(image: Id) -> Size {
    if image.is_null() { Size::default() } else { colour::image_size(image, core::ptr::null()) }
}
fn title_size(object: Id) -> Size {
    let styled = button(object).styled.get();
    if styled.is_null() {
        let units = text::units(button(object).title.get());
        let count = units.len();
        letters::lay(&units, &[(count, letters::looks(font_of(object, core::ptr::null()), null_mut(), letters::paragraph(0, 2)))], 1e7).size()
    } else {
        letters::lay_styled(styled, 1e7).size()
    }
}
extern "C" fn button_size(object: Id, _: Sel) -> Size {
    let it = button(object);
    let (words, image) = (title_size(object), image_size(it.image.get()));
    let words = if it.place.get() == 1 || text::units(title(object, core::ptr::null())).is_empty() { Size::default() } else { words };
    let gap = if words.width > 0. && image.width > 0. { 4. } else { 0. };
    let inner = match it.place.get() {
        4..=6 => Size { width: words.width.max(image.width), height: words.height + image.height + gap },
        _ => Size { width: words.width + image.width + gap, height: words.height.max(image.height) },
    };
    if is_marked(object) {
        return Size { width: inner.width + if words.width > 0. { 22. } else { 16. }, height: inner.height.max(18.) };
    }
    if !it.bordered.get() {
        return inner;
    }
    // The round one with a question mark, and arrows, have a size of their own.
    match it.bezel.get() {
        9 => Size { width: 22., height: 22. },
        5 => Size { width: 14., height: 14. },
        _ => Size { width: inner.width + 26., height: inner.height.max(16.) + 6. },
    }
}
extern "C" fn button_draw(object: Id, _: Sel, _: Rect) {
    let (it, all) = (button(object), control(object));
    if it.clear.get() {
        return;
    }
    let r = view::area(object);
    let (good, down) = (all.enabled.get(), all.down.get());
    let mut ink = colour::ink(if good { look::TEXT } else { look::FAINT });
    let mut inner = r;
    if is_marked(object) {
        let y = libm::floor((r.size.height - 15.) / 2.);
        mark(Rect::new(0., y, 15., 15.), it.kind.get() == RADIO, it.state.get(), good, down);
        ring(object, Rect::new(0., y, 15., 15.), if it.kind.get() == RADIO { 7. } else { 4. });
        inner = Rect::new(21., 0., (r.size.width - 21.).max(0.), r.size.height);
    } else if it.bordered.get() {
        if it.bezel.get() == 5 {
            // An arrow that shows whether what is below it is open.
            let (x, y) = (r.size.width / 2., r.size.height / 2.);
            let points = if it.state.get() == 1 { [(x - 4., y - 2.), (x, y + 2.), (x + 4., y - 2.)] } else { [(x - 2., y - 4.), (x + 2., y), (x - 2., y + 4.)] };
            return colour::line(&colour::lines(&points), ink, 1.6);
        }
        let is_first = text::units(it.key.get()) == [13] && good;
        let on = it.state.get() == 1 && !matches!(it.kind.get(), 0 | 5 | 7);
        let round = if it.bezel.get() == 9 { r.size.height / 2. } else { 5. };
        let high = r.size.height.min(if matches!(it.bezel.get(), 1 | 12) { 26. } else { r.size.height });
        let r = Rect::new(r.at.x + 1., libm::floor((r.size.height - high) / 2.) + 1., r.size.width - 2., high - 2.);
        plate(r, round, is_first || on, good, down);
        ring(object, r.within(-1., -1.), round + 1.);
        if is_first || on {
            ink = colour::ink(look::ON);
        }
        if it.bezel.get() == 9 {
            return draw_text("?", font_of(object, core::ptr::null()), ink, r, Align::Middle);
        }
        inner = r.within(5., 0.);
    }
    let image = if it.state.get() == 1 && !it.other_image.get().is_null() { it.other_image.get() } else { it.image.get() };
    let title = if it.state.get() == 1 && !text::units(it.other.get()).is_empty() && !matches!(it.kind.get(), 0 | 5 | 7) { it.other.get() } else { title(object, core::ptr::null()) };
    let units = if it.place.get() == 1 { Vec::new() } else { text::units(title) };
    let mut size = image_size(image);
    if size.width > inner.size.width || size.height > inner.size.height {
        let by = (inner.size.width / size.width).min(inner.size.height / size.height);
        size = Size { width: size.width * by, height: size.height * by };
    }
    if !image.is_null() {
        let words = if units.is_empty() { Size::default() } else { title_size(object) };
        let alpha = if good { 1. } else { 0.4 };
        let middle = inner.at.y + (inner.size.height - size.height) / 2.;
        let place = match it.place.get() {
            // Right of the title, below it, above it, and over it.
            3 => {
                let x = inner.at.x + (inner.size.width + words.width + 4. - size.width) / 2.;
                inner.size.width = x - inner.at.x - 4. + (inner.at.x + (inner.size.width - size.width - 4. - words.width) / 2. - inner.at.x).max(0.);
                Point { x, y: middle }
            }
            4 | 5 => {
                let above = it.place.get() == 5;
                let all = size.height + words.height + 2.;
                let top = inner.at.y + (inner.size.height - all) / 2.;
                let y = if above { top } else { top + words.height + 2. };
                inner = Rect::new(inner.at.x, if above { top + size.height + 2. } else { top }, inner.size.width, words.height);
                Point { x: inner.at.x + (inner.size.width - size.width) / 2., y }
            }
            _ if units.is_empty() || it.place.get() == 6 => Point { x: inner.at.x + (inner.size.width - size.width) / 2., y: middle },
            _ => {
                let x = (inner.at.x + (inner.size.width - size.width - 4. - words.width) / 2.).max(inner.at.x);
                inner = Rect::new(x + size.width + 4., inner.at.y, inner.right() - x - size.width - 4., inner.size.height);
                all.align.get();
                colour::image_put(image, Rect { at: Point { x: libm::round(x), y: libm::round(middle) }, size }, alpha);
                return draw_title(object, &units, ink, inner, 0);
            }
        };
        colour::image_put(image, Rect { at: Point { x: libm::round(place.x), y: libm::round(place.y) }, size }, alpha);
    }
    let side = match all.align.get() {
        4 if is_marked(object) => 0,
        4 => 2,
        other => other,
    };
    draw_title(object, &units, ink, inner, side);
}
fn draw_title(object: Id, units: &[u16], ink: Colour, r: Rect, align: usize) {
    let styled = button(object).styled.get();
    if styled.is_null() {
        return draw_units(units, font_of(object, core::ptr::null()), ink, r, align, 4);
    }
    if let Some((context, flipped)) = draw::current() {
        let laid = letters::lay_styled(styled, r.size.width);
        let size = laid.size();
        let x = if align == 2 { r.at.x + ((r.size.width - size.width) / 2.).max(0.) } else { r.at.x };
        laid.draw(context, Point { x, y: r.at.y + (r.size.height - size.height) / 2. }, flipped, ink);
    }
}
/// The face of a button.
pub fn plate(r: Rect, round: f64, strong: bool, good: bool, down: bool) {
    let shape = colour::round(r, round);
    colour::fill(&colour::round(r.moved(0., 1.), round), Colour::new(0., 0., 0., 0.08));
    let face = match (strong, down) {
        (true, false) => colour::ink(look::ACCENT),
        (true, true) => colour::ink(look::PRESSED),
        (false, true) => colour::ink(look::DOWN),
        _ => colour::ink(if good { look::BUTTON } else { look::DULL }),
    };
    colour::fill(&shape, face);
    colour::line(&colour::round(r.within(0.5, 0.5), round - 0.5), if strong { colour::ink(look::PRESSED) } else { colour::ink(look::EDGE) }, 1.);
}
/// A box or a circle that is on, off, or neither.
fn mark(r: Rect, round: bool, state: isize, good: bool, down: bool) {
    let shape = if round { r.size.width / 2. } else { 3.5 };
    plate(r, shape, state != 0 && good, good, down);
    let ink = colour::ink(if good { look::ON } else { look::FAINT });
    let (x, y) = (r.at.x, r.at.y);
    if state == 0 {
    } else if round {
        colour::fill(&colour::oval(r.within(4.5, 4.5)), ink);
    } else if state < 0 {
        colour::line(&colour::lines(&[(x + 4., y + 7.5), (x + 11., y + 7.5)]), ink, 2.);
    } else {
        colour::line(&colour::lines(&[(x + 3.5, y + 7.8), (x + 6.5, y + 10.8), (x + 11.5, y + 4.2)]), ink, 1.9);
    }
}

// Buttons with a menu.

fn pop(object: Id) -> &'static PopUp {
    kept::<PopUp>(object)
}
extern "C" fn pop_init_plain(object: Id, _: Sel, r: Rect) -> Id {
    send!(object, "initWithFrame:pullsDown:", r, false)
}
extern "C" fn pop_init(object: Id, name: Sel, r: Rect, pulls: bool) -> Id {
    let object = init_frame(object, name, r);
    pop(object).pulls.set(pulls);
    pop_set_menu(object, name, menu::new_menu(""));
    object
}
extern "C" fn pop_menu(object: Id, _: Sel) -> Id {
    pop(object).menu.get()
}
extern "C" fn pop_set_menu(object: Id, name: Sel, new: Id) {
    let it = pop(object);
    if !it.menu.get().is_null() {
        menu::set_owner(it.menu.get(), null_mut());
    }
    it.menu.set(new);
    if !new.is_null() {
        menu::set_owner(new, object);
    }
    it.chosen.set(null_mut());
    pop_begin(object, name);
}
extern "C" fn pop_end(object: Id, name: Sel) {
    // Others may have its menu still.
    if !pop(object).menu.get().is_null() {
        menu::set_owner(pop(object).menu.get(), null_mut());
    }
    objc::plain_dealloc(object, name);
}
/// Something is always chosen, if there is anything.
fn pop_begin(object: Id, name: Sel) {
    let it = pop(object);
    let all = menu::items(it.menu.get());
    if !all.contains(&it.chosen.get()) {
        pop_choose(object, name, all.first().copied().unwrap_or(null_mut()));
    }
    changed(object);
}
props! { PopUp;
    pop_pulls pop_set_pulls pulls bool;
}
extern "C" fn pop_by_itself(object: Id, _: Sel, is: bool) {
    send!(pop(object).menu.get(), "setAutoenablesItems:", is; ());
}
extern "C" fn pop_add(object: Id, name: Sel, title: Id) {
    let count = pop_count(object, name);
    pop_insert(object, name, title, count);
}
extern "C" fn pop_add_all(object: Id, name: Sel, all: Id) {
    list::items(all).into_iter().for_each(|title| pop_add(object, name, title));
}
extern "C" fn pop_insert(object: Id, name: Sel, title: Id, at: isize) {
    // There is one of each name only.
    pop_remove(object, name, title);
    let new = menu::new_item(title, core::ptr::null(), null_mut());
    send!(pop(object).menu.get(), "insertItem:atIndex:", new, at.max(0) as usize; ());
    pop_begin(object, name);
}
extern "C" fn pop_remove(object: Id, name: Sel, title: Id) {
    let at = pop_index_titled(object, name, title);
    if at >= 0 {
        pop_remove_at(object, name, at as usize);
    }
}
extern "C" fn pop_remove_at(object: Id, name: Sel, at: usize) {
    send!(pop(object).menu.get(), "removeItemAtIndex:", at; ());
    pop_begin(object, name);
}
extern "C" fn pop_remove_all(object: Id, name: Sel) {
    send!(pop(object).menu.get(), "removeAllItems"; ());
    pop_begin(object, name);
}
extern "C" fn pop_items(object: Id, _: Sel) -> Id {
    list::make(&menu::items(pop(object).menu.get()))
}
extern "C" fn pop_count(object: Id, _: Sel) -> isize {
    menu::items(pop(object).menu.get()).len() as isize
}
extern "C" fn pop_at(object: Id, _: Sel, at: usize) -> Id {
    menu::items(pop(object).menu.get()).get(at).copied().unwrap_or(null_mut())
}
extern "C" fn pop_titled(object: Id, _: Sel, title: Id) -> Id {
    send!(pop(object).menu.get(), "itemWithTitle:", title)
}
extern "C" fn pop_last(object: Id, _: Sel) -> Id {
    menu::items(pop(object).menu.get()).last().copied().unwrap_or(null_mut())
}
extern "C" fn pop_titles(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = menu::items(pop(object).menu.get()).into_iter().map(|one| text::make(&menu::item_text(one))).collect();
    list::make(&all)
}
extern "C" fn pop_title_at(object: Id, name: Sel, at: usize) -> Id {
    text::make(&menu::item_text(pop_at(object, name, at)))
}
extern "C" fn pop_index(object: Id, name: Sel, one: Id) -> isize {
    menu::index(pop(object).menu.get(), name, one)
}
extern "C" fn pop_index_titled(object: Id, name: Sel, title: Id) -> isize {
    menu::index_titled(pop(object).menu.get(), name, title)
}
extern "C" fn pop_index_tagged(object: Id, name: Sel, tag: isize) -> isize {
    menu::index_tagged(pop(object).menu.get(), name, tag)
}
extern "C" fn pop_index_object(object: Id, name: Sel, wanted: Id) -> isize {
    menu::index_object(pop(object).menu.get(), name, wanted)
}
extern "C" fn pop_choose(object: Id, _: Sel, one: Id) {
    let it = pop(object);
    let old = it.chosen.get();
    if old != one {
        menu::set_state(old, 0);
        it.chosen.set(one);
        if !it.pulls.get() {
            menu::set_state(one, 1);
        }
        changed(object);
    }
}
extern "C" fn pop_choose_at(object: Id, name: Sel, at: isize) {
    let one = if at < 0 { null_mut() } else { pop_at(object, name, at as usize) };
    pop_choose(object, name, one);
}
extern "C" fn pop_choose_titled(object: Id, name: Sel, title: Id) {
    let at = pop_index_titled(object, name, title);
    pop_choose_at(object, name, at);
}
extern "C" fn pop_choose_tagged(object: Id, name: Sel, tag: isize) -> bool {
    let at = pop_index_tagged(object, name, tag);
    if at >= 0 {
        pop_choose_at(object, name, at);
    }
    at >= 0
}
extern "C" fn pop_chosen(object: Id, _: Sel) -> Id {
    pop(object).chosen.get()
}
extern "C" fn pop_chosen_at(object: Id, name: Sel) -> isize {
    let chosen = pop(object).chosen.get();
    if chosen.is_null() { -1 } else { pop_index(object, name, chosen) }
}
extern "C" fn pop_value(object: Id, name: Sel) -> Id {
    number::whole(pop_chosen_at(object, name) as i64)
}
extern "C" fn pop_chosen_title(object: Id, _: Sel) -> Id {
    text::make(&menu::item_text(pop(object).chosen.get()))
}
extern "C" fn pop_chosen_tag(object: Id, _: Sel) -> isize {
    menu::tag_of(pop(object).chosen.get())
}
extern "C" fn pop_title(object: Id, name: Sel) -> Id {
    // One that pulls down always shows its first item.
    if pop(object).pulls.get() { pop_title_at(object, name, 0) } else { pop_chosen_title(object, name) }
}
extern "C" fn pop_set_title(object: Id, name: Sel, title: Id) {
    let mut at = pop_index_titled(object, name, title);
    if at < 0 {
        pop_add(object, name, title);
        at = pop_count(object, name) - 1;
    }
    pop_choose_at(object, name, at);
}
/// Something of a control's own menu was chosen.
pub fn chosen_in_menu(owner: Id, one: Id) {
    if objc::is_kind(owner, objc::class("NSPopUpButton")) {
        pop_choose(owner, core::ptr::null(), one);
        let objects = pop(owner).of.get();
        if !objects.is_null() {
            kept::<Objects>(objects).chosen.set(pop_chosen_at(owner, core::ptr::null()));
        }
        if menu::action_of(one).0.is_null() {
            act(owner);
        }
    } else {
        super::field::chosen_in_menu(owner, one);
    }
}
fn pop_open(object: Id) {
    if !control(object).enabled.get() {
        return;
    }
    let it = pop(object);
    let r = view::to_window(object).of_rect(view::area(object));
    let now = if it.pulls.get() { None } else { usize::try_from(pop_chosen_at(object, core::ptr::null())).ok() };
    app::say_to(null_mut(), "", "NSPopUpButtonWillPopUpNotification", object);
    menu::choose_from(it.menu.get(), view(object).window.get(), Point { x: r.at.x, y: r.at.y }, r.size.width, now);
}
extern "C" fn pop_pressed(object: Id, _: Sel, _: Id) {
    pop_open(object);
}
extern "C" fn pop_click(object: Id, _: Sel, _: Id) {
    pop_open(object);
}
extern "C" fn pop_typed(object: Id, _: Sel, event: Id) {
    let it = event::event(event);
    if it.plain_is(' ') || it.plain_is('\u{f701}') || it.plain_is('\u{f700}') {
        pop_open(object);
    } else {
        send!(send!(object, "nextResponder"), "keyDown:", event; ());
    }
}
extern "C" fn pop_size(object: Id, _: Sel) -> Size {
    let font = font_of(object, core::ptr::null());
    let wide = menu::items(pop(object).menu.get()).into_iter().map(|one| text_width(&menu::item_text(one), font)).fold(20., f64::max);
    Size { width: libm::ceil(wide) + 38., height: 25. }
}
extern "C" fn pop_draw(object: Id, name: Sel, _: Rect) {
    let all = control(object);
    let r = view::area(object);
    let high = r.size.height.min(25.);
    let r = Rect::new(1., libm::floor((r.size.height - high) / 2.) + 1., r.size.width - 2., high - 2.);
    let good = all.enabled.get();
    if button(object).bordered.get() {
        plate(r, 5., false, good, all.down.get());
        ring(object, r.within(-1., -1.), 6.);
    }
    let ink = colour::ink(if good { look::TEXT } else { look::FAINT });
    draw_text(&text::shown(pop_title(object, name)), font_of(object, name), ink, Rect::new(r.at.x + 9., r.at.y, r.size.width - 30., r.size.height), Align::Left);
    let (x, y) = (r.right() - 11., r.at.y + r.size.height / 2.);
    if pop(object).pulls.get() {
        colour::line(&colour::lines(&[(x - 3.5, y - 1.5), (x, y + 2.), (x + 3.5, y - 1.5)]), ink, 1.5);
    } else {
        colour::line(&colour::lines(&[(x - 3., y - 2.5), (x, y - 5.5), (x + 3., y - 2.5)]), ink, 1.5);
        colour::line(&colour::lines(&[(x - 3., y + 2.5), (x, y + 5.5), (x + 3., y + 2.5)]), ink, 1.5);
    }
}
/// Its items are what a controller has.
extern "C" fn pop_bind(object: Id, _: Sel, what: Id, to: Id, path: Id, options: Id) {
    if !objc::is_kind(to, objc::class("NSArrayController")) {
        return bind::bind(object, what, to, path, options);
    }
    if text::shown(what).starts_with("content") {
        pop(object).of.set(to);
        kept::<Objects>(to).shown.borrow_mut().push(object as usize);
        pop_fill(object, to);
    }
}
extern "C" fn pop_unbind(object: Id, _: Sel, what: Id) {
    bind::unbind(object, what);
    let of = pop(object).of.get();
    if !of.is_null() && text::shown(what).starts_with("content") {
        kept::<Objects>(of).shown.borrow_mut().retain(|&one| one != object as usize);
        pop(object).of.set(null_mut());
    }
}
fn pop_fill(object: Id, of: Id) {
    let name = core::ptr::null();
    let now = pop_chosen_at(object, name);
    let own = pop(object).menu.get();
    send!(own, "removeAllItems"; ());
    let all = kept::<Objects>(of).all.borrow().clone();
    for one in &all {
        let title = if objc::is_kind(*one, objc::class("NSString")) { *one } else { send!(*one, "description") };
        send!(own, "addItem:", menu::new_item(title, core::ptr::null(), null_mut::<u8>()); ());
    }
    pop(object).chosen.set(null_mut());
    pop_choose_at(object, name, now.min(all.len() as isize - 1));
    changed(object);
}

// Lists that controls show.

#[derive(Default)]
struct Objects {
    all: RefCell<Vec<Id>>,
    shown: RefCell<Vec<usize>>,
    chosen: Cell<isize>,
}
impl Drop for Objects {
    fn drop(&mut self) {
        self.all.take().into_iter().for_each(objc::release);
    }
}
keeps!(Objects);
fn objects(object: Id) -> &'static Objects {
    kept::<Objects>(object)
}
fn objects_changed(object: Id) {
    for one in objects(object).shown.borrow().clone() {
        pop_fill(one as Id, object);
    }
}
extern "C" fn objects_init(object: Id, _: Sel) -> Id {
    objects(object).chosen.set(-1);
    object
}
extern "C" fn objects_with(object: Id, name: Sel, all: Id) -> Id {
    objects_init(object, name);
    objects_set(object, name, all);
    object
}
extern "C" fn objects_all(object: Id, _: Sel) -> Id {
    list::make(&objects(object).all.borrow())
}
extern "C" fn objects_set(object: Id, _: Sel, all: Id) {
    let new: Vec<Id> = list::items(all).into_iter().map(objc::retain).collect();
    objects(object).all.replace(new).into_iter().for_each(objc::release);
    objects_changed(object);
}
extern "C" fn objects_add(object: Id, name: Sel, new: Id) {
    let count = objects(object).all.borrow().len();
    objects_insert(object, name, new, count);
}
extern "C" fn objects_add_all(object: Id, name: Sel, all: Id) {
    list::items(all).into_iter().for_each(|one| objects_add(object, name, one));
}
extern "C" fn objects_insert(object: Id, _: Sel, new: Id, at: usize) {
    let mut all = objects(object).all.borrow_mut();
    let at = at.min(all.len());
    all.insert(at, objc::retain(new));
    drop(all);
    objects_changed(object);
}
extern "C" fn objects_remove(object: Id, name: Sel, old: Id) {
    let at = objects(object).all.borrow().iter().position(|&one| found::alike(one, old));
    if let Some(at) = at {
        objects_remove_at(object, name, at);
    }
}
extern "C" fn objects_remove_at(object: Id, name: Sel, at: usize) {
    let count = objects(object).all.borrow().len();
    if at >= count {
        found::out_of_bounds(object, name, at, count);
    }
    let old = objects(object).all.borrow_mut().remove(at);
    objc::release(old);
    objects_changed(object);
}
extern "C" fn objects_chosen(object: Id, _: Sel) -> isize {
    objects(object).chosen.get()
}
extern "C" fn objects_choose(object: Id, name: Sel, at: isize) -> bool {
    objects(object).chosen.set(at);
    for one in objects(object).shown.borrow().clone() {
        pop_choose_at(one as Id, name, at);
    }
    true
}

// Sliders and steppers.

fn slider(object: Id) -> &'static Slider {
    kept::<Slider>(object)
}
props! { Slider;
    least set_least_only least f64;
    most set_most_only most f64;
    marks set_marks marks isize;
    only_marks set_only_marks only_marks bool;
    mark_place set_mark_place mark_place usize;
    slider_kind set_slider_kind kind usize;
    set_up_ set_slider_up vertical bool;
    slider_other set_slider_other other f64;
    step set_step step f64;
    wraps set_wraps_round wraps bool;
}
extern "C" fn slider_up(object: Id, name: Sel) -> isize {
    let r = view::size(object);
    isize::from(set_up_(object, name) || r.height > r.width)
}
extern "C" fn set_least(object: Id, name: Sel, new: f64) {
    set_least_only(object, name, new);
    let now = real(object, name);
    set_within(object, name, now);
}
extern "C" fn set_most(object: Id, name: Sel, new: f64) {
    set_most_only(object, name, new);
    let now = real(object, name);
    set_within(object, name, now);
}
extern "C" fn set_within(object: Id, name: Sel, new: f64) {
    let it = slider(object);
    let new = new.min(it.most.get()).max(it.least.get());
    let new = if it.only_marks.get() { near_mark(object, name, new) } else { new };
    let old = control(object).value.get();
    if old.is_null() || send!(old, "doubleValue"; f64) != new {
        control(object).value.set(number::real(new));
        redraw(object);
    }
}
extern "C" fn set_whole_within(object: Id, _: Sel, new: isize) {
    send!(object, "setDoubleValue:", new as f64; ());
}
extern "C" fn set_int_within(object: Id, _: Sel, new: i32) {
    send!(object, "setDoubleValue:", f64::from(new); ());
}
extern "C" fn set_short_within(object: Id, _: Sel, new: f32) {
    send!(object, "setDoubleValue:", f64::from(new); ());
}
extern "C" fn mark_value(object: Id, _: Sel, n: isize) -> f64 {
    let it = slider(object);
    it.least.get() + (it.most.get() - it.least.get()) * n as f64 / (it.marks.get() - 1).max(1) as f64
}
extern "C" fn near_mark(object: Id, name: Sel, at: f64) -> f64 {
    let it = slider(object);
    if it.marks.get() < 2 || it.most.get() <= it.least.get() {
        return at;
    }
    let n = libm::round((at - it.least.get()) / (it.most.get() - it.least.get()) * (it.marks.get() - 1) as f64);
    mark_value(object, name, n as isize)
}
const KNOB: f64 = 16.;
extern "C" fn knob(_: Id, _: Sel) -> f64 {
    KNOB
}
fn new_slider_of(target: Id, action: Sel) -> Id {
    let new = objc::autorelease(objc::new("NSSlider"));
    control(new).target.set(target);
    control(new).action.set(action as usize);
    control(new).always.set(true);
    new
}
extern "C" fn new_slider(_: Id, _: Sel, target: Id, action: Sel) -> Id {
    new_slider_of(target, action)
}
extern "C" fn new_slider_with(_: Id, name: Sel, value: f64, least: f64, most: f64, target: Id, action: Sel) -> Id {
    let new = new_slider_of(target, action);
    set_least_only(new, name, least);
    set_most_only(new, name, most);
    set_within(new, name, value);
    new
}
extern "C" fn slider_size(object: Id, name: Sel) -> Size {
    let long = if slider(object).marks.get() > 0 { 26. } else { 20. };
    if slider(object).kind.get() == 1 {
        Size { width: 30., height: 30. }
    } else if slider_up(object, name) != 0 {
        Size { width: long, height: -1. }
    } else {
        Size { width: -1., height: long }
    }
}
fn slider_part(object: Id) -> f64 {
    let it = slider(object);
    let wide = it.most.get() - it.least.get();
    if wide <= 0. { 0. } else { ((real(object, core::ptr::null()) - it.least.get()) / wide).clamp(0., 1.) }
}
extern "C" fn slider_draw(object: Id, name: Sel, _: Rect) {
    let it = slider(object);
    let (size, part, good) = (view::size(object), slider_part(object), control(object).enabled.get());
    let fill = colour::ink(if good { look::ACCENT } else { look::FAINT });
    if it.kind.get() == 1 {
        let r = Rect::new((size.width - 26.) / 2., (size.height - 26.) / 2., 26., 26.);
        plate(r, 13., false, good, control(object).down.get());
        let by = core::f64::consts::TAU * part;
        let (x, y) = (r.at.x + 13. + 8. * libm::sin(by), r.at.y + 13. - 8. * libm::cos(by));
        colour::fill(&colour::oval(Rect::new(x - 2.5, y - 2.5, 5., 5.)), fill);
        return ring(object, r.within(-1., -1.), 14.);
    }
    let up = slider_up(object, name) != 0;
    let (long, wide) = if up { (size.height, size.width) } else { (size.width, size.height) };
    let marks = it.marks.get();
    let middle = libm::floor(wide / 2.) - if marks > 0 { 3. } else { 0. };
    let at = KNOB / 2. + (long - KNOB) * part;
    // Along it from its begin, and across it.
    let place = |along: f64, across: f64, l: f64, w: f64| if up { Rect::new(across, long - along - l, w, l) } else { Rect::new(along, across, l, w) };
    colour::fill(&colour::round(place(3., middle - 2., long - 6., 4.), 2.), colour::ink(look::TRACK));
    colour::fill(&colour::round(place(3., middle - 2., at - 3., 4.), 2.), fill);
    for n in 0..marks {
        let along = KNOB / 2. + (long - KNOB) * n as f64 / (marks - 1).max(1) as f64;
        colour::fill(&colour::rect(place(along - 0.5, middle + 10., 1., 5.)), colour::ink(look::QUIET));
    }
    let r = place(at - KNOB / 2., middle - KNOB / 2., KNOB, KNOB);
    colour::fill(&colour::oval(r.moved(0., 1.)), Colour::new(0., 0., 0., 0.12));
    colour::fill(&colour::oval(r), colour::ink(if control(object).down.get() { look::KNOB_DOWN } else { look::KNOB }));
    colour::line(&colour::oval(r.within(0.5, 0.5)), colour::ink(look::EDGE), 1.);
    ring(object, r.within(-1., -1.), KNOB / 2.);
}
fn slider_go(object: Id, at: Point) {
    let it = slider(object);
    let size = view::size(object);
    let part = if it.kind.get() == 1 {
        let by = libm::atan2(at.x - size.width / 2., size.height / 2. - at.y) / core::f64::consts::TAU;
        if by < 0. { by + 1. } else { by }
    } else if slider_up(object, core::ptr::null()) != 0 {
        (size.height - at.y - KNOB / 2.) / (size.height - KNOB).max(1.)
    } else {
        (at.x - KNOB / 2.) / (size.width - KNOB).max(1.)
    };
    slider_to(object, it.least.get() + (it.most.get() - it.least.get()) * part.clamp(0., 1.));
}
/// Go there and tell of it, if that is another place.
fn slider_to(object: Id, value: f64) {
    let before = real(object, core::ptr::null());
    set_within(object, core::ptr::null(), value);
    if real(object, core::ptr::null()) != before && control(object).always.get() {
        act(object);
    }
}
extern "C" fn slider_pressed(object: Id, _: Sel, event: Id) {
    let all = control(object);
    if !all.enabled.get() {
        return;
    }
    all.down.set(true);
    slider_go(object, view::place_of(object, event));
    app::follow(|event| {
        slider_go(object, view::place_of(object, event));
        true
    });
    all.down.set(false);
    redraw(object);
    if !all.always.get() {
        act(object);
    }
}
fn slider_step(object: Id, up: bool) {
    let it = slider(object);
    let wide = it.most.get() - it.least.get();
    let by = if it.only_marks.get() && it.marks.get() > 1 { wide / (it.marks.get() - 1) as f64 } else { (wide / 20.).max(if wide >= 20. { 1. } else { 0. }) };
    let now = real(object, core::ptr::null());
    set_within(object, core::ptr::null(), if up { now + by } else { now - by });
    if real(object, core::ptr::null()) != now {
        act(object);
    }
}
extern "C" fn slider_typed(object: Id, _: Sel, event: Id) {
    match event::event(event).plain_char() {
        Some('\u{f700}' | '\u{f703}') => slider_step(object, true),
        Some('\u{f701}' | '\u{f702}') => slider_step(object, false),
        _ => send!(send!(object, "nextResponder"), "keyDown:", event; ()),
    }
}
extern "C" fn slider_turned(object: Id, _: Sel, event: Id) {
    // The wheel is for what is around it.
    send!(send!(object, "nextResponder"), "scrollWheel:", event; ());
}

extern "C" fn stepper_size(_: Id, _: Sel) -> Size {
    Size { width: 17., height: 25. }
}
extern "C" fn stepper_draw(object: Id, _: Sel, _: Rect) {
    let size = view::size(object);
    let good = control(object).enabled.get();
    let r = Rect::new((size.width - 15.) / 2., (size.height - 23.) / 2., 15., 23.);
    plate(r, 5., false, good, false);
    let half = slider(object).half.get();
    if half != 0 {
        let y = if half > 0 { r.at.y } else { r.at.y + 11.5 };
        colour::fill(&colour::round(Rect::new(r.at.x + 1., y + 1., 13., 9.5), 4.), colour::ink(look::TRACK));
    }
    let ink = colour::ink(if good { look::TEXT } else { look::FAINT });
    let (x, y) = (r.at.x + 7.5, r.at.y);
    colour::line(&colour::lines(&[(x - 3., y + 7.5), (x, y + 4.5), (x + 3., y + 7.5)]), ink, 1.4);
    colour::line(&colour::lines(&[(x - 3., y + 15.5), (x, y + 18.5), (x + 3., y + 15.5)]), ink, 1.4);
    ring(object, r.within(-1., -1.), 6.);
}
fn stepper_step(object: Id, up: bool) {
    let it = slider(object);
    let (least, most, now) = (it.least.get(), it.most.get(), real(object, core::ptr::null()));
    let new = if up { now + it.step.get() } else { now - it.step.get() };
    let new = if !it.wraps.get() {
        new
    } else if new > most {
        least
    } else if new < least {
        most
    } else {
        new
    };
    set_within(object, core::ptr::null(), new);
    act(object);
}
extern "C" fn stepper_pressed(object: Id, _: Sel, event: Id) {
    if !control(object).enabled.get() {
        return;
    }
    let up = view::place_of(object, event).y < view::size(object).height / 2.;
    slider(object).half.set(if up { 1 } else { -1 });
    redraw(object);
    stepper_step(object, up);
    // It goes on while it is held.
    let mut next = found::dates::right_now() + 0.4;
    loop {
        let event = app::next(1 << event::UP | 1 << event::DRAGGED, next, true);
        if event.is_null() {
            stepper_step(object, up);
            next = found::dates::right_now() + 0.08;
        } else if event::event(event).kind.get() == event::UP {
            break;
        }
    }
    slider(object).half.set(0);
    redraw(object);
}
extern "C" fn stepper_typed(object: Id, _: Sel, event: Id) {
    match event::event(event).plain_char() {
        Some('\u{f700}') => stepper_step(object, true),
        Some('\u{f701}') => stepper_step(object, false),
        _ => send!(send!(object, "nextResponder"), "keyDown:", event; ()),
    }
}

// How far something is.

fn bar(object: Id) -> &'static Bar {
    kept::<Bar>(object)
}
props! { Bar;
    bar_least set_bar_least least f64;
    bar_most set_bar_most most f64;
    bar_now set_bar_now now f64;
    bar_unknown set_bar_unknown unknown bool;
    bar_style set_bar_style style usize;
    bar_size set_bar_size size usize;
    bar_hides set_bar_hides hides bool;
}
extern "C" fn bar_more(object: Id, name: Sel, by: f64) {
    let it = bar(object);
    set_bar_now(object, name, (it.now.get() + by).min(it.most.get()));
}
extern "C" fn bar_start(object: Id, _: Sel, _: Id) {
    let it = bar(object);
    if it.runs.replace(true) || view(object).window.get().is_null() {
        return;
    }
    bar_run(object);
}
fn bar_run(object: Id) {
    let timer = send!(objc::class("NSTimer").cast(), "scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:", 0.05f64, object, sel!("wolfStep:"), null_mut::<u8>(), true);
    bar(object).timer.set(timer);
    // A timer keeps whom it tells; this one ends with its window instead.
    redraw(object);
}
extern "C" fn bar_stop(object: Id, _: Sel, _: Id) {
    let it = bar(object);
    it.runs.set(false);
    bar_rest(object);
    redraw(object);
}
fn bar_rest(object: Id) {
    let it = bar(object);
    if !it.timer.get().is_null() {
        send!(it.timer.get(), "invalidate"; ());
        it.timer.set(null_mut());
    }
}
extern "C" fn bar_moved(object: Id, _: Sel) {
    let it = bar(object);
    if view(object).window.get().is_null() {
        bar_rest(object);
    } else if it.runs.get() && it.timer.get().is_null() {
        bar_run(object);
    }
}
extern "C" fn bar_step(object: Id, _: Sel, _: Id) {
    let it = bar(object);
    if it.unknown.get() {
        it.at.set(libm::fmod(it.at.get() + 0.03, 1.));
        redraw(object);
    }
}
extern "C" fn bar_own_size(object: Id, _: Sel) -> Size {
    let it = bar(object);
    let small = it.size.get() != 0;
    if it.style.get() == 1 {
        let one = if small { 16. } else { 32. };
        Size { width: one, height: one }
    } else {
        Size { width: -1., height: if small { 12. } else { 18. } }
    }
}
extern "C" fn bar_draw(object: Id, _: Sel, _: Rect) {
    let (it, size) = (bar(object), view::size(object));
    let wide = it.most.get() - it.least.get();
    let part = if wide <= 0. { 0. } else { ((it.now.get() - it.least.get()) / wide).clamp(0., 1.) };
    if it.style.get() == 1 {
        let half = size.width.min(size.height) / 2.;
        let (x, y) = (size.width / 2., size.height / 2.);
        if !it.unknown.get() {
            let mut path = wolfos_cocoa::path::Path::default();
            path.go(x, y);
            path.arc(Point { x, y }, half - 1., core::f64::consts::FRAC_PI_2, core::f64::consts::FRAC_PI_2 - core::f64::consts::TAU * part, true);
            path.close();
            colour::fill(&colour::oval(Rect::new(x - half + 1., y - half + 1., 2. * half - 2., 2. * half - 2.)), colour::ink(look::DOWN));
            return colour::fill(&path, colour::ink(look::ACCENT));
        }
        if !it.runs.get() && !it.hides.get() {
            return;
        }
        for n in 0..12 {
            let by = core::f64::consts::TAU * f64::from(n) / 12.;
            let age = libm::fmod(it.at.get() + 1. - f64::from(n) / 12., 1.);
            let (sin, cos) = (libm::sin(by), libm::cos(by));
            let path = colour::lines(&[(x + sin * half * 0.5, y + cos * half * 0.5), (x + sin * half * 0.85, y + cos * half * 0.85)]);
            colour::line(&path, Colour { alpha: 0.2 + 0.7 * (1. - age), ..colour::ink(look::QUIET) }, half * 0.16);
        }
        return;
    }
    let r = Rect::new(1., libm::floor((size.height - 6.) / 2.), size.width - 2., 6.);
    colour::fill(&colour::round(r, 3.), colour::ink(look::TRACK));
    if it.unknown.get() {
        let Some((context, _)) = draw::current() else { return };
        context.save();
        context.clip_to(&colour::round(r, 3.), false);
        let long = r.size.width * 0.3;
        let x = r.at.x + (r.size.width + long) * it.at.get() - long;
        colour::fill(&colour::round(Rect::new(x, r.at.y, long, 6.), 3.), colour::ink(look::ACCENT));
        context.restore();
    } else if part > 0. {
        colour::fill(&colour::round(Rect::new(r.at.x, r.at.y, (r.size.width * part).max(6.), 6.), 3.), colour::ink(look::ACCENT));
    }
}

// Colours.

fn well(object: Id) -> &'static Well {
    kept::<Well>(object)
}
extern "C" fn well_colour(object: Id, _: Sel) -> Id {
    let own = well(object).colour.get();
    if own.is_null() { colour::of(0xffffff) } else { own }
}
extern "C" fn well_set(object: Id, _: Sel, new: Id) {
    well(object).colour.set(new);
    redraw(object);
}
extern "C" fn well_take(object: Id, _: Sel, from: Id) {
    send!(object, "setColor:", send!(from, "color"); ());
}
extern "C" fn well_active(object: Id, _: Sel) -> bool {
    well(object).active.get()
}
/// It has the panel with all colours now.
extern "C" fn well_activate(object: Id, _: Sel, _: bool) {
    super::panel::colours_for(object);
    well(object).active.set(true);
    redraw(object);
}
extern "C" fn well_deactivate(object: Id, _: Sel) {
    if well(object).active.replace(false) {
        super::panel::colours_not_for(object);
        redraw(object);
    }
}
extern "C" fn well_bordered(object: Id, _: Sel) -> bool {
    !well(object).plain.get()
}
extern "C" fn well_set_bordered(object: Id, _: Sel, is: bool) {
    well(object).plain.set(!is);
    redraw(object);
}
extern "C" fn well_size(_: Id, _: Sel) -> Size {
    Size { width: 44., height: 24. }
}
extern "C" fn well_draw(object: Id, _: Sel, _: Rect) {
    let mut r = view::area(object);
    if !well(object).plain.get() {
        plate(r.within(1., 1.), 5., well(object).active.get(), control(object).enabled.get(), control(object).down.get());
        r = r.within(5., 5.);
    }
    send!(object, "drawWellInside:", r; ());
}
extern "C" fn well_inside(object: Id, name: Sel, r: Rect) {
    let ink = colour::colour(send!(object, "color"));
    let _ = name;
    if ink.alpha < 1. {
        colour::fill(&colour::rect(r), colour::ink(0xffffff));
        colour::fill(&colour::lines(&[(r.at.x, r.at.y), (r.right(), r.at.y), (r.at.x, r.top())]), colour::ink(0x000000));
    }
    colour::fill(&colour::rect(r), ink);
}
extern "C" fn well_pressed(object: Id, _: Sel, event: Id) {
    if control(object).enabled.get() && held(object, event) {
        if well(object).active.get() {
            send!(object, "deactivate"; ());
        } else {
            send!(object, "activate:", true; ());
        }
    }
}

// Pictures.

props! { Picture;
    scaling set_scaling scaling usize;
    picture_place set_picture_place place usize;
    picture_frame set_picture_frame frame usize;
}
holds! { Picture;
    picture set_picture image set;
}
extern "C" fn new_image_view(_: Id, name: Sel, image: Id) -> Id {
    let new = objc::autorelease(objc::new("NSImageView"));
    set_picture(new, name, image);
    size_to_fit(new, name);
    new
}
extern "C" fn picture_size(object: Id, _: Sel) -> Size {
    let image = kept::<Picture>(object).image.get();
    if image.is_null() { Size { width: -1., height: -1. } } else { image_size(image) }
}
extern "C" fn picture_draw(object: Id, _: Sel, _: Rect) {
    let it = kept::<Picture>(object);
    let (image, r) = (it.image.get(), view::area(object));
    if it.frame.get() != 0 {
        colour::line(&colour::rect(r.within(0.5, 0.5)), colour::ink(look::EDGE), 1.);
    }
    let own = image_size(image);
    if image.is_null() || own.width <= 0. || own.height <= 0. {
        return;
    }
    let by = (r.size.width / own.width).min(r.size.height / own.height);
    let size = match it.scaling.get() {
        1 => r.size,
        2 => own,
        3 => Size { width: own.width * by, height: own.height * by },
        _ => Size { width: own.width * by.min(1.), height: own.height * by.min(1.) },
    };
    // `NSImageAlignment`: the middle, then round from the top.
    let (x, y) = [(0.5, 0.5), (0.5, 0.), (0., 0.), (1., 0.), (0., 0.5), (0.5, 1.), (0., 1.), (1., 1.), (1., 0.5)][it.place.get().min(8)];
    let at = Point { x: libm::round((r.size.width - size.width) * x), y: libm::round((r.size.height - size.height) * y) };
    colour::image_put(image, Rect { at, size }, 1.);
}
/// How something is written for people, in one word.
pub fn shown(object: Id) -> String {
    if object.is_null() { String::new() } else { text::shown(send!(object, "description")) }
}
