//! Tables: rows of a data source in columns, with a view for each cell that
//! one sees or, if the program has none, its text.

use alloc::{collections::BTreeMap, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{
    Main, app, control,
    control::paint,
    event,
    event::{flag, kind},
    holders, layout, look, things,
    things::Side,
    view,
    view::{bounds_of, place_of, redraw},
    window,
};
use crate::{
    block,
    found::{Held, alike, list, note, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use wolfos_cocoa::{
    paint::Colour,
    places::Places,
    shape::{Point, Rect, Size},
};

struct Column {
    name: Held,
    title: Held,
    side: Cell<Side>,
    /// As it was set, and as it is with what is left of the room.
    width: Cell<f64>,
    now: Cell<f64>,
    least: Cell<f64>,
    most: Cell<f64>,
    hidden: Cell<bool>,
    still: Cell<bool>,
    resizing: Cell<usize>,
    table: Cell<usize>,
    head: Held,
    /// A field that has the looks of cells without a view.
    data: Held,
}
impl Default for Column {
    fn default() -> Self {
        Self {
            name: Held::default(),
            title: Held::default(),
            side: Cell::new(Side::Left),
            width: Cell::new(100.),
            now: Cell::new(100.),
            least: Cell::new(10.),
            most: Cell::new(10_000.),
            hidden: Cell::new(false),
            still: Cell::new(false),
            resizing: Cell::new(3),
            table: Cell::new(0),
            head: Held::default(),
            data: Held::default(),
        }
    }
}
keeps!(Column);
struct Table {
    columns: RefCell<Vec<Id>>,
    source: Cell<usize>,
    delegate: Cell<usize>,
    head: Held,
    height: Cell<f64>,
    gap: Cell<Size>,
    /// The rows that have a view now.
    rows: RefCell<BTreeMap<usize, Id>>,
    /// Views of cells that are not seen any more, for others of their name.
    spare: RefCell<Vec<Id>>,
    count: Cell<usize>,
    /// Where each row begins, and the end, if they are not all as high.
    tops: RefCell<Vec<f64>>,
    /// The source was not asked since it changed.
    stale: Cell<bool>,
    chosen: RefCell<Places>,
    /// Where choosing several begins and ends.
    ends: Cell<(usize, usize)>,
    several: Cell<bool>,
    needs_one: Cell<bool>,
    stripes: Cell<bool>,
    unmarked: Cell<bool>,
    grid: Cell<usize>,
    grid_colour: Held,
    back: Held,
    double: Cell<usize>,
    clicked: Cell<(i64, i64)>,
    fixed_columns: Cell<bool>,
    fixed_order: Cell<bool>,
    tiles: Cell<bool>,
    fills: Cell<bool>,
}
impl Default for Table {
    fn default() -> Self {
        Self {
            columns: RefCell::default(),
            source: Cell::new(0),
            delegate: Cell::new(0),
            head: Held::default(),
            height: Cell::new(17.),
            gap: Cell::new(Size { width: 3., height: 2. }),
            rows: RefCell::default(),
            spare: RefCell::default(),
            count: Cell::new(0),
            tops: RefCell::default(),
            stale: Cell::new(true),
            chosen: RefCell::default(),
            ends: Cell::new((0, 0)),
            several: Cell::new(false),
            needs_one: Cell::new(false),
            stripes: Cell::new(false),
            unmarked: Cell::new(false),
            grid: Cell::new(0),
            grid_colour: Held::default(),
            back: Held::default(),
            double: Cell::new(0),
            clicked: Cell::new((-1, -1)),
            fixed_columns: Cell::new(false),
            fixed_order: Cell::new(false),
            tiles: Cell::new(false),
            fills: Cell::new(false),
        }
    }
}
keeps!(Table);
#[derive(Default)]
struct Row {
    table: Cell<usize>,
    n: Cell<usize>,
    /// One for each column, or null.
    cells: RefCell<Vec<Id>>,
    back: Held,
    chosen: Cell<bool>,
}
keeps!(Row);
/// Neither is held: they are in it.
#[derive(Default)]
struct Parts {
    text: Cell<usize>,
    image: Cell<usize>,
    value: Held,
    style: Cell<usize>,
}
keeps!(Parts);
#[derive(Default)]
struct Head(Cell<usize>);
keeps!(Head);

pub const CLASSES: &[Own] = &[
    Own { name: "NSTableColumn", parent: "NSObject", keeps: keeping::<Column>(), does: does! {
        "init" column_init_plain; "initWithIdentifier:" column_init; "identifier" column_name; "setIdentifier:" column_set_name; "title" column_title; "setTitle:" column_set_title;
        "stringValue" column_title; "setStringValue:" column_set_title; "alignment" column_side; "setAlignment:" column_set_side; "headerCell" column_head; "width" column_width;
        "setWidth:" column_set_width; "minWidth" column_least; "setMinWidth:" column_set_least; "maxWidth" column_most; "setMaxWidth:" column_set_most; "isHidden" column_hidden;
        "setHidden:" column_set_hidden; "isEditable" column_edits; "setEditable:" column_set_edits; "resizingMask" column_resizing; "setResizingMask:" column_set_resizing; "tableView" column_table;
        "dataCell" column_data; "dataCellForRow:" column_data; "setHeaderToolTip:" super::ignored; "sizeToFit" column_fit; "sortDescriptorPrototype" super::nil;
    }, class_does: &[] },
    Own { name: "NSTableHeaderView", parent: "NSView", keeps: keeping::<Head>(), does: does! {
        "isFlipped" super::yes; "tableView" head_table; "setTableView:" head_set_table; "headerRectOfColumn:" head_rect; "columnAtPoint:" head_at; "drawRect:" head_draw; "mouseDown:" head_press;
    }, class_does: &[] },
    Own { name: "NSTableCellView", parent: "NSView", keeps: keeping::<Parts>(), does: does! {
        "textField" cell_text; "setTextField:" cell_set_text; "imageView" cell_image; "setImageView:" cell_set_image; "objectValue" cell_value; "setObjectValue:" cell_set_value;
        "backgroundStyle" cell_style; "setBackgroundStyle:" cell_set_style; "setRowSizeStyle:" super::ignored; "prepareForReuse" block::nothing;
    }, class_does: &[] },
    Own { name: "NSTableRowView", parent: "NSView", keeps: keeping::<Row>(), does: does! {
        "isFlipped" super::yes; "dealloc" row_end; "isSelected" row_chosen; "setSelected:" row_set_chosen; "backgroundColor" row_back; "setBackgroundColor:" row_set_back;
        "viewAtColumn:" row_cell; "numberOfColumns" row_count; "drawRect:" row_draw; "drawBackgroundInRect:" row_draw_back; "drawSelectionInRect:" row_draw_chosen;
        "drawSeparatorInRect:" row_draw_line; "isEmphasized" row_has_keys; "setEmphasized:" super::ignored; "selectionHighlightStyle" row_marks; "setSelectionHighlightStyle:" super::ignored;
        "isGroupRowStyle" super::no; "setGroupRowStyle:" super::ignored; "prepareForReuse" block::nothing;
    }, class_does: &[] },
    Own { name: "NSTableView", parent: "NSControl", keeps: keeping::<Table>(), does: does! {
        "initWithFrame:" init; "dealloc" end; "isFlipped" super::yes; "acceptsFirstResponder" control::is_on; "becomeFirstResponder" keys_changed; "resignFirstResponder" keys_changed;
        "dataSource" source; "setDataSource:" set_source; "delegate" delegate; "setDelegate:" set_delegate; "addTableColumn:" add_column; "removeTableColumn:" remove_column;
        "moveColumn:toColumn:" move_column; "tableColumns" columns; "numberOfColumns" column_count; "tableColumnWithIdentifier:" column_named; "columnWithIdentifier:" column_place;
        "numberOfRows" count; "reloadData" reload; "reloadDataForRowIndexes:columnIndexes:" reload_some; "noteNumberOfRowsChanged" recount; "noteHeightOfRowsWithIndexesChanged:" remeasure;
        "beginUpdates" block::nothing; "endUpdates" block::nothing; "insertRowsAtIndexes:withAnimation:" insert_rows; "removeRowsAtIndexes:withAnimation:" remove_rows;
        "moveRowAtIndex:toIndex:" move_row; "headerView" head; "setHeaderView:" set_head; "cornerView" super::nil; "setCornerView:" super::ignored; "rowHeight" height; "setRowHeight:" set_height;
        "intercellSpacing" gap; "setIntercellSpacing:" set_gap; "rowSizeStyle" zero; "setRowSizeStyle:" super::ignored; "effectiveRowSizeStyle" zero;
        "allowsMultipleSelection" several; "setAllowsMultipleSelection:" set_several; "allowsEmptySelection" may_be_none; "setAllowsEmptySelection:" set_may_be_none;
        "allowsColumnSelection" super::no; "setAllowsColumnSelection:" super::ignored; "allowsColumnReordering" reorders; "setAllowsColumnReordering:" set_reorders;
        "allowsColumnResizing" resizes; "setAllowsColumnResizing:" set_resizes; "allowsTypeSelect" super::no; "setAllowsTypeSelect:" super::ignored;
        "usesAlternatingRowBackgroundColors" stripes; "setUsesAlternatingRowBackgroundColors:" set_stripes; "selectionHighlightStyle" marks; "setSelectionHighlightStyle:" set_marks;
        "gridStyleMask" grid; "setGridStyleMask:" set_grid; "gridColor" grid_colour; "setGridColor:" set_grid_colour; "backgroundColor" back; "setBackgroundColor:" set_back;
        "columnAutoresizingStyle" last_only; "setColumnAutoresizingStyle:" super::ignored; "setAutosaveName:" super::ignored; "setAutosaveTableColumns:" super::ignored;
        "setDraggingDestinationFeedbackStyle:" super::ignored; "setDraggingSourceOperationMask:forLocal:" ignored_two; "setVerticalMotionCanBeginDrag:" super::ignored;
        "setFloatsGroupRows:" super::ignored; "sortDescriptors" no_items; "setSortDescriptors:" super::ignored;
        "doubleAction" double; "setDoubleAction:" set_double; "clickedRow" clicked_row; "clickedColumn" clicked_column; "selectedRow" chosen_row; "selectedRowIndexes" chosen_rows;
        "numberOfSelectedRows" chosen_count; "isRowSelected:" is_chosen; "selectRowIndexes:byExtendingSelection:" choose; "deselectRow:" unchoose; "selectAll:" choose_all; "deselectAll:" choose_none;
        "selectedColumn" none_chosen; "numberOfSelectedColumns" zero; "scrollRowToVisible:" show_row; "scrollColumnToVisible:" show_column; "rectOfRow:" row_rect; "rectOfColumn:" column_rect;
        "frameOfCellAtColumn:row:" cell_rect; "rowAtPoint:" row_at_point; "columnAtPoint:" column_at_point; "rowsInRect:" rows_in; "rowForView:" row_for; "columnForView:" column_for;
        "rowViewAtRow:makeIfNecessary:" row_view; "viewAtColumn:row:makeIfNecessary:" cell_view; "makeViewWithIdentifier:owner:" spare_view; "enumerateAvailableRowViewsUsingBlock:" each_row;
        "tile" tile_now; "sizeToFit" fit_columns; "sizeLastColumnToFit" tile_now; "drawRect:" draw; "drawBackgroundInClipRect:" draw_back; "drawGridInClipRect:" draw_grid; "mouseDown:" press;
        "keyDown:" key; "doCommandBySelector:" command; "intrinsicContentSize" layout::no_size; "stringValue" super::nil;
    }, class_does: &[] },
];

/// Those there are, to fill them before their window is drawn.
static ALL: Main<Vec<usize>> = Main::new(Vec::new());

// Columns.

fn column(object: Id) -> &'static Column {
    kept::<Column>(object)
}
extern "C" fn column_init_plain(object: Id, name: Sel) -> Id {
    column_init(object, name, text::make(""))
}
extern "C" fn column_init(object: Id, _: Sel, name: Id) -> Id {
    column(object).name.set_copy(name);
    column(object).title.set(text::make("Field"));
    object
}
extern "C" fn column_name(object: Id, _: Sel) -> Id {
    column(object).name.get()
}
extern "C" fn column_set_name(object: Id, _: Sel, new: Id) {
    column(object).name.set_copy(new);
}
extern "C" fn column_title(object: Id, _: Sel) -> Id {
    column(object).title.get()
}
extern "C" fn column_set_title(object: Id, _: Sel, new: Id) {
    column(object).title.set_copy(new);
    head_changed(object);
}
extern "C" fn column_side(object: Id, _: Sel) -> usize {
    column(object).side.get().number()
}
extern "C" fn column_set_side(object: Id, _: Sel, side: usize) {
    column(object).side.set(Side::of(side));
    head_changed(object);
}
fn head_changed(object: Id) {
    let table = column(object).table.get() as Id;
    if !table.is_null() && !of(table).head.get().is_null() {
        redraw(of(table).head.get());
    }
}
/// What its head is asked for the column does.
extern "C" fn column_head(object: Id, _: Sel) -> Id {
    let kept = column(object);
    if kept.head.get().is_null() {
        kept.head.set(control::cell_for(object));
    }
    kept.head.get()
}
fn data_of(object: Id) -> Id {
    let kept = column(object);
    if kept.data.get().is_null() {
        kept.data.set(objc::autorelease(objc::new("NSTextField")));
    }
    kept.data.get()
}
extern "C" fn column_data(object: Id, _: Sel, _: i64) -> Id {
    send!(data_of(object), "cell")
}
fn column_changed(object: Id) {
    let table = column(object).table.get() as Id;
    if !table.is_null() {
        tile(table);
    }
}
extern "C" fn column_width(object: Id, _: Sel) -> f64 {
    column(object).now.get()
}
extern "C" fn column_set_width(object: Id, _: Sel, new: f64) {
    let kept = column(object);
    let new = new.min(kept.most.get()).max(kept.least.get());
    kept.width.set(new);
    kept.now.set(new);
    column_changed(object);
}
extern "C" fn column_least(object: Id, _: Sel) -> f64 {
    column(object).least.get()
}
extern "C" fn column_set_least(object: Id, name: Sel, new: f64) {
    column(object).least.set(new);
    column_set_width(object, name, column(object).width.get());
}
extern "C" fn column_most(object: Id, _: Sel) -> f64 {
    column(object).most.get()
}
extern "C" fn column_set_most(object: Id, name: Sel, new: f64) {
    column(object).most.set(new);
    column_set_width(object, name, column(object).width.get());
}
extern "C" fn column_hidden(object: Id, _: Sel) -> bool {
    column(object).hidden.get()
}
extern "C" fn column_set_hidden(object: Id, _: Sel, on: bool) {
    if column(object).hidden.replace(on) != on {
        let table = column(object).table.get() as Id;
        if !table.is_null() {
            forget_rows(table);
        }
    }
}
extern "C" fn column_edits(object: Id, _: Sel) -> bool {
    !column(object).still.get()
}
extern "C" fn column_set_edits(object: Id, _: Sel, on: bool) {
    column(object).still.set(!on);
}
extern "C" fn column_resizing(object: Id, _: Sel) -> usize {
    column(object).resizing.get()
}
extern "C" fn column_set_resizing(object: Id, _: Sel, mask: usize) {
    column(object).resizing.set(mask);
}
extern "C" fn column_table(object: Id, _: Sel) -> Id {
    column(object).table.get() as Id
}
/// As wide as its title.
extern "C" fn column_fit(object: Id, name: Sel) {
    let font = things::new_font(11., true, false, false);
    column_set_width(object, name, libm::ceil(things::width_of(&text::units(column(object).title.get()), font)) + 10.);
}

// The table, and whom it asks.

fn of(object: Id) -> &'static Table {
    kept::<Table>(object)
}
extern "C" fn init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    let head = objc::create(objc::class("NSTableHeaderView"), 0);
    let head = objc::autorelease(send!(head, "initWithFrame:", Rect::new(0., 0., frame.size.width, HEAD)));
    kept::<Head>(head).0.set(object as usize);
    of(object).head.set(head);
    ALL.get().push(object as usize);
    object
}
extern "C" fn end(object: Id, name: Sel) {
    ALL.get().retain(|&one| one != object as usize);
    let kept = of(object);
    for column in kept.columns.take() {
        self::column(column).table.set(0);
        objc::release(column);
    }
    for (_, row) in core::mem::take(&mut *kept.rows.borrow_mut()) {
        self::kept::<Row>(row).table.set(0);
        objc::release(row);
    }
    for one in kept.spare.take() {
        objc::release(one);
    }
    if !kept.head.get().is_null() {
        self::kept::<Head>(kept.head.get()).0.set(0);
    }
    app::listens(object, kept.delegate.get() as Id, null_mut(), NOTES);
    view::end(object, name);
}
extern "C" fn keys_changed(object: Id, _: Sel) -> bool {
    redraw(object);
    true
}
extern "C" fn zero(_: Id, _: Sel) -> i64 {
    0
}
extern "C" fn none_chosen(_: Id, _: Sel) -> i64 {
    -1
}
/// `NSTableViewLastColumnOnlyAutoresizingStyle`
extern "C" fn last_only(_: Id, _: Sel) -> usize {
    4
}
extern "C" fn no_items(_: Id, _: Sel) -> Id {
    list::make(&[])
}
extern "C" fn ignored_two(_: Id, _: Sel, _: usize, _: usize) {}
extern "C" fn source(object: Id, _: Sel) -> Id {
    of(object).source.get() as Id
}
extern "C" fn set_source(object: Id, name: Sel, new: Id) {
    of(object).source.set(new as usize);
    reload(object, name);
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    of(object).delegate.get() as Id
}
const NOTES: &[(&str, &str)] = &[
    ("tableViewSelectionDidChange:", "NSTableViewSelectionDidChangeNotification"), ("tableViewSelectionIsChanging:", "NSTableViewSelectionIsChangingNotification"),
    ("tableViewColumnDidMove:", "NSTableViewColumnDidMoveNotification"), ("tableViewColumnDidResize:", "NSTableViewColumnDidResizeNotification"),
];
extern "C" fn set_delegate(object: Id, name: Sel, new: Id) {
    let old = of(object).delegate.replace(new as usize) as Id;
    app::listens(object, old, new, NOTES);
    reload(object, name);
}
/// The delegate, if it has a method.
fn told(object: Id, name: Sel) -> Option<Id> {
    let delegate = of(object).delegate.get() as Id;
    objc::responds(delegate, name).then_some(delegate)
}

extern "C" fn add_column(object: Id, _: Sel, new: Id) {
    column(new).table.set(object as usize);
    of(object).columns.borrow_mut().push(objc::retain(new));
    forget_rows(object);
}
extern "C" fn remove_column(object: Id, _: Sel, old: Id) {
    let Some(at) = place_of_column(object, old) else { return };
    of(object).columns.borrow_mut().remove(at);
    column(old).table.set(0);
    objc::autorelease(old);
    forget_rows(object);
}
fn place_of_column(object: Id, one: Id) -> Option<usize> {
    of(object).columns.borrow().iter().position(|&known| known == one)
}
extern "C" fn move_column(object: Id, _: Sel, from: i64, to: i64) {
    let count = of(object).columns.borrow().len() as i64;
    if from == to || !(0..count).contains(&from) || !(0..count).contains(&to) {
        return;
    }
    {
        let mut all = of(object).columns.borrow_mut();
        let one = all.remove(from as usize);
        all.insert(to as usize, one);
    }
    forget_rows(object);
    note::say("NSTableViewColumnDidMoveNotification", object);
}
fn columns_of(object: Id) -> Vec<Id> {
    of(object).columns.borrow().clone()
}
extern "C" fn columns(object: Id, _: Sel) -> Id {
    list::make(&columns_of(object))
}
extern "C" fn column_count(object: Id, _: Sel) -> i64 {
    of(object).columns.borrow().len() as i64
}
extern "C" fn column_place(object: Id, _: Sel, name: Id) -> i64 {
    columns_of(object).into_iter().position(|one| alike(column(one).name.get(), name)).map_or(-1, |n| n as i64)
}
extern "C" fn column_named(object: Id, name: Sel, wanted: Id) -> Id {
    let at = column_place(object, name, wanted);
    if at < 0 { null_mut() } else { of(object).columns.borrow()[at as usize] }
}

/// How many rows there are, for which the source is asked if something changed.
fn rows(object: Id) -> usize {
    let kept = of(object);
    if kept.stale.replace(false) {
        let source = kept.source.get() as Id;
        let count = if objc::responds(source, sel!("numberOfRowsInTableView:")) { send!(source, "numberOfRowsInTableView:", object; i64).max(0) as usize } else { 0 };
        kept.count.set(count);
        measure(object);
        let gone = {
            let mut chosen = kept.chosen.borrow_mut();
            let before = chosen.count();
            chosen.remove(count..usize::MAX);
            chosen.count() != before
        };
        if gone {
            note::say("NSTableViewSelectionDidChangeNotification", object);
        }
    }
    kept.count.get()
}
fn measure(object: Id) {
    let kept = of(object);
    let mut tops = Vec::new();
    if let Some(delegate) = told(object, sel!("tableView:heightOfRow:")) {
        let mut at = 0.;
        for n in 0..kept.count.get() {
            tops.push(at);
            at += send!(delegate, "tableView:heightOfRow:", object, n as i64; f64).max(1.) + kept.gap.get().height;
        }
        tops.push(at);
    }
    kept.tops.replace(tops);
}
extern "C" fn count(object: Id, _: Sel) -> i64 {
    rows(object) as i64
}
fn needs_fill(object: Id) {
    window::needs_layout(view::of(object).window.get());
    redraw(object);
}
extern "C" fn reload(object: Id, _: Sel) {
    of(object).stale.set(true);
    forget_rows(object);
}
extern "C" fn recount(object: Id, _: Sel) {
    of(object).stale.set(true);
    let count = rows(object);
    let gone: Vec<usize> = of(object).rows.borrow().range(count..).map(|one| *one.0).collect();
    for n in gone {
        drop_row(object, n);
    }
    changed(object);
}
extern "C" fn remeasure(object: Id, _: Sel, _: Id) {
    measure(object);
    changed(object);
}
extern "C" fn reload_some(object: Id, _: Sel, which: Id, _: Id) {
    for n in list::places_of(which).iter() {
        // A set may be of all there could ever be.
        if n >= of(object).count.get() {
            break;
        }
        drop_row(object, n);
    }
    needs_fill(object);
}
/// Rows are at other places now, or there are more or less.
fn changed(object: Id) {
    tile(object);
    let all: Vec<(usize, Id)> = of(object).rows.borrow().iter().map(|one| (*one.0, *one.1)).collect();
    for (n, row) in all {
        place_row(object, n, row);
    }
    needs_fill(object);
}
fn renumbered(object: Id, to: impl Fn(usize) -> usize) {
    let mut rows = of(object).rows.borrow_mut();
    *rows = core::mem::take(&mut *rows).into_iter().map(|(n, row)| (to(n), row)).collect();
    for (&n, &row) in rows.iter() {
        kept::<Row>(row).n.set(n);
    }
}
extern "C" fn insert_rows(object: Id, name: Sel, which: Id, _: usize) {
    let kept = of(object);
    if kept.stale.get() {
        return reload(object, name);
    }
    for at in list::places_of(which).iter() {
        renumbered(object, |n| if n >= at { n + 1 } else { n });
        kept.chosen.borrow_mut().make_room(at);
    }
    recount(object, name);
}
extern "C" fn remove_rows(object: Id, name: Sel, which: Id, _: usize) {
    let kept = of(object);
    if kept.stale.get() {
        return reload(object, name);
    }
    let before = kept.chosen.borrow().count();
    for at in list::places_of(which).iter().rev() {
        drop_row(object, at);
        renumbered(object, |n| if n > at { n - 1 } else { n });
        kept.chosen.borrow_mut().close(at);
    }
    if kept.chosen.borrow().count() != before {
        note::say("NSTableViewSelectionDidChangeNotification", object);
    }
    recount(object, name);
}
extern "C" fn move_row(object: Id, _: Sel, from: i64, to: i64) {
    let (from, to) = (from.max(0) as usize, to.max(0) as usize);
    let moved = |n: usize| {
        if n == from {
            return to;
        }
        let n = if n > from { n - 1 } else { n };
        if n >= to { n + 1 } else { n }
    };
    renumbered(object, moved);
    {
        let mut chosen = of(object).chosen.borrow_mut();
        let was = chosen.has(from);
        chosen.close(from);
        chosen.make_room(to);
        if was {
            chosen.add(to..to + 1);
        }
    }
    measure(object);
    changed(object);
}

// Where all of it is.

const HEAD: f64 = 22.;
fn top_of(object: Id, n: usize) -> f64 {
    let kept = of(object);
    let tops = kept.tops.borrow();
    if tops.is_empty() { n as f64 * (kept.height.get() + kept.gap.get().height) } else { tops[n.min(tops.len() - 1)] }
}
fn row_at(object: Id, y: f64) -> Option<usize> {
    let count = rows(object);
    let kept = of(object);
    if y < 0. {
        return None;
    }
    let tops = kept.tops.borrow();
    let n = if tops.is_empty() { (y / (kept.height.get() + kept.gap.get().height)) as usize } else { tops.partition_point(|&top| top <= y) - 1 };
    (n < count).then_some(n)
}
/// Where columns begin and how wide they are, with the gap behind them.
fn across(object: Id) -> Vec<(Id, f64, f64)> {
    let gap = of(object).gap.get().width;
    let mut at = 0.;
    columns_of(object)
        .into_iter()
        .map(|one| {
            let from = at;
            let wide = if column(one).hidden.get() { 0. } else { column(one).now.get() + gap };
            at += wide;
            (one, from, wide)
        })
        .collect()
}
fn column_at(object: Id, x: f64) -> Option<usize> {
    across(object).into_iter().position(|(_, from, wide)| x >= from && x < from + wide)
}
/// As large as its rows and columns are, and at least as the room it is seen
/// in: the last column has what is left of that.
fn tile(object: Id) {
    let kept = of(object);
    if kept.tiles.replace(true) {
        return;
    }
    let (count, all) = (rows(object), columns_of(object));
    let shown: Vec<Id> = all.into_iter().filter(|&one| !column(one).hidden.get()).collect();
    for &one in &shown {
        column(one).now.set(column(one).width.get());
    }
    let room = if holders::is_document(object) { holders::room_of(object) } else { Size { width: view::of(object).frame.get().size.width, height: 0. } };
    let wide = |shown: &[Id]| shown.iter().map(|&one| column(one).now.get() + kept.gap.get().width).sum::<f64>();
    if let Some(&last) = shown.last()
        && column(last).resizing.get() & 1 != 0
    {
        let left = room.width - wide(&shown);
        if left > 0. {
            column(last).now.set((column(last).width.get() + left).min(column(last).most.get()));
        }
    }
    let size = Size { width: wide(&shown).max(room.width), height: top_of(object, count).max(room.height) };
    let head = kept.head.get();
    if !head.is_null() {
        send!(head, "setFrameSize:", Size { width: size.width, height: HEAD }; ());
        redraw(head);
    }
    send!(object, "setFrameSize:", size; ());
    let rows: Vec<(usize, Id)> = kept.rows.borrow().iter().map(|one| (*one.0, *one.1)).collect();
    for (n, row) in rows {
        place_row(object, n, row);
    }
    kept.tiles.set(false);
    needs_fill(object);
}
extern "C" fn tile_now(object: Id, _: Sel) {
    tile(object);
}
/// All columns have the same share of the room more, or less.
extern "C" fn fit_columns(object: Id, _: Sel) {
    let kept = of(object);
    let shown: Vec<Id> = columns_of(object).into_iter().filter(|&one| !column(one).hidden.get() && column(one).resizing.get() & 1 != 0).collect();
    let room = if holders::is_document(object) { holders::room_of(object) } else { bounds_of(object).size };
    let now: f64 = across(object).into_iter().map(|(one, _, wide)| if wide > 0. { column(one).width.get() + kept.gap.get().width } else { 0. }).sum();
    for &one in &shown {
        let one = column(one);
        one.width.set(libm::floor(one.width.get() + (room.width - now) / shown.len() as f64).min(one.most.get()).max(one.least.get()));
    }
    tile(object);
}
fn rect_of_row(object: Id, n: usize) -> Rect {
    let top = top_of(object, n);
    Rect::new(0., top, bounds_of(object).size.width, top_of(object, n + 1) - top)
}
extern "C" fn row_rect(object: Id, _: Sel, n: i64) -> Rect {
    if n < 0 || n as usize >= rows(object) { Rect::default() } else { rect_of_row(object, n as usize) }
}
extern "C" fn column_rect(object: Id, _: Sel, n: i64) -> Rect {
    across(object).get(n.max(0) as usize).filter(|_| n >= 0).map_or(Rect::default(), |one| Rect::new(one.1, 0., one.2, bounds_of(object).size.height))
}
/// A cell is a gap smaller than its row and column.
fn inner(object: Id, from: f64, wide: f64, height: f64) -> Rect {
    let gap = of(object).gap.get();
    Rect::new(from + libm::floor(gap.width / 2.), libm::floor(gap.height / 2.), (wide - gap.width).max(0.), (height - gap.height).max(0.))
}
extern "C" fn cell_rect(object: Id, _: Sel, column: i64, row: i64) -> Rect {
    let all = across(object);
    if column < 0 || column as usize >= all.len() || row < 0 || row as usize >= rows(object) {
        return Rect::default();
    }
    let (whole, (_, from, wide)) = (rect_of_row(object, row as usize), all[column as usize]);
    let cell = inner(object, from, wide, whole.size.height);
    Rect::new(cell.at.x, cell.at.y + whole.at.y, cell.size.width, cell.size.height)
}
extern "C" fn row_at_point(object: Id, _: Sel, at: Point) -> i64 {
    if at.x < 0. || at.x >= bounds_of(object).size.width { -1 } else { row_at(object, at.y).map_or(-1, |n| n as i64) }
}
extern "C" fn column_at_point(object: Id, _: Sel, at: Point) -> i64 {
    column_at(object, at.x).map_or(-1, |n| n as i64)
}
fn within(object: Id, part: Rect) -> core::ops::Range<usize> {
    let count = rows(object);
    if part.is_empty() || part.at.y >= top_of(object, count) {
        return 0..0;
    }
    row_at(object, part.at.y.max(0.)).unwrap_or(0)..row_at(object, part.top() - 0.5).map_or(count, |n| n + 1)
}
extern "C" fn rows_in(object: Id, _: Sel, part: Rect) -> crate::found::Range {
    let rows = within(object, part);
    crate::found::Range { at: rows.start, count: rows.len() }
}
extern "C" fn show_row(object: Id, _: Sel, n: i64) {
    if n >= 0 && (n as usize) < rows(object) {
        let row = rect_of_row(object, n as usize);
        let seen = view::seen_part(object);
        // Not to the side.
        send!(object, "scrollRectToVisible:", Rect::new(seen.at.x, row.at.y, 1., row.size.height); bool);
    }
}
extern "C" fn show_column(object: Id, name: Sel, n: i64) {
    let column = column_rect(object, name, n);
    if !column.is_empty() {
        send!(object, "scrollRectToVisible:", Rect::new(column.at.x, view::seen_part(object).at.y, column.size.width, 1.); bool);
    }
}

// Views of rows.

fn has_views(object: Id) -> bool {
    told(object, sel!("tableView:viewForTableColumn:row:")).is_some()
}
/// Before a window is drawn: rows one sees now have views.
pub fn fill_all(window: Id) {
    let all = ALL.get().clone();
    for one in all {
        let one = one as Id;
        // One before may have ended it.
        if ALL.get().contains(&(one as usize)) && view::of(one).window.get() == window && !of(one).fills.replace(true) {
            objc::retain(one);
            fill(one);
            of(one).fills.set(false);
            objc::release(one);
        }
    }
}
fn fill(object: Id) {
    if of(object).stale.get() {
        tile(object);
    }
    let seen = within(object, view::seen_part(object));
    let writes = app::state().key;
    let first = if writes.is_null() { null_mut() } else { window::first_of(writes) };
    let gone: Vec<usize> = {
        let rows = of(object).rows.borrow();
        rows.iter().filter(|(n, row)| !seen.contains(n) && (first.is_null() || !view::is_view(first) || !view::inside(first, **row))).map(|one| *one.0).collect()
    };
    for n in gone {
        drop_row(object, n);
    }
    for n in seen {
        let row = make_row(object, n);
        for cell in kept::<Row>(row).cells.borrow().clone() {
            if !cell.is_null() {
                layout::settle(cell);
            }
        }
    }
}
fn make_row(object: Id, n: usize) -> Id {
    if let Some(&known) = of(object).rows.borrow().get(&n) {
        return known;
    }
    let own = told(object, sel!("tableView:rowViewForRow:")).map_or(null_mut(), |delegate| send!(delegate, "tableView:rowViewForRow:", object, n as i64));
    let row = if own.is_null() { objc::autorelease(objc::new("NSTableRowView")) } else { own };
    let kept = kept::<Row>(row);
    kept.table.set(object as usize);
    kept.n.set(n);
    kept.chosen.set(of(object).chosen.borrow().has(n));
    view::of(row).apart.set(true);
    let all = columns_of(object);
    let mut cells = Vec::new();
    if let Some(delegate) = told(object, sel!("tableView:viewForTableColumn:row:")) {
        let source = of(object).source.get() as Id;
        let values = objc::responds(source, sel!("tableView:objectValueForTableColumn:row:"));
        for one in all {
            let cell = if column(one).hidden.get() { null_mut() } else { send!(delegate, "tableView:viewForTableColumn:row:", object, one, n as i64) };
            if !cell.is_null() {
                objc::retain(cell);
                if values && objc::responds(cell, sel!("setObjectValue:")) {
                    send!(cell, "setObjectValue:", send!(source, "tableView:objectValueForTableColumn:row:", object, one, n as i64); ());
                }
                send!(row, "addSubview:", cell; ());
            }
            cells.push(cell);
        }
    }
    kept.cells.replace(cells);
    // Asking may have made the row meanwhile.
    if let Some(old) = of(object).rows.borrow_mut().insert(n, objc::retain(row)) {
        objc::autorelease(old);
        send!(old, "removeFromSuperview"; ());
    }
    place_row(object, n, row);
    send!(object, "addSubview:", row; ());
    if let Some(delegate) = told(object, sel!("tableView:didAddRowView:forRow:")) {
        send!(delegate, "tableView:didAddRowView:forRow:", object, row, n as i64; ());
    }
    row
}
fn place_row(object: Id, n: usize, row: Id) {
    let whole = rect_of_row(object, n);
    send!(row, "setFrame:", whole; ());
    let cells = kept::<Row>(row).cells.borrow().clone();
    for (cell, (_, from, wide)) in cells.into_iter().zip(across(object)) {
        if !cell.is_null() {
            send!(cell, "setFrame:", inner(object, from, wide, whole.size.height); ());
        }
    }
}
/// What was in it may be wanted for another one.
fn drop_row(object: Id, n: usize) {
    let Some(row) = of(object).rows.borrow_mut().remove(&n) else { return };
    let kept = kept::<Row>(row);
    if let Some(delegate) = told(object, sel!("tableView:didRemoveRowView:forRow:")) {
        send!(delegate, "tableView:didRemoveRowView:forRow:", object, row, n as i64; ());
    }
    send!(row, "removeFromSuperview"; ());
    for cell in kept.cells.take() {
        if cell.is_null() {
            continue;
        }
        send!(cell, "removeFromSuperview"; ());
        let name = send!(cell, "identifier");
        let mut spare = of(object).spare.borrow_mut();
        if !name.is_null() && spare.len() < 128 {
            spare.push(cell);
        } else {
            objc::autorelease(cell);
        }
    }
    kept.table.set(0);
    objc::autorelease(row);
}
/// All of them are made anew.
fn forget_rows(object: Id) {
    let all: Vec<usize> = of(object).rows.borrow().keys().copied().collect();
    for n in all {
        drop_row(object, n);
    }
    tile(object);
}
extern "C" fn spare_view(object: Id, _: Sel, name: Id, _: Id) -> Id {
    let mut spare = of(object).spare.borrow_mut();
    let Some(at) = spare.iter().position(|&one| alike(send!(one, "identifier"), name)) else { return null_mut() };
    let one = spare.swap_remove(at);
    drop(spare);
    if objc::responds(one, sel!("prepareForReuse")) {
        send!(one, "prepareForReuse"; ());
    }
    objc::autorelease(one)
}
extern "C" fn row_view(object: Id, _: Sel, n: i64, makes: bool) -> Id {
    if n < 0 || n as usize >= rows(object) {
        return null_mut();
    }
    let known = of(object).rows.borrow().get(&(n as usize)).copied();
    known.unwrap_or_else(|| if makes { make_row(object, n as usize) } else { null_mut() })
}
extern "C" fn cell_view(object: Id, name: Sel, column: i64, n: i64, makes: bool) -> Id {
    let row = row_view(object, name, n, makes);
    if row.is_null() { null_mut() } else { row_cell(row, name, column) }
}
/// The row of this table that a view is in.
fn row_of(object: Id, mut one: Id) -> Option<(Id, Id)> {
    let mut inner = null_mut();
    while !one.is_null() {
        if objc::is_kind(one, objc::class("NSTableRowView")) && kept::<Row>(one).table.get() == object as usize {
            return Some((one, inner));
        }
        inner = one;
        one = view::of(one).parent.get();
    }
    None
}
extern "C" fn row_for(object: Id, _: Sel, one: Id) -> i64 {
    row_of(object, one).map_or(-1, |(row, _)| kept::<Row>(row).n.get() as i64)
}
extern "C" fn column_for(object: Id, _: Sel, one: Id) -> i64 {
    row_of(object, one).and_then(|(row, cell)| kept::<Row>(row).cells.borrow().iter().position(|&known| known == cell)).map_or(-1, |n| n as i64)
}
extern "C" fn each_row(object: Id, _: Sel, what: Id) {
    let all: Vec<(usize, Id)> = of(object).rows.borrow().iter().map(|one| (*one.0, *one.1)).collect();
    for (n, row) in all {
        block::call_two(what, row as usize, n);
    }
}

extern "C" fn row_end(object: Id, name: Sel) {
    for cell in kept::<Row>(object).cells.take() {
        objc::release(cell);
    }
    view::end(object, name);
}
extern "C" fn row_chosen(object: Id, _: Sel) -> bool {
    kept::<Row>(object).chosen.get()
}
extern "C" fn row_set_chosen(object: Id, _: Sel, on: bool) {
    kept::<Row>(object).chosen.set(on);
    redraw(object);
}
extern "C" fn row_back(object: Id, _: Sel) -> Id {
    kept::<Row>(object).back.get()
}
extern "C" fn row_set_back(object: Id, _: Sel, new: Id) {
    kept::<Row>(object).back.set(new);
    redraw(object);
}
extern "C" fn row_cell(object: Id, _: Sel, column: i64) -> Id {
    kept::<Row>(object).cells.borrow().get(column.max(0) as usize).copied().filter(|_| column >= 0).unwrap_or(null_mut())
}
extern "C" fn row_count(object: Id, _: Sel) -> i64 {
    kept::<Row>(object).cells.borrow().len() as i64
}
extern "C" fn row_has_keys(object: Id, _: Sel) -> bool {
    let table = kept::<Row>(object).table.get() as Id;
    !table.is_null() && control::has_keys(table)
}
extern "C" fn row_marks(object: Id, name: Sel) -> i64 {
    let table = kept::<Row>(object).table.get() as Id;
    if table.is_null() { 0 } else { marks(table, name) }
}
extern "C" fn row_draw(object: Id, name: Sel, part: Rect) {
    let kept = kept::<Row>(object);
    let table = kept.table.get() as Id;
    if table.is_null() {
        return;
    }
    send!(object, "drawBackgroundInRect:", part; ());
    if kept.chosen.get() && row_marks(object, name) >= 0 {
        send!(object, "drawSelectionInRect:", part; ());
    }
    send!(object, "drawSeparatorInRect:", part; ());
    if !has_views(table) {
        write_row(table, kept.n.get(), object);
    }
}
extern "C" fn row_draw_back(object: Id, _: Sel, part: Rect) {
    let kept = kept::<Row>(object);
    let table = kept.table.get() as Id;
    let own = kept.back.get();
    if !own.is_null() {
        paint(|to| to.fill_rect(part, graph::colour_of(own)));
    } else if !table.is_null() && of(table).stripes.get() && kept.n.get() % 2 == 1 {
        paint(|to| to.fill_rect(part, Colour::of(look::STRIPE)));
    }
}
extern "C" fn row_draw_chosen(object: Id, name: Sel, part: Rect) {
    let keys = row_has_keys(object, name);
    paint(|to| to.fill_rect(part, Colour::of(if keys { look::CHOSEN } else { look::HELD })));
}
extern "C" fn row_draw_line(object: Id, _: Sel, _: Rect) {
    let table = kept::<Row>(object).table.get() as Id;
    if !table.is_null() {
        lines(table, bounds_of(object), true);
    }
}
fn lines(table: Id, place: Rect, below: bool) {
    let kept = of(table);
    let own = kept.grid_colour.get();
    let colour = if own.is_null() { Colour::of(look::EDGE) } else { graph::colour_of(own) };
    paint(|to| {
        if kept.grid.get() & 1 != 0 {
            for (_, from, wide) in across(table).into_iter().filter(|one| one.2 > 0.) {
                to.fill_rect(Rect::new(from + wide - 1., place.at.y, 1., place.size.height), colour);
            }
        }
        if below && kept.grid.get() & 10 != 0 {
            to.fill_rect(Rect::new(place.at.x, place.top() - 1., place.size.width, 1.), colour);
        }
    });
}
/// A row whose cells have no views: their values as texts.
fn write_row(table: Id, n: usize, row: Id) {
    let source = of(table).source.get() as Id;
    if !objc::responds(source, sel!("tableView:objectValueForTableColumn:row:")) {
        return;
    }
    let height = bounds_of(row).size.height;
    for (one, from, wide) in across(table) {
        if wide == 0. {
            continue;
        }
        let value = send!(source, "tableView:objectValueForTableColumn:row:", table, one, n as i64);
        let data = data_of(one);
        send!(data, "setObjectValue:", value; ());
        if let Some(delegate) = told(table, sel!("tableView:willDisplayCell:forTableColumn:row:")) {
            send!(delegate, "tableView:willDisplayCell:forTableColumn:row:", table, send!(data, "cell"), one, n as i64; ());
        }
        let ink = send!(data, "textColor");
        let ink = if ink.is_null() { Colour::of(look::INK) } else { graph::colour_of(ink) };
        things::draw_in(&text::units(send!(data, "stringValue")), control::font_of(data), inner(table, from, wide, height).within(2., 0.), control::of(data).side.get(), true, ink);
    }
}

fn parts(object: Id) -> &'static Parts {
    kept::<Parts>(object)
}
extern "C" fn cell_text(object: Id, _: Sel) -> Id {
    parts(object).text.get() as Id
}
extern "C" fn cell_set_text(object: Id, _: Sel, new: Id) {
    parts(object).text.set(new as usize);
}
extern "C" fn cell_image(object: Id, _: Sel) -> Id {
    parts(object).image.get() as Id
}
extern "C" fn cell_set_image(object: Id, _: Sel, new: Id) {
    parts(object).image.set(new as usize);
}
extern "C" fn cell_value(object: Id, _: Sel) -> Id {
    parts(object).value.get()
}
extern "C" fn cell_set_value(object: Id, _: Sel, new: Id) {
    parts(object).value.set(new);
}
extern "C" fn cell_style(object: Id, _: Sel) -> usize {
    parts(object).style.get()
}
extern "C" fn cell_set_style(object: Id, _: Sel, new: usize) {
    parts(object).style.set(new);
}

// Its looks.

macro_rules! truths {
    ($($get:ident $set:ident $field:ident $is:literal;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> bool {
            of(object).$field.get() == $is
        }
        extern "C" fn $set(object: Id, _: Sel, on: bool) {
            of(object).$field.set(on == $is);
            redraw(object);
        }
    )*};
}
truths! {
    several set_several several true;
    may_be_none set_may_be_none needs_one false;
    stripes set_stripes stripes true;
    reorders set_reorders fixed_order false;
    resizes set_resizes fixed_columns false;
}
extern "C" fn head(object: Id, _: Sel) -> Id {
    of(object).head.get()
}
extern "C" fn set_head(object: Id, _: Sel, new: Id) {
    of(object).head.set(new);
    if !new.is_null() {
        kept::<Head>(new).0.set(object as usize);
    }
    tile(object);
    holders::document_changed(object);
}
extern "C" fn height(object: Id, _: Sel) -> f64 {
    of(object).height.get()
}
extern "C" fn set_height(object: Id, _: Sel, new: f64) {
    if new > 0. {
        of(object).height.set(new);
        changed(object);
    }
}
extern "C" fn gap(object: Id, _: Sel) -> Size {
    of(object).gap.get()
}
extern "C" fn set_gap(object: Id, _: Sel, new: Size) {
    of(object).gap.set(Size { width: new.width.max(0.), height: new.height.max(0.) });
    measure(object);
    changed(object);
}
/// `NSTableViewSelectionHighlightStyleNone` is -1.
extern "C" fn marks(object: Id, _: Sel) -> i64 {
    if of(object).unmarked.get() { -1 } else { 0 }
}
extern "C" fn set_marks(object: Id, _: Sel, new: i64) {
    of(object).unmarked.set(new < 0);
    redraw(object);
}
extern "C" fn grid(object: Id, _: Sel) -> usize {
    of(object).grid.get()
}
extern "C" fn set_grid(object: Id, _: Sel, new: usize) {
    of(object).grid.set(new);
    redraw(object);
}
extern "C" fn grid_colour(object: Id, _: Sel) -> Id {
    let own = of(object).grid_colour.get();
    if own.is_null() { graph::new_colour(Colour::of(look::EDGE)) } else { own }
}
extern "C" fn set_grid_colour(object: Id, _: Sel, new: Id) {
    of(object).grid_colour.set(new);
    redraw(object);
}
extern "C" fn back(object: Id, _: Sel) -> Id {
    let own = of(object).back.get();
    if own.is_null() { graph::new_colour(Colour::of(look::PAPER)) } else { own }
}
extern "C" fn set_back(object: Id, _: Sel, new: Id) {
    of(object).back.set(new);
    redraw(object);
}
extern "C" fn draw(object: Id, _: Sel, part: Rect) {
    send!(object, "drawBackgroundInClipRect:", part; ());
    send!(object, "drawGridInClipRect:", part; ());
}
extern "C" fn draw_back(object: Id, name: Sel, part: Rect) {
    let colour = graph::colour_of(back(object, name));
    paint(|to| to.fill_rect(part, colour));
}
extern "C" fn draw_grid(object: Id, _: Sel, _: Rect) {
    lines(object, bounds_of(object), false);
}

// Which rows are chosen.

extern "C" fn chosen_rows(object: Id, _: Sel) -> Id {
    rows(object);
    list::make_places(of(object).chosen.borrow().clone())
}
/// The last one that was chosen, while it is.
extern "C" fn chosen_row(object: Id, _: Sel) -> i64 {
    rows(object);
    let chosen = of(object).chosen.borrow();
    let last = of(object).ends.get().1;
    if chosen.has(last) { last as i64 } else { chosen.last().map_or(-1, |n| n as i64) }
}
extern "C" fn chosen_count(object: Id, _: Sel) -> i64 {
    rows(object);
    of(object).chosen.borrow().count() as i64
}
extern "C" fn is_chosen(object: Id, _: Sel, n: i64) -> bool {
    n >= 0 && of(object).chosen.borrow().has(n as usize)
}
/// Whether it is another choice than before.
fn set_chosen(object: Id, mut new: Places) -> bool {
    new.remove(rows(object)..usize::MAX);
    let kept = of(object);
    if *kept.chosen.borrow() == new {
        return false;
    }
    kept.chosen.replace(new);
    let all: Vec<(usize, Id)> = kept.rows.borrow().iter().map(|one| (*one.0, *one.1)).collect();
    for (n, row) in all {
        let on = kept.chosen.borrow().has(n);
        if self::kept::<Row>(row).chosen.get() != on {
            send!(row, "setSelected:", on; ());
        }
    }
    note::say("NSTableViewSelectionDidChangeNotification", object);
    true
}
extern "C" fn choose(object: Id, _: Sel, which: Id, more: bool) {
    let mut new = if more && of(object).several.get() { of(object).chosen.borrow().clone() } else { Places::default() };
    let which = list::places_of(which);
    let ranges = if of(object).several.get() { which.ranges().to_vec() } else { which.first().map(|n| n..n + 1).into_iter().collect() };
    for one in ranges {
        new.add(one);
    }
    if let (Some(first), Some(last)) = (which.first(), which.last()) {
        of(object).ends.set((first, last));
    }
    set_chosen(object, new);
}
extern "C" fn unchoose(object: Id, _: Sel, n: i64) {
    if n >= 0 {
        let mut new = of(object).chosen.borrow().clone();
        new.remove(n as usize..n as usize + 1);
        set_chosen(object, new);
    }
}
extern "C" fn choose_all(object: Id, _: Sel, _: Id) {
    if of(object).several.get() {
        by_hand(object, Places::of(0..rows(object)));
    }
}
extern "C" fn choose_none(object: Id, _: Sel, _: Id) {
    if !of(object).needs_one.get() {
        by_hand(object, Places::default());
    }
}
/// One chooses: the delegate has a say in it.
fn by_hand(object: Id, mut new: Places) {
    if told(object, sel!("selectionShouldChangeInTableView:")).is_some_and(|delegate| !send!(delegate, "selectionShouldChangeInTableView:", object; bool)) {
        return;
    }
    if let Some(delegate) = told(object, sel!("tableView:selectionIndexesForProposedSelection:")) {
        new = list::places_of(send!(delegate, "tableView:selectionIndexesForProposedSelection:", object, list::make_places(new)));
    } else if let Some(delegate) = told(object, sel!("tableView:shouldSelectRow:")) {
        let wanted: Vec<usize> = new.iter().filter(|&n| !of(object).chosen.borrow().has(n)).collect();
        for n in wanted {
            if !send!(delegate, "tableView:shouldSelectRow:", object, n as i64; bool) {
                new.remove(n..n + 1);
            }
        }
    }
    if new.is_empty() && of(object).needs_one.get() {
        return;
    }
    set_chosen(object, new);
}
/// To one row, and with it all from where choosing began if `more`.
fn go(object: Id, to: usize, more: bool) {
    let kept = of(object);
    let from = if more && kept.several.get() { kept.ends.get().0 } else { to };
    kept.ends.set((from, to));
    by_hand(object, Places::of(from.min(to)..from.max(to) + 1));
    show_row(object, core::ptr::null(), to as i64);
}

extern "C" fn double(object: Id, _: Sel) -> Sel {
    of(object).double.get() as Sel
}
extern "C" fn set_double(object: Id, _: Sel, new: Sel) {
    of(object).double.set(new as usize);
}
extern "C" fn clicked_row(object: Id, _: Sel) -> i64 {
    of(object).clicked.get().0
}
extern "C" fn clicked_column(object: Id, _: Sel) -> i64 {
    of(object).clicked.get().1
}
extern "C" fn press(object: Id, name: Sel, event: Id) {
    if control::of(object).off.get() {
        return view::pass(object, name, event);
    }
    objc::retain(object);
    let window = view::of(object).window.get();
    if !control::has_keys(object) {
        send!(window, "makeFirstResponder:", object; bool);
    }
    let (at, flags, clicks) = (place_of(object, event), event::of(event).flags.get(), event::of(event).clicks.get());
    let (row, column) = (row_at(object, at.y), column_at(object, at.x));
    let clicked = (row.map_or(-1, |n| n as i64), column.map_or(-1, |n| n as i64));
    of(object).clicked.set(clicked);
    match row {
        None => choose_none(object, name, null_mut()),
        Some(n) if flags & flag::COMMAND != 0 => {
            let mut new = of(object).chosen.borrow().clone();
            if new.has(n) {
                new.remove(n..n + 1);
            } else if of(object).several.get() {
                new.add(n..n + 1);
            } else {
                new = Places::of(n..n + 1);
            }
            of(object).ends.set((n, n));
            by_hand(object, new);
        }
        Some(n) => go(object, n, flags & flag::SHIFT != 0),
    }
    app::follow(|_, _| {});
    // The program may have made other rows meanwhile.
    of(object).clicked.set(clicked);
    let double = of(object).double.get();
    if clicks == 2 && double != 0 {
        send!(object, "sendAction:to:", double as Sel, send!(object, "target"); bool);
    } else {
        control::act(object);
    }
    of(object).clicked.set((-1, -1));
    objc::autorelease(object);
}
extern "C" fn key(object: Id, name: Sel, event: Id) {
    let (flags, units) = (event::of(event).flags.get(), event::units(event));
    if control::of(object).off.get() {
        view::pass(object, name, event);
    } else if flags & flag::COMMAND != 0 && units == [u16::from(b'a')] {
        choose_all(object, name, null_mut());
    } else if units.first().is_some_and(|unit| (0xf700..0xf900).contains(unit)) || matches!(units[..], [0x09 | 0x19]) {
        send!(object, "interpretKeyEvents:", list::make(&[event]); ());
    } else {
        view::pass(object, name, event);
    }
}
extern "C" fn command(object: Id, name: Sel, what: Sel) {
    let count = rows(object);
    let (kept, shown) = (of(object), objc::shown(what));
    let more = shown.ends_with("AndModifySelection:");
    let now = (!kept.chosen.borrow().is_empty()).then(|| kept.ends.get().1);
    let page = within(object, view::seen_part(object)).len().saturating_sub(2).max(1);
    let to = match shown.trim_end_matches("AndModifySelection:").trim_end_matches(':') {
        "moveUp" => now.map_or(count.saturating_sub(1), |n| n.saturating_sub(1)),
        "moveDown" => now.map_or(0, |n| n + 1),
        "pageUp" => now.map_or(0, |n| n.saturating_sub(page)),
        "pageDown" => now.map_or(0, |n| n + page),
        "moveToBeginningOfLine" | "moveToBeginningOfDocument" => 0,
        "moveToEndOfLine" | "moveToEndOfDocument" => count,
        "insertTab" => return send!(view::of(object).window.get(), "selectNextKeyView:", object; ()),
        "insertBacktab" => return send!(view::of(object).window.get(), "selectPreviousKeyView:", object; ()),
        _ => return view::command(object, name, what),
    };
    if count > 0 {
        go(object, to.min(count - 1), more);
    }
}

// The heads of the columns.

fn table_of(head: Id) -> Id {
    kept::<Head>(head).0.get() as Id
}
extern "C" fn head_table(object: Id, _: Sel) -> Id {
    table_of(object)
}
extern "C" fn head_set_table(object: Id, _: Sel, new: Id) {
    kept::<Head>(object).0.set(new as usize);
}
extern "C" fn head_rect(object: Id, _: Sel, n: i64) -> Rect {
    let table = table_of(object);
    if table.is_null() || n < 0 {
        return Rect::default();
    }
    across(table).get(n as usize).map_or(Rect::default(), |one| Rect::new(one.1, 0., one.2, bounds_of(object).size.height))
}
extern "C" fn head_at(object: Id, _: Sel, at: Point) -> i64 {
    let table = table_of(object);
    if table.is_null() { -1 } else { column_at(table, at.x).map_or(-1, |n| n as i64) }
}
extern "C" fn head_draw(object: Id, _: Sel, _: Rect) {
    let (table, place) = (table_of(object), bounds_of(object));
    let line = Colour::of(look::EDGE);
    paint(|to| {
        to.fill_rect(place, Colour::of(look::BAR));
        to.fill_rect(Rect::new(place.at.x, place.top() - 1., place.size.width, 1.), line);
    });
    if table.is_null() {
        return;
    }
    let font = things::new_font(11., true, false, false);
    for (one, from, wide) in across(table).into_iter().filter(|one| one.2 > 0.) {
        paint(|to| to.fill_rect(Rect::new(from + wide - 1., 4., 1., place.size.height - 8.), line));
        things::draw_in(&text::units(column(one).title.get()), font, Rect::new(from + 4., 0., (wide - 9.).max(0.), place.size.height - 1.), column(one).side.get(), true, Colour::of(look::FAINT));
    }
}
/// At an edge one makes a column wider or not as wide. Elsewhere it is clicked,
/// or goes to another place.
extern "C" fn head_press(object: Id, _: Sel, event: Id) {
    let table = table_of(object);
    if table.is_null() || control::of(table).off.get() {
        return;
    }
    objc::retain(table);
    let start = place_of(object, event).x;
    let all = across(table);
    let edge = all.iter().rev().find(|&&(one, from, wide)| {
        wide > 0. && (start - from - wide).abs() < 4. && column(one).resizing.get() & 2 != 0 && !of(table).fixed_columns.get()
    });
    let mut last = start;
    if let Some(&(one, _, _)) = edge {
        let before = column(one).now.get();
        app::follow(|event, _| {
            if !event.is_null() && event::of(event).kind.get() == kind::LEFT_DRAGGED {
                send!(one, "setWidth:", before + place_of(object, event).x - start; ());
            }
        });
        note::say("NSTableViewColumnDidResizeNotification", table);
    } else if let Some(from) = column_at(table, start) {
        let one = all[from].0;
        if let Some(delegate) = told(table, sel!("tableView:mouseDownInHeaderOfTableColumn:")) {
            send!(delegate, "tableView:mouseDownInHeaderOfTableColumn:", table, one; ());
        }
        app::follow(|event, _| {
            if !event.is_null() {
                last = place_of(object, event).x;
            }
        });
        let to = column_at(table, last.max(0.)).unwrap_or(all.len() - 1);
        if to != from && !of(table).fixed_order.get() {
            send!(table, "moveColumn:toColumn:", from as i64, to as i64; ());
        } else if to == from
            && let Some(delegate) = told(table, sel!("tableView:didClickTableColumn:"))
        {
            send!(delegate, "tableView:didClickTableColumn:", table, one; ());
        }
    }
    objc::autorelease(table);
}
