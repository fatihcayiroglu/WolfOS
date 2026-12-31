//! `NSTableView`: rows of a program's, in columns with titles.

use alloc::{collections::{BTreeMap, BTreeSet}, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

use super::{
    Known, app, bars,
    colour::{self, look},
    control::{self, Align, control},
    drag, event, holds, props,
    view::{self, redraw, view},
    window,
};
use crate::{
    block,
    found::{self, Held, list, note, table as pairs, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

struct Table {
    columns: RefCell<Vec<Held>>,
    source: Known,
    delegate: Known,
    row: Cell<f64>,
    gap: Cell<Size>,
    count: Cell<usize>,
    /// Where each row begins, if they are not all as high.
    tops: RefCell<Vec<f64>>,
    chosen: RefCell<BTreeSet<usize>>,
    /// Where choosing more rows began, and the last that was.
    from: Cell<Option<usize>>,
    last: Cell<Option<usize>>,
    many: Cell<bool>,
    none: Cell<bool>,
    stripes: Cell<bool>,
    grid: Cell<usize>,
    head: Held,
    /// The rows that have views now, and views that wait for other rows.
    rows: RefCell<BTreeMap<usize, Held>>,
    spare: RefCell<Vec<Held>>,
    clicked: Cell<(isize, isize)>,
    twice: Cell<usize>,
    behind: Held,
    name: Held,
    sort: Held,
    /// The field one row's value is written in, and which that is.
    field: Held,
    writes: Cell<(usize, usize)>,
    new: Cell<bool>,
    style: Cell<isize>,
    columns_too: Cell<[bool; 2]>,
    /// No row is looked for by what is typed; else that, and when the last of it was.
    no_seeking: Cell<bool>,
    sought: RefCell<(String, f64)>,
    /// What may be done with rows that are dragged to other programs, and in this one.
    gives: Cell<[usize; 2]>,
    /// The rows that are dragged.
    dragged: RefCell<BTreeSet<usize>>,
    /// The row that something would be let go on (0) or above (1).
    drop: Cell<Option<(isize, usize)>>,
}
impl Default for Table {
    fn default() -> Self {
        Self {
            columns: RefCell::default(),
            source: Known::default(),
            delegate: Known::default(),
            row: Cell::new(18.),
            gap: Cell::new(Size { width: 3., height: 2. }),
            count: Cell::default(),
            tops: RefCell::default(),
            chosen: RefCell::default(),
            from: Cell::default(),
            last: Cell::default(),
            many: Cell::default(),
            none: Cell::new(true),
            stripes: Cell::default(),
            grid: Cell::default(),
            head: Held::default(),
            rows: RefCell::default(),
            spare: RefCell::default(),
            clicked: Cell::new((-1, -1)),
            twice: Cell::default(),
            behind: Held::default(),
            name: Held::default(),
            sort: Held::default(),
            field: Held::default(),
            writes: Cell::default(),
            new: Cell::new(true),
            style: Cell::default(),
            columns_too: Cell::new([true, true]),
            no_seeking: Cell::default(),
            sought: RefCell::default(),
            gives: Cell::new([0, usize::MAX]),
            dragged: RefCell::default(),
            drop: Cell::default(),
        }
    }
}
keeps!(Table);
struct Column {
    title: Held,
    name: Held,
    width: Cell<f64>,
    least: Cell<f64>,
    most: Cell<f64>,
    hidden: Cell<bool>,
    may: Cell<bool>,
    sizes: Cell<usize>,
    cell: Held,
    sort: Held,
    tip: Held,
    of: Known,
}
impl Default for Column {
    fn default() -> Self {
        Self {
            title: Held::default(),
            name: Held::default(),
            width: Cell::new(100.),
            least: Cell::new(10.),
            most: Cell::new(1e6),
            hidden: Cell::default(),
            may: Cell::new(true),
            sizes: Cell::new(3),
            cell: Held::default(),
            sort: Held::default(),
            tip: Held::default(),
            of: Known::default(),
        }
    }
}
keeps!(Column);
#[derive(Default)]
struct Head {
    of: Known,
    down: Cell<Option<usize>>,
}
keeps!(Head);
#[derive(Default)]
struct Row {
    chosen: Cell<bool>,
    colour: Held,
    /// The views in it, by their columns.
    cells: RefCell<Vec<(usize, Held)>>,
    at: Cell<usize>,
}
keeps!(Row);
#[derive(Default)]
struct Box_ {
    text: Held,
    image: Held,
    value: Held,
}
keeps!(Box_);

pub const CLASSES: &[Own] = &[
    Own { name: "NSTableColumn", parent: "NSObject", keeps: keeping::<Column>(), does: does! {
        "init" column_init_plain; "initWithIdentifier:" column_init; "identifier" column_name; "setIdentifier:" column_set_name; "title" column_title; "setTitle:" column_set_title; "headerCell" block::same; "stringValue" column_title;
        "setStringValue:" column_set_title; "setHeaderCell:" view::say_no; "width" column_width; "setWidth:" column_set_width; "minWidth" column_least; "setMinWidth:" column_set_least; "maxWidth" column_most;
        "setMaxWidth:" column_set_most; "isHidden" column_hidden; "setHidden:" column_set_hidden; "isEditable" column_may; "setEditable:" column_set_may; "resizingMask" column_sizes; "setResizingMask:" column_set_sizes;
        "dataCell" column_cell; "setDataCell:" column_set_cell; "dataCellForRow:" column_cell_at; "tableView" column_of; "sortDescriptorPrototype" column_sort; "setSortDescriptorPrototype:" column_set_sort;
        "headerToolTip" column_tip; "setHeaderToolTip:" column_set_tip; "sizeToFit" column_fit; "setFont:" view::say_no; "setAlignment:" set_count;
    }, class_does: &[] },
    Own { name: "NSTableView", parent: "NSControl", keeps: keeping::<Table>(), does: does! {
        "initWithFrame:" init; "dealloc" end; "dataSource" source; "setDataSource:" set_source; "delegate" delegate; "setDelegate:" set_delegate; "reloadData" reload; "reloadDataForRowIndexes:columnIndexes:" reload_some;
        "noteNumberOfRowsChanged" recount; "noteHeightOfRowsWithIndexesChanged:" view_heights; "insertRowsAtIndexes:withAnimation:" insert; "removeRowsAtIndexes:withAnimation:" remove; "moveRowAtIndex:toIndex:" move_row;
        "beginUpdates" block::nothing; "endUpdates" block::nothing; "addTableColumn:" add_column; "removeTableColumn:" remove_column; "tableColumns" columns; "numberOfColumns" column_count; "numberOfRows" row_count;
        "tableColumnWithIdentifier:" column_named; "columnWithIdentifier:" column_at_name; "moveColumn:toColumn:" move_column; "rowHeight" row_high; "setRowHeight:" set_row_high; "intercellSpacing" gap;
        "setIntercellSpacing:" set_gap; "usesAlternatingRowBackgroundColors" stripes; "setUsesAlternatingRowBackgroundColors:" set_stripes; "gridStyleMask" grid; "setGridStyleMask:" set_grid; "gridColor" found::none;
        "setGridColor:" view::say_no; "backgroundColor" behind; "setBackgroundColor:" set_behind; "headerView" head; "setHeaderView:" set_head; "cornerView" found::none; "setCornerView:" view::say_no;
        "allowsMultipleSelection" many; "setAllowsMultipleSelection:" set_many; "allowsEmptySelection" none; "setAllowsEmptySelection:" set_none; "allowsColumnSelection" view::no; "setAllowsColumnSelection:" ignored;
        "allowsColumnReordering" view::no; "setAllowsColumnReordering:" ignored; "allowsColumnResizing" sizes_columns; "setAllowsColumnResizing:" set_sizes_columns; "allowsTypeSelect" seeks; "setAllowsTypeSelect:" set_seeks; "selectedRow" chosen;
        "selectedRowIndexes" all_chosen; "numberOfSelectedRows" chosen_count; "isRowSelected:" is_chosen; "selectRowIndexes:byExtendingSelection:" choose; "selectRow:byExtendingSelection:" choose_one; "deselectRow:" leave_one;
        "deselectAll:" leave_all; "selectAll:" choose_all; "clickedRow" clicked_row; "clickedColumn" clicked_column; "selectedColumn" no_column; "editedRow" edited_row; "editedColumn" edited_column; "doubleAction" twice;
        "setDoubleAction:" set_twice; "rowAtPoint:" row_at; "columnAtPoint:" column_at; "rectOfRow:" row_rect; "rectOfColumn:" column_rect; "frameOfCellAtColumn:row:" cell_rect; "rowsInRect:" rows_in; "scrollRowToVisible:" show_row;
        "scrollColumnToVisible:" show_column; "makeViewWithIdentifier:owner:" make_view; "viewAtColumn:row:makeIfNecessary:" view_at; "rowViewAtRow:makeIfNecessary:" row_view_at; "rowForView:" row_of; "columnForView:" column_of_view;
        "enumerateAvailableRowViewsUsingBlock:" each_row; "editColumn:row:withEvent:select:" edit; "selectionHighlightStyle" style; "setSelectionHighlightStyle:" set_style; "columnAutoresizingStyle" zero;
        "setColumnAutoresizingStyle:" set_count; "sizeLastColumnToFit" block::nothing; "tile" fit_now; "sizeToFit" fit_now; "setRowSizeStyle:" set_count; "rowSizeStyle" zero; "setFloatsGroupRows:" ignored; "autosaveName" name;
        "setAutosaveName:" set_name; "setAutosaveTableColumns:" ignored; "sortDescriptors" sort; "setSortDescriptors:" set_sort; "setIndicatorImage:inTableColumn:" no_image; "setHighlightedTableColumn:" view::say_no;
        "setDraggingSourceOperationMask:forLocal:" set_gives; "draggingSourceOperationMaskForLocal:" gives; "setDropRow:dropOperation:" set_drop; "draggingEntered:" drop_over; "draggingUpdated:" drop_over;
        "draggingExited:" drop_off; "draggingEnded:" drop_off; "performDragOperation:" drop_here; "draggingSession:sourceOperationMaskForDraggingContext:" gives_so; "draggingSession:willBeginAtPoint:" gives_now;
        "draggingSession:endedAtPoint:operation:" gave; "setVerticalMotionCanBeginDrag:" ignored; "setStyle:" set_count; "registerNib:forIdentifier:" no_image; "acceptsFirstResponder" view::yes; "isOpaque" view::yes;
        "viewWillDraw" will_draw; "drawRect:" draw_all; "mouseDown:" pressed; "keyDown:" typed; "intrinsicContentSize" no_size; "becomeFirstResponder" keys; "resignFirstResponder" keys; "controlTextDidEndEditing:" written;
        "menuForEvent:" menu_for;
    }, class_does: &[] },
    Own { name: "NSTableHeaderView", parent: "NSView", keeps: keeping::<Head>(), does: does! {
        "isFlipped" view::yes; "tableView" head_of_table; "setTableView:" head_set_table; "drawRect:" head_draw; "mouseDown:" head_pressed; "headerRectOfColumn:" head_rect; "columnAtPoint:" head_column;
    }, class_does: &[] },
    Own { name: "NSTableRowView", parent: "NSView", keeps: keeping::<Row>(), does: does! {
        "isFlipped" view::yes; "isSelected" row_chosen; "setSelected:" row_set_chosen; "isEmphasized" row_strong; "setEmphasized:" ignored; "backgroundColor" row_colour; "setBackgroundColor:" row_set_colour; "drawRect:" row_draw;
        "drawBackgroundInRect:" row_draw_behind; "drawSelectionInRect:" row_draw_chosen; "drawSeparatorInRect:" row_draw_no; "viewAtColumn:" row_view; "numberOfColumns" row_views; "selectionHighlightStyle" zero;
        "setSelectionHighlightStyle:" set_count; "isGroupRowStyle" view::no; "setGroupRowStyle:" ignored; "interiorBackgroundStyle" zero;
    }, class_does: &[] },
    Own { name: "NSTableCellView", parent: "NSView", keeps: keeping::<Box_>(), does: does! {
        "textField" cell_text; "setTextField:" cell_set_text; "imageView" cell_image; "setImageView:" cell_set_image; "objectValue" cell_value; "setObjectValue:" cell_set_value; "backgroundStyle" zero; "setBackgroundStyle:" set_count;
        "rowSizeStyle" zero; "setRowSizeStyle:" set_count; "draggingImageComponents" no_parts;
    }, class_does: &[] },
];

extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn set_count(_: Id, _: Sel, _: usize) {}
extern "C" fn no_column(_: Id, _: Sel) -> isize {
    -1
}
extern "C" fn no_image(_: Id, _: Sel, _: Id, _: Id) {}
extern "C" fn no_parts(_: Id, _: Sel) -> Id {
    list::make(&[])
}
extern "C" fn no_size(_: Id, _: Sel) -> Size {
    Size { width: -1., height: -1. }
}

fn it(object: Id) -> &'static Table {
    kept::<Table>(object)
}
fn column(object: Id) -> &'static Column {
    kept::<Column>(object)
}

// Columns.

extern "C" fn column_init_plain(object: Id, _: Sel) -> Id {
    object
}
extern "C" fn column_init(object: Id, _: Sel, name: Id) -> Id {
    column(object).name.set_copy(name);
    object
}
fn column_changed(object: Id) {
    let of = column(object).of.get();
    if !of.is_null() {
        relay(of);
    }
}
macro_rules! of_column {
    ($($get:ident $set:ident $field:ident $how:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            column(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            column(object).$field.$how(value);
            column_changed(object);
        }
    )*};
}
of_column! {
    column_name column_set_name name set_copy Id;
    column_title_or_none column_set_title title set_copy Id;
    column_cell_or_none column_set_cell cell set Id;
    column_sort column_set_sort sort set Id;
    column_tip column_set_tip tip set_copy Id;
    column_width column_set_width_only width set f64;
    column_least column_set_least least set f64;
    column_most column_set_most most set f64;
    column_hidden column_set_hidden hidden set bool;
    column_may column_set_may may set bool;
    column_sizes column_set_sizes sizes set usize;
}
extern "C" fn column_title(object: Id, name: Sel) -> Id {
    let own = column_title_or_none(object, name);
    if own.is_null() { text::make("") } else { own }
}
extern "C" fn column_set_width(object: Id, name: Sel, wide: f64) {
    let own = column(object);
    column_set_width_only(object, name, wide.min(own.most.get()).max(own.least.get()));
}
extern "C" fn column_cell(object: Id, name: Sel) -> Id {
    if column_cell_or_none(object, name).is_null() {
        let new = objc::new("NSTextFieldCell");
        column(object).cell.set(new);
        objc::release(new);
    }
    column_cell_or_none(object, name)
}
extern "C" fn column_cell_at(object: Id, name: Sel, _: isize) -> Id {
    column_cell(object, name)
}
extern "C" fn column_of(object: Id, _: Sel) -> Id {
    column(object).of.get()
}
extern "C" fn column_fit(object: Id, name: Sel) {
    let wide = control::text_width(&text::shown(column_title(object, name)), control::font(11., false)) + 12.;
    column_set_width(object, name, wide);
}

fn all_columns(object: Id) -> Vec<Id> {
    it(object).columns.borrow().iter().map(Held::get).collect()
}
/// From where each column is, and how wide.
fn places(object: Id) -> Vec<(f64, f64)> {
    let gap = it(object).gap.get().width;
    let mut x = 0.;
    let all = all_columns(object);
    let mut places: Vec<(f64, f64)> = all.iter().map(|&one| {
        let own = column(one);
        let wide = if own.hidden.get() { 0. } else { own.width.get() + gap };
        x += wide;
        (x - wide, wide)
    }).collect();
    // The last one has what is left.
    let room = room_of(object).width;
    if let Some(n) = all.iter().rposition(|&one| !column(one).hidden.get())
        && x < room
        && column(all[n]).sizes.get() & 1 != 0
    {
        places[n].1 = (places[n].1 + room - x).min(column(all[n]).most.get());
    }
    places
}
fn room_of(object: Id) -> Size {
    let parent = view(object).parent.get();
    if !parent.is_null() && objc::is_kind(parent, objc::class("NSClipView")) { view::size(parent) } else { view::size(object) }
}
extern "C" fn add_column(object: Id, _: Sel, new: Id) {
    column(new).of.set(object);
    it(object).columns.borrow_mut().push(Held::with(new));
    fresh(object);
}
extern "C" fn remove_column(object: Id, _: Sel, old: Id) {
    column(old).of.set(null_mut());
    it(object).columns.borrow_mut().retain(|one| one.get() != old);
    fresh(object);
}
extern "C" fn columns(object: Id, _: Sel) -> Id {
    list::make(&all_columns(object))
}
extern "C" fn column_count(object: Id, _: Sel) -> isize {
    it(object).columns.borrow().len() as isize
}
extern "C" fn column_at_name(object: Id, _: Sel, name: Id) -> isize {
    all_columns(object).into_iter().position(|one| found::alike(column(one).name.get(), name)).map_or(-1, |at| at as isize)
}
extern "C" fn column_named(object: Id, name: Sel, wanted: Id) -> Id {
    usize::try_from(column_at_name(object, name, wanted)).map_or(null_mut(), |at| all_columns(object)[at])
}
extern "C" fn move_column(object: Id, _: Sel, from: usize, to: usize) {
    let mut all = it(object).columns.borrow_mut();
    if from < all.len() && to < all.len() {
        let one = all.remove(from);
        all.insert(to, one);
        drop(all);
        fresh(object);
    }
}

// Its rows.

extern "C" fn init(object: Id, name: Sel, r: Rect) -> Id {
    let object = view::init_frame(object, name, r);
    let head = objc::new("NSTableHeaderView");
    kept::<Head>(head).of.set(object);
    it(object).head.set(head);
    objc::release(head);
    let wide = r.size.width;
    view::set_frame(head, name, Rect::new(0., 0., wide, 23.));
    object
}
extern "C" fn end(object: Id, name: Sel) {
    for one in all_columns(object) {
        column(one).of.set(null_mut());
    }
    if !it(object).head.get().is_null() {
        kept::<Head>(it(object).head.get()).of.set(null_mut());
    }
    objc::plain_dealloc(object, name);
}
extern "C" fn source(object: Id, _: Sel) -> Id {
    it(object).source.get()
}
extern "C" fn set_source(object: Id, _: Sel, from: Id) {
    it(object).source.set(from);
    it(object).new.set(true);
    redraw(object);
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    it(object).delegate.get()
}
extern "C" fn set_delegate(object: Id, _: Sel, who: Id) {
    it(object).delegate.set(who);
    it(object).new.set(true);
    redraw(object);
}
fn told(object: Id, what: Sel) -> Option<Id> {
    let who = it(object).delegate.get();
    (!who.is_null() && objc::responds(who, what)).then_some(who)
}
/// Whether the program gives views for its cells.
fn by_views(object: Id) -> bool {
    told(object, sel!("tableView:viewForTableColumn:row:")).is_some()
}
fn count(object: Id) {
    let own = it(object);
    let from = own.source.get();
    let count = if !from.is_null() && objc::responds(from, sel!("numberOfRowsInTableView:")) { send!(from, "numberOfRowsInTableView:", object; isize).max(0) as usize } else { 0 };
    own.count.set(count);
    heights(object);
}
fn heights(object: Id) {
    let own = it(object);
    let mut tops = Vec::new();
    if let Some(who) = told(object, sel!("tableView:heightOfRow:")) {
        let mut y = 0.;
        for n in 0..own.count.get() {
            tops.push(y);
            y += send!(who, "tableView:heightOfRow:", object, n as isize; f64) + own.gap.get().height;
        }
        tops.push(y);
    }
    *own.tops.borrow_mut() = tops;
}
fn top_of(object: Id, row: usize) -> f64 {
    let own = it(object);
    own.tops.borrow().get(row).copied().unwrap_or_else(|| row as f64 * (own.row.get() + own.gap.get().height))
}
fn row_near(object: Id, y: f64) -> usize {
    let own = it(object);
    let tops = own.tops.borrow();
    if tops.is_empty() { (y / (own.row.get() + own.gap.get().height)).max(0.) as usize } else { tops.partition_point(|&top| top <= y).saturating_sub(1) }
}
/// The rows are read when somebody needs them first.
fn known(object: Id) -> &'static Table {
    let own = it(object);
    if own.new.replace(false) {
        reload(object, core::ptr::null());
    }
    own
}
fn drop_rows(object: Id) {
    let old = core::mem::take(&mut *it(object).rows.borrow_mut());
    for row in old.into_values() {
        drop_row(object, &row);
    }
}
fn drop_row(object: Id, row: &Held) {
    let own = kept::<Row>(row.get());
    for (_, cell) in own.cells.take() {
        send!(cell.get(), "removeFromSuperview"; ());
        // Those with a name can be another row's.
        let mut spare = it(object).spare.borrow_mut();
        if !view(cell.get()).name.get().is_null() && spare.len() < 64 {
            spare.push(cell);
        }
    }
    if let Some(who) = told(object, sel!("tableView:didRemoveRowView:forRow:")) {
        send!(who, "tableView:didRemoveRowView:forRow:", object, row.get(), own.at.get() as isize; ());
    }
    send!(row.get(), "removeFromSuperview"; ());
}
extern "C" fn reload(object: Id, _: Sel) {
    let own = it(object);
    own.new.set(false);
    drop_rows(object);
    count(object);
    let count = own.count.get();
    own.chosen.borrow_mut().retain(|&row| row < count);
    fit(object);
    redraw(object);
}
fn fresh(object: Id) {
    it(object).new.set(true);
    relay(object);
}
/// The same rows lie otherwise.
fn relay(object: Id) {
    let own = it(object);
    fit(object);
    for (&n, row) in &*own.rows.borrow() {
        lay_row(object, row.get(), n);
    }
    redraw(object);
    if !own.head.get().is_null() {
        redraw(own.head.get());
    }
}
extern "C" fn reload_some(object: Id, _: Sel, rows: Id, _: Id) {
    for row in list::places_of(rows).iter() {
        let old = it(object).rows.borrow_mut().remove(&row);
        if let Some(old) = old {
            drop_row(object, &old);
        }
    }
    redraw(object);
}
extern "C" fn recount(object: Id, name: Sel) {
    reload(object, name);
}
extern "C" fn view_heights(object: Id, _: Sel, _: Id) {
    heights(object);
    relay(object);
}
extern "C" fn insert(object: Id, name: Sel, rows: Id, _: usize) {
    known(object);
    // What was chosen goes down with its rows.
    let chosen = &it(object).chosen;
    for row in list::places_of(rows).iter() {
        let moved = chosen.borrow().iter().map(|&one| if one >= row { one + 1 } else { one }).collect();
        *chosen.borrow_mut() = moved;
    }
    reload(object, name);
}
extern "C" fn remove(object: Id, name: Sel, rows: Id, _: usize) {
    known(object);
    let chosen = &it(object).chosen;
    let before = chosen.borrow().len();
    for row in list::places_of(rows).iter().rev() {
        let moved = chosen.borrow().iter().filter(|&&one| one != row).map(|&one| if one > row { one - 1 } else { one }).collect();
        *chosen.borrow_mut() = moved;
    }
    let after = chosen.borrow().len();
    reload(object, name);
    if before != after {
        say_chosen(object);
    }
}
extern "C" fn move_row(object: Id, name: Sel, from: usize, to: usize) {
    let chosen = &it(object).chosen;
    let is = chosen.borrow().contains(&from);
    let mut all: BTreeSet<usize> = chosen.borrow().iter().filter(|&&one| one != from).map(|&one| if one > from { one - 1 } else { one }).map(|one| if one >= to { one + 1 } else { one }).collect();
    if is {
        all.insert(to);
    }
    *chosen.borrow_mut() = all;
    reload(object, name);
}
extern "C" fn row_count(object: Id, _: Sel) -> isize {
    known(object).count.get() as isize
}
/// As large as all rows, and as it is seen at least.
pub fn fit(object: Id) {
    let own = it(object);
    let room = room_of(object);
    let in_clip = view::around(object, "NSClipView") == view(object).parent.get() && !view(object).parent.get().is_null();
    let wide: f64 = places(object).iter().map(|one| one.1).sum();
    let high = top_of(object, own.count.get());
    let size = Size { width: if in_clip { wide.max(room.width) } else { wide }, height: if in_clip { high.max(room.height) } else { high } };
    if view::size(object) != size {
        view::set_frame_size(object, core::ptr::null(), size);
    }
    let head = own.head.get();
    if !head.is_null() && view::size(head).width != size.width {
        let high = view::size(head).height;
        view::set_frame_size(head, core::ptr::null(), Size { width: size.width, height: high });
    }
}
extern "C" fn fit_now(object: Id, _: Sel) {
    fit(object);
}

/// The view of a row, made if there is none.
fn row_view_of(object: Id, n: usize) -> Id {
    if let Some(row) = it(object).rows.borrow().get(&n) {
        return row.get();
    }
    let given = told(object, sel!("tableView:rowViewForRow:")).map_or(null_mut::<u8>(), |who| send!(who, "tableView:rowViewForRow:", object, n as isize));
    let row = if given.is_null() { objc::autorelease(objc::new("NSTableRowView")) } else { given };
    let own = kept::<Row>(row);
    own.at.set(n);
    own.chosen.set(it(object).chosen.borrow().contains(&n));
    it(object).rows.borrow_mut().insert(n, Held::with(row));
    let who = it(object).delegate.get();
    for (at, column) in all_columns(object).into_iter().enumerate() {
        let cell = send!(who, "tableView:viewForTableColumn:row:", object, column, n as isize);
        if !cell.is_null() {
            own.cells.borrow_mut().push((at, Held::with(cell)));
            view::add(row, core::ptr::null(), cell);
        }
    }
    lay_row(object, row, n);
    view::add(object, core::ptr::null(), row);
    if let Some(who) = told(object, sel!("tableView:didAddRowView:forRow:")) {
        send!(who, "tableView:didAddRowView:forRow:", object, row, n as isize; ());
    }
    row
}
fn lay_row(object: Id, row: Id, n: usize) {
    let r = row_rect(object, core::ptr::null(), n as isize);
    view::place(row, r);
    let (places, gap) = (places(object), it(object).gap.get());
    for (at, cell) in &*kept::<Row>(row).cells.borrow() {
        let Some(&(x, wide)) = places.get(*at) else { continue };
        view::place(cell.get(), Rect::new(x + gap.width / 2., gap.height / 2., (wide - gap.width).max(0.), r.size.height - gap.height));
        if (wide == 0.) != view(cell.get()).hidden.get() {
            send!(cell.get(), "setHidden:", wide == 0.; ());
        }
    }
}
/// Views are there for the rows that are seen.
extern "C" fn will_draw(object: Id, name: Sel) {
    let own = known(object);
    if !by_views(object) {
        return;
    }
    let seen = view::visible(object, name);
    let (first, last) = (row_near(object, seen.at.y), (row_near(object, seen.top()) + 1).min(own.count.get()));
    let gone: Vec<usize> = own.rows.borrow().keys().copied().filter(|n| *n + 2 < first || *n > last + 2).collect();
    for n in gone {
        let old = own.rows.borrow().get(&n).map(|row| Held::with(row.get()));
        // Where the person writes stays.
        let window = view(object).window.get();
        let writes = !window.is_null() && !window::first(window).is_null() && old.as_ref().is_some_and(|row| view::is_view(window::first(window)) && view::is_in(window::first(window), name, row.get()));
        if !writes && let Some(old) = old {
            own.rows.borrow_mut().remove(&n);
            drop_row(object, &old);
        }
    }
    for n in first..last {
        row_view_of(object, n);
    }
}
extern "C" fn make_view(object: Id, _: Sel, name: Id, _: Id) -> Id {
    let mut spare = it(object).spare.borrow_mut();
    let at = spare.iter().position(|one| found::alike(view(one.get()).name.get(), name));
    at.map_or(null_mut(), |at| {
        let one = spare.remove(at);
        objc::autorelease(objc::retain(one.get()))
    })
}
extern "C" fn view_at(object: Id, _: Sel, column: isize, row: isize, makes: bool) -> Id {
    let rows = row_view_at(object, core::ptr::null(), row, makes);
    if rows.is_null() || column < 0 { null_mut() } else { row_view(rows, core::ptr::null(), column) }
}
extern "C" fn row_view_at(object: Id, _: Sel, row: isize, makes: bool) -> Id {
    let own = known(object);
    let Some(n) = usize::try_from(row).ok().filter(|&n| n < own.count.get()) else { return null_mut() };
    let there = own.rows.borrow().get(&n).map(Held::get);
    match there {
        Some(row) => row,
        None if makes && by_views(object) => row_view_of(object, n),
        None => null_mut(),
    }
}
extern "C" fn row_of(object: Id, name: Sel, inner: Id) -> isize {
    it(object).rows.borrow().iter().find(|(_, row)| view::is_in(inner, name, row.get())).map_or(-1, |(&n, _)| n as isize)
}
extern "C" fn column_of_view(object: Id, name: Sel, inner: Id) -> isize {
    it(object).rows.borrow().values().find_map(|row| kept::<Row>(row.get()).cells.borrow().iter().find(|cell| view::is_in(inner, name, cell.1.get())).map(|cell| cell.0 as isize)).unwrap_or(-1)
}
extern "C" fn each_row(object: Id, _: Sel, block: Id) {
    let all: Vec<(usize, Id)> = it(object).rows.borrow().iter().map(|(&n, row)| (n, row.get())).collect();
    for (n, row) in all {
        block::call_two(block, row as usize, n);
    }
}

// Where they are.

extern "C" fn row_at(object: Id, _: Sel, at: Point) -> isize {
    let n = row_near(object, at.y);
    if at.y < 0. || n >= known(object).count.get() { -1 } else { n as isize }
}
extern "C" fn column_at(object: Id, _: Sel, at: Point) -> isize {
    places(object).iter().position(|one| (one.0..one.0 + one.1).contains(&at.x)).map_or(-1, |n| n as isize)
}
extern "C" fn row_rect(object: Id, _: Sel, row: isize) -> Rect {
    let Ok(n) = usize::try_from(row) else { return Rect::default() };
    let top = top_of(object, n);
    Rect::new(0., top, view::size(object).width, top_of(object, n + 1) - top)
}
extern "C" fn column_rect(object: Id, _: Sel, n: isize) -> Rect {
    let all = places(object);
    usize::try_from(n).ok().and_then(|n| all.get(n)).map_or_else(Rect::default, |one| Rect::new(one.0, 0., one.1, view::size(object).height))
}
extern "C" fn cell_rect(object: Id, name: Sel, column: isize, row: isize) -> Rect {
    let gap = it(object).gap.get();
    column_rect(object, name, column).common(&row_rect(object, name, row)).within(gap.width / 2., gap.height / 2.)
}
extern "C" fn rows_in(object: Id, _: Sel, r: Rect) -> found::Range {
    let count = known(object).count.get();
    let (first, last) = (row_near(object, r.at.y).min(count), (row_near(object, r.top()) + 1).min(count));
    found::Range { at: first, count: last - first }
}
extern "C" fn show_row(object: Id, name: Sel, row: isize) {
    known(object);
    let mut r = row_rect(object, name, row);
    // It is not moved sideways for that.
    let seen = view::visible(object, name);
    (r.at.x, r.size.width) = (seen.at.x, seen.size.width.min(1.));
    bars::show_rect(object, r);
}
extern "C" fn show_column(object: Id, name: Sel, n: isize) {
    let mut r = column_rect(object, name, n);
    let seen = view::visible(object, name);
    (r.at.y, r.size.height) = (seen.at.y, 1.);
    bars::show_rect(object, r);
}

macro_rules! of_table {
    ($($get:ident $set:ident $field:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            it(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            it(object).$field.set(value);
            relay(object);
        }
    )*};
}
of_table! {
    row_high set_row_high row f64;
    gap set_gap gap Size;
    stripes set_stripes stripes bool;
    grid set_grid grid usize;
    many set_many many bool;
    none set_none none bool;
    twice_only set_twice_only twice usize;
    style set_style style isize;
}
holds! { Table;
    behind_or_none set_behind behind set;
    name set_name name set_copy;
    sort set_sort sort set_copy;
    head set_head_only head set;
}
extern "C" fn twice(object: Id, name: Sel) -> Sel {
    twice_only(object, name) as Sel
}
extern "C" fn set_twice(object: Id, name: Sel, what: Sel) {
    set_twice_only(object, name, what as usize);
}
extern "C" fn sizes_columns(object: Id, _: Sel) -> bool {
    it(object).columns_too.get()[1]
}
extern "C" fn set_sizes_columns(object: Id, _: Sel, is: bool) {
    it(object).columns_too.set([it(object).columns_too.get()[0], is]);
}
extern "C" fn behind(object: Id, name: Sel) -> Id {
    let own = behind_or_none(object, name);
    if own.is_null() { colour::of(look::FIELD) } else { own }
}
extern "C" fn set_head(object: Id, name: Sel, new: Id) {
    if !new.is_null() && objc::is_kind(new, objc::class("NSTableHeaderView")) {
        kept::<Head>(new).of.set(object);
    }
    set_head_only(object, name, new);
    let scroll = view::around(object, "NSScrollView");
    if !scroll.is_null() {
        bars::heads(scroll);
    }
}
/// The titles above a view, if it is a table with some.
pub fn head_of(object: Id) -> Id {
    if !object.is_null() && objc::is_kind(object, objc::class("NSTableView")) { it(object).head.get() } else { null_mut() }
}

// Choosing.

fn say_chosen(object: Id) {
    app::say_to(it(object).delegate.get(), "tableViewSelectionDidChange:", "NSTableViewSelectionDidChangeNotification", object);
}
fn set_chosen(object: Id, new: BTreeSet<usize>, asks: bool) {
    let own = known(object);
    if *own.chosen.borrow() == new {
        return;
    }
    if asks && !app::ask(own.delegate.get(), "selectionShouldChangeInTableView:", object, true) {
        return;
    }
    let who = told(object, sel!("tableView:shouldSelectRow:")).filter(|_| asks);
    let old = own.chosen.borrow().clone();
    let new: BTreeSet<usize> = new.into_iter().filter(|n| *n < own.count.get() && (old.contains(n) || who.is_none_or(|who| send!(who, "tableView:shouldSelectRow:", object, *n as isize; bool)))).collect();
    if asks && new.is_empty() && !own.none.get() || new == old {
        return;
    }
    for &n in old.symmetric_difference(&new) {
        let row = own.rows.borrow().get(&n).map(Held::get);
        if let Some(row) = row {
            send!(row, "setSelected:", new.contains(&n); ());
        }
        view::redraw_in(object, row_rect(object, core::ptr::null(), n as isize));
    }
    *own.chosen.borrow_mut() = new;
    say_chosen(object);
}
extern "C" fn chosen(object: Id, _: Sel) -> isize {
    let own = known(object);
    let all = own.chosen.borrow();
    own.last.get().filter(|last| all.contains(last)).or_else(|| all.last().copied()).map_or(-1, |n| n as isize)
}
extern "C" fn all_chosen(object: Id, _: Sel) -> Id {
    list::make_places(known(object).chosen.borrow().iter().copied().collect())
}
extern "C" fn chosen_count(object: Id, _: Sel) -> isize {
    known(object).chosen.borrow().len() as isize
}
extern "C" fn is_chosen(object: Id, _: Sel, row: isize) -> bool {
    usize::try_from(row).is_ok_and(|n| known(object).chosen.borrow().contains(&n))
}
extern "C" fn choose(object: Id, _: Sel, rows: Id, more: bool) {
    let mut new: BTreeSet<usize> = if more { known(object).chosen.borrow().clone() } else { BTreeSet::new() };
    new.extend(list::places_of(rows).iter());
    it(object).last.set(new.last().copied());
    set_chosen(object, new, false);
}
extern "C" fn choose_one(object: Id, name: Sel, row: usize, more: bool) {
    choose(object, name, list::make_places([row].into_iter().collect()), more);
}
extern "C" fn leave_one(object: Id, _: Sel, row: usize) {
    let mut new = known(object).chosen.borrow().clone();
    new.remove(&row);
    set_chosen(object, new, false);
}
extern "C" fn leave_all(object: Id, _: Sel, _: Id) {
    if it(object).none.get() {
        set_chosen(object, BTreeSet::new(), true);
    }
}
extern "C" fn choose_all(object: Id, _: Sel, _: Id) {
    if it(object).many.get() {
        set_chosen(object, (0..known(object).count.get()).collect(), true);
    }
}
extern "C" fn clicked_row(object: Id, _: Sel) -> isize {
    it(object).clicked.get().0
}
extern "C" fn clicked_column(object: Id, _: Sel) -> isize {
    it(object).clicked.get().1
}
extern "C" fn keys(object: Id, _: Sel) -> bool {
    redraw(object);
    for row in it(object).rows.borrow().values() {
        redraw(row.get());
    }
    true
}
/// Choose a row as the person does: with Shift all up to it, with Control it too.
fn choose_as(object: Id, n: usize, flags: usize) {
    let own = known(object);
    let old = own.chosen.borrow().clone();
    let new = if own.many.get() && flags & event::SHIFT != 0 {
        let from = own.from.get().unwrap_or(n);
        (from.min(n)..=from.max(n)).collect()
    } else if own.many.get() && flags & event::COMMAND != 0 {
        own.from.set(Some(n));
        let mut new = old;
        if !new.remove(&n) {
            new.insert(n);
        }
        new
    } else {
        own.from.set(Some(n));
        BTreeSet::from([n])
    };
    own.last.set(Some(n));
    set_chosen(object, new, true);
}
extern "C" fn pressed(object: Id, name: Sel, event: Id) {
    if !control(object).enabled.get() {
        return;
    }
    let (own, its, at) = (known(object), event::event(event), view::place_of(object, event));
    let (row, col) = (row_at(object, name, at), column_at(object, name, at));
    own.clicked.set((row, col));
    end_writing(object);
    let Ok(n) = usize::try_from(row) else {
        return leave_all(object, name, null_mut());
    };
    // A box in the cell takes the press.
    if !by_views(object) && col >= 0 && toggles(object, col as usize, n) {
        return;
    }
    // Several chosen rows can be dragged at once: only when the button is up is it this one.
    let waits = own.many.get() && its.flags.get() & (event::SHIFT | event::COMMAND) == 0 && its.clicks.get() == 1 && own.chosen.borrow().contains(&n) && own.chosen.borrow().len() > 1;
    if !waits {
        choose_as(object, n, its.flags.get());
    }
    let can_go = gives_rows(object);
    let mut went = false;
    if own.many.get() || can_go {
        app::follow(|event| {
            if can_go && event::event(event).kind.get() == event::DRAGGED {
                let now = view::place_of(object, event);
                if (now.x - at.x).abs() < 4. && (now.y - at.y).abs() < 4. {
                    return true;
                }
                went = give_rows(object, n);
                return !went;
            }
            if !own.many.get() {
                return true;
            }
            let row = row_at(object, name, view::place_of(object, event));
            if row >= 0 && row as usize != n && event::event(event).kind.get() == event::DRAGGED {
                choose_as(object, row as usize, event::SHIFT);
                show_row(object, name, row);
            }
            true
        });
    }
    if went {
        return;
    }
    if waits {
        choose_as(object, n, 0);
    }
    if its.clicks.get() == 2 {
        if own.twice.get() != 0 {
            app::act(own.twice.get() as Sel, control(object).target.get(), object);
        } else if col >= 0 {
            edit(object, name, col, row, event, true);
        }
    } else {
        control::act(object);
    }
}

// Rows that are dragged, and what is dragged to them (ADR-0585).

extern "C" fn set_gives(object: Id, _: Sel, mask: usize, here: bool) {
    let mut gives = it(object).gives.get();
    gives[usize::from(here)] = mask;
    it(object).gives.set(gives);
}
extern "C" fn gives(object: Id, _: Sel, here: bool) -> usize {
    it(object).gives.get()[usize::from(here)]
}
/// The context is 0 outside of the program.
extern "C" fn gives_so(object: Id, _: Sel, _: Id, context: isize) -> usize {
    it(object).gives.get()[usize::from(context != 0)]
}
fn gives_rows(object: Id) -> bool {
    let who = it(object).source.get();
    objc::responds(who, sel!("tableView:pasteboardWriterForRow:")) || objc::responds(who, sel!("tableView:writeRowsWithIndexes:toPasteboard:"))
}
fn rows_of(all: &BTreeSet<usize>) -> Id {
    let mut places = wolfos_cocoa::places::Places::default();
    for &n in all {
        places.add(n..n + 1);
    }
    list::make_places(places)
}
/// Drag the chosen rows, or this one; false if they are not to go.
fn give_rows(object: Id, n: usize) -> bool {
    let own = it(object);
    let chosen = own.chosen.borrow().clone();
    let rows = if chosen.contains(&n) { chosen } else { BTreeSet::from([n]) };
    let board = send!(objc::class("NSPasteboard").cast(), "pasteboardWithName:", text::make(app::DRAGGED));
    send!(board, "clearContents"; isize);
    let who = own.source.get();
    let any = if objc::responds(who, sel!("tableView:pasteboardWriterForRow:")) {
        let all: Vec<Id> = rows.iter().map(|&n| send!(who, "tableView:pasteboardWriterForRow:", object, n as isize)).filter(|one| !one.is_null()).collect();
        !all.is_empty() && send!(board, "writeObjects:", list::make(&all); bool)
    } else {
        send!(who, "tableView:writeRowsWithIndexes:toPasteboard:", object, rows_of(&rows), board; bool)
    };
    if any {
        own.dragged.replace(rows);
        drag::begin_with(object, objc::autorelease(objc::new("NSDraggingSession")), object);
    }
    any
}
extern "C" fn gives_now(object: Id, _: Sel, session: Id, at: Point) {
    let who = it(object).source.get();
    if objc::responds(who, sel!("tableView:draggingSession:willBeginAtPoint:forRowIndexes:")) {
        send!(who, "tableView:draggingSession:willBeginAtPoint:forRowIndexes:", object, session, at, rows_of(&it(object).dragged.borrow()); ());
    }
}
extern "C" fn gave(object: Id, _: Sel, session: Id, at: Point, done: usize) {
    let who = it(object).source.get();
    if objc::responds(who, sel!("tableView:draggingSession:endedAtPoint:operation:")) {
        send!(who, "tableView:draggingSession:endedAtPoint:operation:", object, session, at, done; ());
    }
}
extern "C" fn set_drop(object: Id, _: Sel, row: isize, how: usize) {
    it(object).drop.set(Some((row, how)));
}
extern "C" fn drop_over(object: Id, _: Sel, info: Id) -> usize {
    let own = known(object);
    let who = own.source.get();
    if !objc::responds(who, sel!("tableView:validateDrop:proposedRow:proposedDropOperation:")) {
        return 0;
    }
    let at = view::from_window(object).of(send!(info, "draggingLocation"; Point));
    let count = own.count.get();
    let n = row_near(object, at.y).min(count);
    // Near its edges it is between two rows.
    let (row, how) = if n >= count {
        (count, 1)
    } else {
        let (top, next) = (top_of(object, n), top_of(object, n + 1));
        let part = (at.y - top) / (next - top).max(1.);
        if part < 0.25 { (n, 1) } else if part > 0.75 { (n + 1, 1) } else { (n, 0) }
    };
    let before = own.drop.replace(Some((row as isize, how)));
    let does = send!(who, "tableView:validateDrop:proposedRow:proposedDropOperation:", object, info, row as isize, how; usize);
    if does == 0 {
        own.drop.set(None);
    }
    if own.drop.get() != before {
        view::changed(object);
    }
    does
}
extern "C" fn drop_off(object: Id, _: Sel, _: Id) {
    if it(object).drop.replace(None).is_some() {
        view::changed(object);
    }
}
extern "C" fn drop_here(object: Id, _: Sel, info: Id) -> bool {
    let (who, place) = (it(object).source.get(), it(object).drop.get());
    let Some((row, how)) = place else { return false };
    objc::responds(who, sel!("tableView:acceptDrop:row:dropOperation:")) && send!(who, "tableView:acceptDrop:row:dropOperation:", object, info, row, how; bool)
}
/// Where it would be let go.
fn draw_drop(object: Id) {
    let Some((row, how)) = it(object).drop.get() else { return };
    let (wide, count) = (view::size(object).width, known(object).count.get());
    let n = usize::try_from(row).unwrap_or(0).min(count);
    let (top, next) = (top_of(object, n), if row < 0 { view::size(object).height } else { top_of(object, (n + 1).min(count)) });
    let ink = Colour::of(look::ACCENT);
    let line = |x, y, w, h| colour::fill(&colour::rect(Rect::new(x, y, w, h)), ink);
    if how == 1 {
        return line(0., (top - 1.).max(0.), wide, 2.);
    }
    line(0., top, wide, 2.);
    line(0., next - 2., wide, 2.);
    line(0., top, 2., next - top);
    line(wide - 2., top, 2., next - top);
}
extern "C" fn menu_for(object: Id, name: Sel, event: Id) -> Id {
    let at = view::place_of(object, event);
    it(object).clicked.set((row_at(object, name, at), column_at(object, name, at)));
    send!(object, "menu")
}
extern "C" fn typed(object: Id, name: Sel, event: Id) {
    let (own, its) = (known(object), event::event(event));
    let count = own.count.get();
    let now = usize::try_from(chosen(object, name)).ok();
    let page = (view::visible(object, name).size.height / (own.row.get() + own.gap.get().height)) as usize;
    let to = match its.plain_char() {
        Some('\u{f700}') => now.map_or(count.saturating_sub(1), |n| n.saturating_sub(1)),
        Some('\u{f701}') => now.map_or(0, |n| n + 1),
        Some('\u{f729}') => 0,
        Some('\u{f72b}') => count,
        Some('\u{f72c}') => now.unwrap_or(0).saturating_sub(page.max(1)),
        Some('\u{f72d}') => now.unwrap_or(0) + page.max(1),
        Some('a' | 'A') if its.flags.get() & event::COMMAND != 0 => return choose_all(object, name, null_mut()),
        Some(ch) if !own.no_seeking.get() && its.flags.get() & (event::COMMAND | event::CONTROL) == 0 && seek(object, ch, now) => return,
        _ => return send!(send!(object, "nextResponder"), "keyDown:", event; ()),
    };
    if count > 0 {
        let to = to.min(count - 1);
        choose_as(object, to, its.flags.get() & event::SHIFT);
        show_row(object, name, to as isize);
    }
}

extern "C" fn seeks(object: Id, _: Sel) -> bool {
    !it(object).no_seeking.get()
}
extern "C" fn set_seeks(object: Id, _: Sel, on: bool) {
    it(object).no_seeking.set(!on);
}
/// Choose the next row that begins with what is typed in one go; false if `ch` is no letter
/// of a search.
fn seek(object: Id, ch: char, now: Option<usize>) -> bool {
    const PAUSE: f64 = 1.;
    let (own, time) = (it(object), crate::found::dates::right_now());
    let wanted = {
        let mut sought = own.sought.borrow_mut();
        if time - sought.1 > PAUSE {
            sought.0.clear();
        }
        if ch.is_control() || ('\u{f700}'..='\u{f8ff}').contains(&ch) || ch == ' ' && sought.0.is_empty() {
            return false;
        }
        sought.0.extend(ch.to_lowercase());
        sought.1 = time;
        sought.0.clone()
    };
    let count = own.count.get();
    // A row that still fits stays; the first letter goes to the next one.
    let from = now.map_or(0, |n| n + usize::from(wanted.chars().nth(1).is_none()));
    let found = (0..count).map(|n| (from + n) % count).find(|&row| row_begins(object, row, &wanted));
    if let Some(row) = found {
        choose_as(object, row, 0);
        show_row(object, core::ptr::null(), row as isize);
    }
    true
}
fn row_begins(object: Id, row: usize, wanted: &str) -> bool {
    let shown = |text: Id| text::shown(text).to_lowercase();
    all_columns(object).into_iter().enumerate().any(|(n, column)| {
        let said = if let Some(who) = told(object, sel!("tableView:typeSelectStringForTableColumn:row:")) {
            shown(send!(who, "tableView:typeSelectStringForTableColumn:row:", object, column, row as isize))
        } else if by_views(object) {
            words_in(view_at(object, core::ptr::null(), n as isize, row as isize, true)).map_or_else(String::new, shown)
        } else {
            let own = ready(object, column, row);
            if own.is_null() { String::new() } else { shown(send!(own, "stringValue")) }
        };
        said.starts_with(wanted)
    })
}
/// The text of the first field in a view.
fn words_in(view_: Id) -> Option<Id> {
    if view_.is_null() {
        None
    } else if objc::is_kind(view_, objc::class("NSTextField")) {
        Some(send!(view_, "stringValue"))
    } else {
        view::children_of(view_).into_iter().find_map(words_in)
    }
}

// Cells of programs that give values, not views.

fn value(object: Id, column: Id, row: usize) -> Id {
    let from = it(object).source.get();
    if !from.is_null() && objc::responds(from, sel!("tableView:objectValueForTableColumn:row:")) { send!(from, "tableView:objectValueForTableColumn:row:", object, column, row as isize) } else { null_mut::<u8>() }
}
fn may_set(object: Id) -> Option<Id> {
    let from = it(object).source.get();
    (!from.is_null() && objc::responds(from, sel!("tableView:setObjectValue:forTableColumn:row:"))).then_some(from)
}
/// A cell's control, as it is for a row.
fn ready(object: Id, column: Id, row: usize) -> Id {
    let given = told(object, sel!("tableView:dataCellForTableColumn:row:")).map_or(null_mut::<u8>(), |who| send!(who, "tableView:dataCellForTableColumn:row:", object, column, row as isize));
    let cell = if given.is_null() { column_cell(column, core::ptr::null()) } else { given };
    let own = control::control_of(cell);
    if !own.is_null() {
        send!(own, "setObjectValue:", value(object, column, row); ());
        if let Some(who) = told(object, sel!("tableView:willDisplayCell:forTableColumn:row:")) {
            send!(who, "tableView:willDisplayCell:forTableColumn:row:", object, cell, column, row as isize; ());
        }
    }
    own
}
fn toggles(object: Id, col: usize, row: usize) -> bool {
    let column = all_columns(object)[col];
    let own = ready(object, column, row);
    let (Some(from), true) = (may_set(object), !own.is_null() && kept::<Column>(column).may.get() && objc::is_kind(own, objc::class("NSButton"))) else { return false };
    send!(own, "setNextState"; ());
    let new = found::number::whole(send!(own, "state"; isize) as i64);
    send!(from, "tableView:setObjectValue:forTableColumn:row:", object, new, column, row as isize; ());
    redraw(object);
    true
}
/// Write in a cell.
extern "C" fn edit(object: Id, name: Sel, col: isize, row: isize, _: Id, _: bool) {
    let (Ok(at), Ok(n)) = (usize::try_from(col), usize::try_from(row)) else { return };
    let Some(&column) = all_columns(object).get(at) else { return };
    if by_views(object) {
        // The cell's own field is where one writes.
        let cell = view_at(object, name, col, row, true);
        let field = if cell.is_null() { cell } else if objc::is_kind(cell, objc::class("NSTextField")) { cell } else if objc::is_kind(cell, objc::class("NSTableCellView")) { kept::<Box_>(cell).text.get() } else { null_mut() };
        if !field.is_null() && super::field::writes(field) {
            send!(field, "selectText:", object; ());
        }
        return;
    }
    let asks = told(object, sel!("tableView:shouldEditTableColumn:row:")).is_none_or(|who| send!(who, "tableView:shouldEditTableColumn:row:", object, column, row; bool));
    if !kept::<Column>(column).may.get() || may_set(object).is_none() || !asks {
        return;
    }
    let field = objc::autorelease(objc::new("NSTextField"));
    send!(field, "setBezeled:", false; ());
    send!(field, "setObjectValue:", value(object, column, n); ());
    send!(field, "setDelegate:", object; ());
    view::set_frame(field, name, cell_rect(object, name, col, row));
    view::add(object, name, field);
    it(object).field.set(field);
    it(object).writes.set((n, at));
    send!(field, "selectText:", object; ());
}
fn end_writing(object: Id) {
    let field = it(object).field.get();
    let window = view(object).window.get();
    if !field.is_null() && !window.is_null() {
        send!(window, "makeFirstResponder:", object; bool);
    }
}
extern "C" fn written(object: Id, _: Sel, note: Id) {
    let own = it(object);
    let field = own.field.get();
    if field.is_null() || send!(note, "object") != field {
        return;
    }
    objc::autorelease(objc::retain(field));
    own.field.set(null_mut());
    let (row, at) = own.writes.get();
    if let (Some(from), Some(&column)) = (may_set(object), all_columns(object).get(at)) {
        send!(from, "tableView:setObjectValue:forTableColumn:row:", object, send!(field, "objectValue"), column, row as isize; ());
    }
    send!(field, "removeFromSuperview"; ());
    redraw(object);
}
extern "C" fn edited_row(object: Id, _: Sel) -> isize {
    if it(object).field.get().is_null() { -1 } else { it(object).writes.get().0 as isize }
}
extern "C" fn edited_column(object: Id, _: Sel) -> isize {
    if it(object).field.get().is_null() { -1 } else { it(object).writes.get().1 as isize }
}

extern "C" fn draw_all(object: Id, name: Sel, r: Rect) {
    let own = known(object);
    colour::fill_with(r, behind(object, name));
    let (high, count) = (own.row.get() + own.gap.get().height, own.count.get());
    let first = row_near(object, r.at.y);
    if own.stripes.get() {
        // They go on where there are no rows.
        let mut n = first;
        loop {
            let top = if n <= count { top_of(object, n) } else { top_of(object, count) + (n - count) as f64 * high };
            if top >= r.top() {
                break;
            }
            let next = if n < count { top_of(object, n + 1) } else { top + high };
            if n % 2 == 1 {
                colour::fill(&colour::rect(Rect::new(r.at.x, top, r.size.width, next - top)), Colour::of(look::STRIPE));
            }
            n += 1;
        }
    }
    let views = by_views(object);
    let places = places(object);
    if !views {
        let strong = window::has_keys(object);
        for n in first..(row_near(object, r.top()) + 1).min(count) {
            let row = row_rect(object, name, n as isize);
            let is = own.chosen.borrow().contains(&n);
            if is {
                colour::fill(&colour::rect(row), Colour::of(if strong { look::ACCENT } else { 0xd3d7de }));
            }
            for (at, column) in all_columns(object).into_iter().enumerate() {
                let r = cell_rect(object, name, at as isize, n as isize);
                if r.size.width <= 0. {
                    continue;
                }
                let one = ready(object, column, n);
                if !one.is_null() {
                    control::draw_in(one, r, (is && strong).then_some(Colour::of(0xffffff)));
                }
            }
        }
    }
    let line = Colour::of(look::GRID);
    if own.grid.get() & 1 != 0 {
        for (x, wide) in places {
            if wide > 0. {
                colour::fill(&colour::rect(Rect::new(x + wide - 1., r.at.y, 1., r.size.height)), line);
            }
        }
    }
    if own.grid.get() & 2 != 0 {
        for n in first..(row_near(object, r.top()) + 1).min(count) {
            colour::fill(&colour::rect(Rect::new(r.at.x, top_of(object, n + 1) - 1., r.size.width, 1.)), line);
        }
    }
    draw_drop(object);
}

// The titles.

extern "C" fn head_of_table(object: Id, _: Sel) -> Id {
    kept::<Head>(object).of.get()
}
extern "C" fn head_set_table(object: Id, _: Sel, of: Id) {
    kept::<Head>(object).of.set(of);
}
fn head_places(object: Id) -> Vec<(f64, f64)> {
    let of = kept::<Head>(object).of.get();
    if of.is_null() { Vec::new() } else { places(of) }
}
extern "C" fn head_rect(object: Id, _: Sel, n: isize) -> Rect {
    usize::try_from(n).ok().and_then(|n| head_places(object).get(n).copied()).map_or_else(Rect::default, |one| Rect::new(one.0, 0., one.1, view::size(object).height))
}
extern "C" fn head_column(object: Id, _: Sel, at: Point) -> isize {
    head_places(object).iter().position(|one| (one.0..one.0 + one.1).contains(&at.x)).map_or(-1, |n| n as isize)
}
extern "C" fn head_draw(object: Id, _: Sel, _: Rect) {
    let r = view::area(object);
    colour::fill(&colour::rect(r), Colour::of(0xf5f6f9));
    colour::fill(&colour::rect(Rect::new(0., r.size.height - 1., r.size.width, 1.)), Colour::of(look::EDGE));
    let of = kept::<Head>(object).of.get();
    if of.is_null() {
        return;
    }
    let sorted = sort_of(of);
    for (n, (column, (x, wide))) in all_columns(of).into_iter().zip(places(of)).enumerate() {
        if wide <= 0. {
            continue;
        }
        if kept::<Head>(object).down.get() == Some(n) {
            colour::fill(&colour::rect(Rect::new(x, 0., wide, r.size.height - 1.)), Colour::of(0xe3e6ec));
        }
        control::draw_text(&text::shown(column_title(column, core::ptr::null())), control::font(11., false), Colour::of(look::TEXT), Rect::new(x + 5., 0., wide - 10., r.size.height - 1.), Align::Left);
        colour::fill(&colour::rect(Rect::new(x + wide - 1., 5., 1., r.size.height - 11.)), Colour::of(look::EDGE));
        if let Some((key, up)) = &sorted
            && !kept::<Column>(column).sort.get().is_null()
            && found::alike(send!(kept::<Column>(column).sort.get(), "key"), *key)
        {
            let (x, y, to) = (x + wide - 12., r.size.height / 2., if *up { -1.5 } else { 1.5 });
            colour::line(&colour::lines(&[(x - 3., y - to), (x, y + to), (x + 3., y - to)]), Colour::of(look::QUIET), 1.3);
        }
    }
}
fn sort_of(table: Id) -> Option<(Id, bool)> {
    let all = it(table).sort.get();
    if all.is_null() {
        return None;
    }
    list::items(all).first().map(|&one| (send!(one, "key"), send!(one, "ascending"; bool)))
}
extern "C" fn head_pressed(object: Id, name: Sel, event: Id) {
    let of = kept::<Head>(object).of.get();
    if of.is_null() {
        return;
    }
    let at = view::place_of(object, event);
    let all = all_columns(of);
    // At the edge between two the one before it is made wider or smaller.
    let edge = head_places(object).iter().rposition(|one| one.1 > 0. && (at.x - one.0 - one.1).abs() < 4.);
    if let Some(n) = edge.filter(|&n| sizes_columns(of, name) && kept::<Column>(all[n]).sizes.get() & 2 != 0) {
        let from = kept::<Column>(all[n]).width.get();
        app::follow(|event| {
            column_set_width(all[n], name, from + view::place_of(object, event).x - at.x);
            true
        });
        let info = pairs::make(&[(text::make("NSTableColumn"), all[n])]);
        return note::say_with("NSTableViewColumnDidResizeNotification", of, info);
    }
    let Ok(n) = usize::try_from(head_column(object, name, at)) else { return };
    let down = &kept::<Head>(object).down;
    down.set(Some(n));
    redraw(object);
    let mut is_in = true;
    app::follow(|event| {
        is_in = head_column(object, name, view::place_of(object, event)) == n as isize;
        true
    });
    down.set(None);
    redraw(object);
    if !is_in {
        return;
    }
    if let Some(who) = told(of, sel!("tableView:didClickTableColumn:")) {
        send!(who, "tableView:didClickTableColumn:", of, all[n]; ());
    }
    let wanted = kept::<Column>(all[n]).sort.get();
    if !wanted.is_null() {
        // The same once more is the other way round.
        let new = match sort_of(of) {
            Some((key, up)) if found::alike(key, send!(wanted, "key")) && up == send!(wanted, "ascending"; bool) => send!(wanted, "reversedSortDescriptor"),
            _ => wanted,
        };
        let old = it(of).sort.get();
        let old = if old.is_null() { list::make(&[]) } else { objc::autorelease(objc::retain(old)) };
        set_sort(of, name, list::make(&[new]));
        let from = it(of).source.get();
        if !from.is_null() && objc::responds(from, sel!("tableView:sortDescriptorsDidChange:")) {
            send!(from, "tableView:sortDescriptorsDidChange:", of, old; ());
        }
        redraw(object);
    }
}

// The views of rows and cells.

props! { Row;
    row_chosen row_set_chosen chosen bool;
}
holds! { Row;
    row_colour_or_none row_set_colour colour set;
}
extern "C" fn row_colour(object: Id, name: Sel) -> Id {
    let own = row_colour_or_none(object, name);
    if own.is_null() { colour::of(look::FIELD) } else { own }
}
fn table_of(row: Id) -> Id {
    view::around(row, "NSTableView")
}
extern "C" fn row_strong(object: Id, _: Sel) -> bool {
    let table = table_of(object);
    !table.is_null() && window::has_keys(table)
}
extern "C" fn row_draw(object: Id, _: Sel, _: Rect) {
    let r = view::area(object);
    send!(object, "drawBackgroundInRect:", r; ());
    if kept::<Row>(object).chosen.get() {
        send!(object, "drawSelectionInRect:", r; ());
    }
}
extern "C" fn row_draw_behind(object: Id, _: Sel, r: Rect) {
    let own = kept::<Row>(object).colour.get();
    if !own.is_null() {
        colour::fill_with(r, own);
    }
}
extern "C" fn row_draw_chosen(object: Id, name: Sel, r: Rect) {
    let table = table_of(object);
    // `NSTableViewSelectionHighlightStyleNone` shows nothing.
    if table.is_null() || it(table).style.get() != -1 {
        colour::fill(&colour::rect(r), Colour::of(if row_strong(object, name) { look::CHOSEN } else { 0xdcdfe5 }));
    }
}
extern "C" fn row_draw_no(_: Id, _: Sel, _: Rect) {}
extern "C" fn row_view(object: Id, _: Sel, column: isize) -> Id {
    kept::<Row>(object).cells.borrow().iter().find(|one| one.0 as isize == column).map_or(null_mut(), |one| one.1.get())
}
extern "C" fn row_views(object: Id, _: Sel) -> isize {
    kept::<Row>(object).cells.borrow().len() as isize
}
holds! { Box_;
    cell_text cell_set_text text set;
    cell_image cell_set_image image set;
    cell_value cell_set_value value set;
}
