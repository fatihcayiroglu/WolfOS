//! Programs whose windows are of files: `NSDocument` and `NSDocumentController`
//! (ADR-0582). A program says how one of its files is read and written; opening,
//! saving, what was changed and what is asked before it is lost is here.

use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    sync::atomic::{AtomicPtr, Ordering::*},
};

use super::{Known, app, control, menu, panel, window};
use crate::{
    block,
    found::{self, Held, dates, files, list, note, table, text, undo},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw::{get, maybe, put},
};

#[derive(Default)]
struct Document {
    url: Held,
    kind: Held,
    date: Held,
    name: Held,
    controllers: Held,
    /// What a file with a window connects, until the controller has it.
    window: Known,
    undo: Held,
    no_undo: Cell<bool>,
    changes: Cell<i64>,
    /// It is another in a way that nothing takes back.
    is_other: Cell<bool>,
    /// Which without a file this is, once it was asked.
    number: Cell<usize>,
    closes: Cell<bool>,
    /// What the last panel for saving said.
    said_kind: Held,
    panel: Known,
}
keeps!(Document);
#[derive(Default)]
struct Controller {
    all: Held,
    count: Cell<usize>,
}
keeps!(Controller);
/// Whom a document tells what a person answered, for what is here.
#[derive(Default)]
struct Answer(RefCell<Option<Box<dyn FnOnce(bool)>>>);
keeps!(Answer);

pub const CLASSES: &[Own] = &[
    Own { name: "NSDocument", parent: "NSObject", keeps: keeping::<Document>(), does: does! {
        "dealloc" end; "initWithType:error:" init_kind; "initWithContentsOfURL:ofType:error:" init_url; "initForURL:withContentsOfURL:ofType:error:" init_for; "initWithContentsOfFile:ofType:" init_file;
        "fileURL" url; "setFileURL:" set_url; "fileName" path; "setFileName:" set_path; "fileType" kind; "setFileType:" set_kind; "fileModificationDate" date; "setFileModificationDate:" set_date;
        "displayName" name; "setDisplayName:" set_name; "defaultDraftName" draft_name; "isDraft" no; "setDraft:" ignored;
        "readFromURL:ofType:error:" read_url; "readFromData:ofType:error:" read_data; "dataOfType:error:" data_of; "writeToURL:ofType:error:" write_url;
        "writeToURL:ofType:forSaveOperation:originalContentsURL:error:" write_for; "writeSafelyToURL:ofType:forSaveOperation:error:" write_safely; "fileAttributesToWriteToURL:ofType:forSaveOperation:originalContentsURL:error:" no_attributes;
        "keepBackupFile" no; "saveDocument:" save; "saveDocumentAs:" save_as; "saveDocumentTo:" save_to; "saveDocumentWithDelegate:didSaveSelector:contextInfo:" save_with;
        "saveToURL:ofType:forSaveOperation:error:" save_url; "saveToURL:ofType:forSaveOperation:delegate:didSaveSelector:contextInfo:" save_url_with; "saveToURL:ofType:forSaveOperation:completionHandler:" save_url_then;
        "runModalSavePanelForSaveOperation:delegate:didSaveSelector:contextInfo:" save_panel; "prepareSavePanel:" yes_with; "shouldRunSavePanelWithAccessoryView" yes; "fileTypeFromLastRunSavePanel" said_kind; "wolfKind:" chose_kind;
        "fileNameExtensionWasHiddenInLastRunSavePanel" no; "fileNameExtensionForType:saveOperation:" ending; "writableTypesForSaveOperation:" kinds_for; "revertDocumentToSaved:" revert; "revertToContentsOfURL:ofType:error:" revert_to;
        "isDocumentEdited" is_edited; "hasUnautosavedChanges" is_edited; "updateChangeCount:" change; "updateChangeCountWithToken:forSaveOperation:" change_with; "changeCountTokenForSaveOperation:" token; "undoManager" undo_manager; "setUndoManager:" set_undo_manager;
        "hasUndoManager" has_undo; "setHasUndoManager:" set_has_undo; "wolfClosesGroup:" closes_group; "wolfUndid:" undid; "wolfRedid:" redid;
        "canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:" can_close; "shouldCloseWindowController:delegate:shouldCloseSelector:contextInfo:" can_close_window; "close" close;
        "windowNibName" found::none; "makeWindowControllers" make_controllers; "windowControllerWillLoadNib:" ignored_too; "windowControllerDidLoadNib:" ignored_too; "windowControllers" controllers; "addWindowController:" add_controller;
        "removeWindowController:" remove_controller; "showWindows" show; "setWindow:" set_window; "windowForSheet" for_sheet; "presentError:" present; "presentError:modalForWindow:delegate:didPresentSelector:contextInfo:" present_in; "willPresentError:" block::same_with;
        "validateUserInterfaceItem:" can; "validateMenuItem:" can; "performActivityWithSynchronousWaiting:usingBlock:" activity; "performAsynchronousFileAccessUsingBlock:" access; "performSynchronousFileAccessUsingBlock:" access_now; "continueActivityUsingBlock:" access_now;
        "continueAsynchronousWorkOnMainThreadUsingBlock:" access_now; "canAsynchronouslyWriteToURL:ofType:forSaveOperation:" no_three; "unblockUserInteraction" block::nothing; "autosavedContentsFileURL" found::none; "setAutosavedContentsFileURL:" ignored_too;
        "scheduleAutosaving" block::nothing; "autosavingFileType" kind; "isInViewingMode" no; "isLocked" no; "isEntireFileLoaded" yes; "userActivity" found::none; "restorableStateEncodingKeyPaths" found::none;
    }, class_does: does! {
        "readableTypes" readable; "writableTypes" writable; "isNativeType:" is_native; "autosavesInPlace" no; "autosavesDrafts" no; "preservesVersions" no; "canConcurrentlyReadDocumentsOfType:" no_with; "usesUbiquitousStorage" no;
    } },
    Own { name: "NSDocumentController", parent: "NSObject", keeps: keeping::<Controller>(), does: does! {
        "init" begin; "documents" all; "addDocument:" add; "removeDocument:" remove; "currentDocument" current; "currentDirectory" folder; "documentForURL:" with_url; "documentForFileName:" with_path; "documentForWindow:" of_window; "hasEditedDocuments" any_edited;
        "newDocument:" new; "openDocument:" open; "saveAllDocuments:" save_all; "openUntitledDocumentAndDisplay:error:" open_new; "openUntitledDocumentOfType:display:" open_new_kind; "makeUntitledDocumentOfType:error:" make_new;
        "openDocumentWithContentsOfURL:display:error:" open_url; "openDocumentWithContentsOfURL:display:completionHandler:" open_url_then; "openDocumentWithContentsOfFile:display:" open_path; "makeDocumentWithContentsOfURL:ofType:error:" make_of;
        "makeDocumentForURL:withContentsOfURL:ofType:error:" make_for; "reopenDocumentForURL:withContentsOfURL:display:completionHandler:" reopen; "runModalOpenPanel:forTypes:" run_panel; "beginOpenPanel:forTypes:completionHandler:" begin_panel;
        "beginOpenPanelWithCompletionHandler:" begin_panel_then; "URLsFromRunningOpenPanel" from_panel; "defaultType" first_kind; "typeForContentsOfURL:error:" kind_of; "typeFromFileExtension:" kind_from; "fileExtensionsFromType:" endings_of; "documentClassForType:" class_for;
        "documentClassNames" class_names; "displayNameForType:" kind_name; "closeAllDocumentsWithDelegate:didCloseAllSelector:contextInfo:" close_all; "reviewUnsavedDocumentsWithAlertTitle:cancellable:delegate:didReviewAllSelector:contextInfo:" review;
        "recentDocumentURLs" recent; "noteNewRecentDocument:" note_document; "noteNewRecentDocumentURL:" note_url; "clearRecentDocuments:" clear_recent; "maximumRecentDocumentCount" most_recent; "wolfOpenRecent:" open_recent; "presentError:" present;
        "presentError:modalForWindow:delegate:didPresentSelector:contextInfo:" present_in; "willPresentError:" block::same_with; "validateUserInterfaceItem:" controller_can; "validateMenuItem:" controller_can; "autosavingDelay" zero; "setAutosavingDelay:" ignored_real;
    }, class_does: does! { "sharedDocumentController" shared; } },
    Own { name: "WolfAnswer", parent: "NSObject", keeps: keeping::<Answer>(), does: does! { "document:did:contextInfo:" answered; }, class_does: &[] },
];

/// The operations of saving: in its place, elsewhere from now on, and a copy.
const SAVE: usize = 0;
const SAVE_AS: usize = 1;
const SAVE_TO: usize = 2;

extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
extern "C" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn no_with(_: Id, _: Sel, _: Id) -> bool {
    false
}
extern "C" fn yes_with(_: Id, _: Sel, _: Id) -> bool {
    true
}
extern "C" fn no_three(_: Id, _: Sel, _: Id, _: Id, _: usize) -> bool {
    false
}
extern "C" fn no_attributes(_: Id, _: Sel, _: Id, _: Id, _: usize, _: Id, error: *mut Id) -> Id {
    maybe(error, null_mut());
    table::make(&[])
}
extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn ignored_too(_: Id, _: Sel, _: Id) {}
extern "C" fn ignored_real(_: Id, _: Sel, _: f64) {}
extern "C" fn zero(_: Id, _: Sel) -> f64 {
    0.
}

/// Tell somebody `document:did:contextInfo:`, by whatever name they have for it.
fn tell(who: Id, what: Sel, about: Id, did: bool, with: usize) {
    if !who.is_null() && !what.is_null() {
        // SAFETY: that is what such a message is, as documented.
        let does: extern "C" fn(Id, Sel, Id, bool, usize) = unsafe { core::mem::transmute(objc::msg_send as *const ()) };
        does(who, what, about, did, with);
    }
}
/// Somebody who goes on with this when told, and is gone then.
fn asked(then: impl FnOnce(bool) + 'static) -> (Id, Sel) {
    let new = objc::new("WolfAnswer");
    *kept::<Answer>(new).0.borrow_mut() = Some(Box::new(then));
    (new, sel!("document:did:contextInfo:"))
}
extern "C" fn answered(object: Id, _: Sel, _: Id, did: bool, _: usize) {
    let then = kept::<Answer>(object).0.borrow_mut().take();
    if let Some(then) = then {
        then(did);
        objc::autorelease(object);
    }
}

// What the program says of the kinds of its files.

fn info(key: &str) -> Vec<Id> {
    let all = send!(send!(objc::class("NSBundle").cast(), "mainBundle"), "objectForInfoDictionaryKey:", text::make(key));
    if objc::is_kind(all, objc::class("NSArray")) { list::items(all) } else { Vec::new() }
}
fn texts(of: Id, key: &str) -> Vec<String> {
    let all = if objc::is_kind(of, objc::class("NSDictionary")) { table::get_value(of, key) } else { null_mut() };
    if objc::is_kind(all, objc::class("NSArray")) {
        list::items(all).into_iter().map(text::shown).collect()
    } else if objc::is_kind(all, objc::class("NSString")) {
        alloc::vec![text::shown(all)]
    } else {
        Vec::new()
    }
}
struct Kind {
    /// What it is called in messages, first the one in use.
    names: Vec<String>,
    shown: String,
    endings: Vec<String>,
    class: String,
    writes: bool,
}
/// Endings of files whose kinds the system knows by name, for programs that say no more.
const KNOWN: &[(&str, &[&str])] = &[
    ("public.plain-text", &["txt", "text"]), ("public.text", &["txt", "text"]), ("public.utf8-plain-text", &["txt"]), ("public.rtf", &["rtf"]), ("public.html", &["html", "htm"]), ("public.xml", &["xml"]),
    ("public.json", &["json"]), ("public.png", &["png"]), ("public.jpeg", &["jpg", "jpeg"]), ("public.tiff", &["tiff", "tif"]), ("com.microsoft.bmp", &["bmp"]), ("com.compuserve.gif", &["gif"]), ("com.adobe.pdf", &["pdf"]),
    ("public.source-code", &["c", "h", "m", "cpp", "swift", "rs", "py"]), ("public.c-source", &["c"]), ("public.c-header", &["h"]), ("public.shell-script", &["sh"]), ("com.apple.property-list", &["plist"]), ("public.comma-separated-values-text", &["csv"]),
    ("public.data", &["*"]), ("public.item", &["*"]), ("public.content", &["*"]), ("public.executable", &["*"]),
];
fn kinds() -> Vec<Kind> {
    let said: Vec<(String, Vec<String>)> = ["UTExportedTypeDeclarations", "UTImportedTypeDeclarations"].iter().flat_map(|key| info(key)).map(|one| {
        let tags = table::get_value(one, "UTTypeTagSpecification");
        (texts(one, "UTTypeIdentifier").concat(), if tags.is_null() { Vec::new() } else { texts(tags, "public.filename-extension") })
    }).collect();
    info("CFBundleDocumentTypes").into_iter().map(|one| {
        let types = texts(one, "LSItemContentTypes");
        let shown = texts(one, "CFBundleTypeName").concat();
        let mut endings: Vec<String> = Vec::new();
        for kind in &types {
            endings.extend(said.iter().filter(|one| one.0 == *kind).flat_map(|one| one.1.clone()));
            endings.extend(KNOWN.iter().filter(|one| one.0 == kind).flat_map(|one| one.1.iter().map(ToString::to_string)));
        }
        if types.is_empty() {
            endings = texts(one, "CFBundleTypeExtensions");
        }
        let names = types.into_iter().chain([shown.clone()]).collect();
        Kind { names, shown, endings, class: texts(one, "NSDocumentClass").concat(), writes: texts(one, "CFBundleTypeRole").concat() == "Editor" }
    }).collect()
}
fn kind_called(name: &str) -> Option<Kind> {
    kinds().into_iter().find(|kind| kind.names.iter().any(|one| one == name))
}
fn first_name(kind: &Kind) -> Id {
    text::make(kind.names.first().map_or("", |name| name))
}
fn class_of_kind(kind: &Kind) -> Id {
    if kind.class.is_empty() { null_mut() } else { objc::class(&kind.class).cast() }
}
/// Whether the program is one that has documents by itself.
fn has_kinds() -> bool {
    kinds().iter().any(|kind| !class_of_kind(kind).is_null())
}
fn kinds_of(class: Id, writes: bool) -> Id {
    let all: Vec<Id> = kinds().iter().filter(|kind| class_of_kind(kind) == class && (kind.writes || !writes)).map(first_name).collect();
    list::make(&all)
}
extern "C" fn readable(class: Id, _: Sel) -> Id {
    kinds_of(class, false)
}
extern "C" fn writable(class: Id, _: Sel) -> Id {
    kinds_of(class, true)
}
extern "C" fn is_native(class: Id, _: Sel, kind: Id) -> bool {
    send!(send!(class, "writableTypes"), "containsObject:", kind; bool)
}

// A document: what it is of.

fn it(object: Id) -> &'static Document {
    kept::<Document>(object)
}
extern "C" fn end(object: Id, name: Sel) {
    note_undo(object, null_mut());
    objc::plain_dealloc(object, name);
}
/// One that could not be begun.
fn failed(object: Id) -> Id {
    objc::release(object);
    null_mut()
}
extern "C" fn init_kind(object: Id, _: Sel, kind: Id, error: *mut Id) -> Id {
    maybe(error, null_mut());
    let new = send!(object, "init");
    if !new.is_null() {
        send!(new, "setFileType:", kind; ());
    }
    new
}
extern "C" fn init_url(object: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> Id {
    let new = send!(object, "init");
    if new.is_null() {
        return new;
    }
    // What is read may ask what it is read from.
    send!(new, "setFileURL:", url; ());
    send!(new, "setFileType:", kind; ());
    if !send!(new, "readFromURL:ofType:error:", url, kind, error; bool) {
        return failed(new);
    }
    send!(new, "setFileModificationDate:", changed_at(url); ());
    new
}
extern "C" fn init_for(object: Id, _: Sel, url: Id, from: Id, kind: Id, error: *mut Id) -> Id {
    let new = send!(object, "initWithContentsOfURL:ofType:error:", from, kind, error);
    if !new.is_null() {
        send!(new, "setFileURL:", url; ());
        if !found::alike(url, from) {
            send!(new, "updateChangeCount:", 3usize; ());
        }
    }
    new
}
extern "C" fn init_file(object: Id, _: Sel, path: Id, kind: Id) -> Id {
    send!(object, "initWithContentsOfURL:ofType:error:", files::make(&text::shown(path)), kind, null_mut::<Id>())
}
fn changed_at(url: Id) -> Id {
    if url.is_null() {
        return url;
    }
    let facts = send!(send!(objc::class("NSFileManager").cast(), "defaultManager"), "attributesOfItemAtPath:error:", send!(url, "path"), null_mut::<Id>());
    if facts.is_null() { facts } else { table::get_value(facts, "NSFileModificationDate") }
}
extern "C" fn url(object: Id, _: Sel) -> Id {
    it(object).url.get()
}
extern "C" fn set_url(object: Id, _: Sel, new: Id) {
    it(object).url.set_copy(new);
    retitle(object);
}
extern "C" fn path(object: Id, _: Sel) -> Id {
    let url = it(object).url.get();
    if url.is_null() { url } else { send!(url, "path") }
}
extern "C" fn set_path(object: Id, _: Sel, path: Id) {
    let url = if path.is_null() { path } else { files::make(&text::shown(path)) };
    send!(object, "setFileURL:", url; ());
}
extern "C" fn kind(object: Id, _: Sel) -> Id {
    it(object).kind.get()
}
extern "C" fn set_kind(object: Id, _: Sel, new: Id) {
    it(object).kind.set_copy(new);
}
extern "C" fn date(object: Id, _: Sel) -> Id {
    it(object).date.get()
}
extern "C" fn set_date(object: Id, _: Sel, new: Id) {
    it(object).date.set_copy(new);
}
extern "C" fn draft_name(_: Id, _: Sel) -> Id {
    text::make("Untitled")
}
extern "C" fn name(object: Id, _: Sel) -> Id {
    let its = it(object);
    if !its.name.get().is_null() {
        return its.name.get();
    }
    if !its.url.get().is_null() {
        return send!(its.url.get(), "lastPathComponent");
    }
    if its.number.get() == 0 {
        let known = kept::<Controller>(shared(null_mut(), null()));
        known.count.set(known.count.get() + 1);
        its.number.set(known.count.get());
    }
    let first = send!(object, "defaultDraftName");
    if its.number.get() == 1 { first } else { text::make(&format!("{} {}", text::shown(first), its.number.get())) }
}
extern "C" fn set_name(object: Id, _: Sel, new: Id) {
    it(object).name.set_copy(new);
    retitle(object);
}
fn retitle(object: Id) {
    for one in list::items(it(object).controllers.get()) {
        send!(one, "synchronizeWindowTitleWithDocumentName"; ());
    }
}

// Reading and writing.

/// What went wrong with a file, as a person reads it.
fn wrong(error: *mut Id, code: i64, url: Id, says: &str) {
    if error.is_null() {
        return;
    }
    let mut all = alloc::vec![(text::make("NSLocalizedDescription"), text::make(says))];
    if !url.is_null() {
        all.push((text::make("NSURL"), url));
    }
    put(error, send!(objc::class("NSError").cast(), "errorWithDomain:code:userInfo:", text::make("NSCocoaErrorDomain"), code, table::make(&all)));
}
fn last_of(url: Id) -> String {
    if url.is_null() { String::new() } else { text::shown(send!(url, "lastPathComponent")) }
}
extern "C" fn read_url(object: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> bool {
    let path = files::path_of(url);
    let name = last_of(url);
    match files::kind(&path) {
        None => {
            wrong(error, 260, url, &format!("The file “{name}” couldn’t be opened because there is no such file."));
            return false;
        }
        Some(true) => {
            wrong(error, 256, url, &format!("The file “{name}” couldn’t be opened because it is a folder."));
            return false;
        }
        Some(false) => {}
    }
    let Some(bytes) = list::read_file(&path) else {
        wrong(error, 257, url, &format!("The file “{name}” couldn’t be opened because you don’t have permission to view it."));
        return false;
    };
    maybe(error, null_mut());
    let bytes = list::data(bytes);
    let old = sel!("loadDataRepresentation:ofType:");
    let good = if objc::responds(object, old) { send!(object, "loadDataRepresentation:ofType:", bytes, kind; bool) } else { send!(object, "readFromData:ofType:error:", bytes, kind, error; bool) };
    if !good && !error.is_null() && get(error).is_null() {
        wrong(error, 259, url, &format!("The file “{name}” couldn’t be opened because it isn’t in the correct format."));
    }
    good
}
extern "C" fn read_data(object: Id, _: Sel, _: Id, _: Id, _: *mut Id) -> bool {
    let class = objc::class_name(objc::class_of(object));
    found::raise("NSInternalInconsistencyException", &format!("-[{class} readFromData:ofType:error:]: a subclass has to say how it is read"))
}
extern "C" fn data_of(object: Id, _: Sel, kind: Id, _: *mut Id) -> Id {
    if objc::responds(object, sel!("dataRepresentationOfType:")) {
        return send!(object, "dataRepresentationOfType:", kind);
    }
    let class = objc::class_name(objc::class_of(object));
    found::raise("NSInternalInconsistencyException", &format!("-[{class} dataOfType:error:]: a subclass has to say how it is written"))
}
extern "C" fn write_url(object: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> bool {
    maybe(error, null_mut());
    let data = send!(object, "dataOfType:error:", kind, error);
    if data.is_null() {
        return false;
    }
    let good = list::write_file(&files::path_of(url), &list::bytes_of(data));
    if !good {
        wrong(error, 512, url, &format!("The file “{}” couldn’t be saved.", last_of(url)));
    }
    good
}
extern "C" fn write_for(object: Id, _: Sel, url: Id, kind: Id, _: usize, _: Id, error: *mut Id) -> bool {
    send!(object, "writeToURL:ofType:error:", url, kind, error; bool)
}
/// First beside it, then in its place: so the old one is there until the new one is whole.
extern "C" fn write_safely(object: Id, _: Sel, url: Id, kind: Id, how: usize, error: *mut Id) -> bool {
    maybe(error, null_mut());
    let path = files::path_of(url);
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let beside = format!("{folder}/.{name}.{}.saving", crate::process::getpid());
    let old = if files::kind(&path) == Some(false) { url } else { null_mut() };
    if !send!(object, "writeToURL:ofType:forSaveOperation:originalContentsURL:error:", files::make(&beside), kind, how, old, error; bool) {
        files::remove_file(&beside);
        return false;
    }
    if !old.is_null() {
        files::same_rights(&path, &beside);
    }
    let good = files::put_in_place(&beside, &path);
    if !good {
        files::remove_file(&beside);
        wrong(error, 512, url, &format!("The file “{name}” couldn’t be saved."));
    }
    good
}
extern "C" fn save_url(object: Id, _: Sel, url: Id, kind: Id, how: usize, error: *mut Id) -> bool {
    if !send!(object, "writeSafelyToURL:ofType:forSaveOperation:error:", url, kind, how, error; bool) {
        return false;
    }
    if how != SAVE_TO {
        send!(object, "setFileURL:", url; ());
        send!(object, "setFileType:", kind; ());
        send!(object, "setFileModificationDate:", changed_at(url); ());
        send!(object, "updateChangeCount:", 2usize; ());
        send!(shared(null_mut(), null()), "noteNewRecentDocument:", object; ());
    }
    true
}
extern "C" fn save_url_then(object: Id, _: Sel, url: Id, kind: Id, how: usize, then: Id) {
    let mut error: Id = null_mut();
    let good = send!(object, "saveToURL:ofType:forSaveOperation:error:", url, kind, how, &raw mut error; bool);
    if !then.is_null() {
        block::call_with(then, if good { 0 } else { error as usize });
    }
}
extern "C" fn save_url_with(object: Id, _: Sel, url: Id, kind: Id, how: usize, who: Id, what: Sel, with: usize) {
    objc::retain(object);
    let then = block::new(move |error: usize| {
        if error != 0 && !is_cancel(error as Id) {
            send!(object, "presentError:", error as Id; bool);
        }
        tell(who, what, object, error == 0, with);
        objc::autorelease(object);
    });
    send!(object, "saveToURL:ofType:forSaveOperation:completionHandler:", url, kind, how, then; ());
}
/// 3072: the person did not want it after all, which is no news.
fn is_cancel(error: Id) -> bool {
    send!(error, "code"; i64) == 3072 && text::shown(send!(error, "domain")) == "NSCocoaErrorDomain"
}
extern "C" fn save(object: Id, _: Sel, _: Id) {
    send!(object, "saveDocumentWithDelegate:didSaveSelector:contextInfo:", null_mut::<u8>(), null::<u8>(), 0usize; ());
}
extern "C" fn save_as(object: Id, _: Sel, _: Id) {
    send!(object, "runModalSavePanelForSaveOperation:delegate:didSaveSelector:contextInfo:", SAVE_AS, null_mut::<u8>(), null::<u8>(), 0usize; ());
}
extern "C" fn save_to(object: Id, _: Sel, _: Id) {
    send!(object, "runModalSavePanelForSaveOperation:delegate:didSaveSelector:contextInfo:", SAVE_TO, null_mut::<u8>(), null::<u8>(), 0usize; ());
}
extern "C" fn save_with(object: Id, _: Sel, who: Id, what: Sel, with: usize) {
    let (url, kind) = (send!(object, "fileURL"), send!(object, "fileType"));
    if url.is_null() || kind.is_null() || !send!(send!(object, "writableTypesForSaveOperation:", SAVE), "containsObject:", kind; bool) {
        send!(object, "runModalSavePanelForSaveOperation:delegate:didSaveSelector:contextInfo:", SAVE_AS, who, what, with; ());
        return;
    }
    let go = move || send!(object, "saveToURL:ofType:forSaveOperation:delegate:didSaveSelector:contextInfo:", url, kind, SAVE, who, what, with; ());
    // Somebody else may have written the file since.
    let (now, then) = (changed_at(url), send!(object, "fileModificationDate"));
    if now.is_null() || then.is_null() || dates::seconds(now) <= dates::seconds(then) {
        return go();
    }
    for held in [object, url, kind] {
        objc::retain(held);
    }
    let title = format!("The file for the document “{}” was changed by another program.", text::shown(send!(object, "displayName")));
    panel::ask(send!(object, "windowForSheet"), &title, "Saving will replace those changes.", &["Save Anyway", "Cancel"], move |answer| {
        if answer == 1000 { go() } else { tell(who, what, object, false, with) }
        for held in [object, url, kind] {
            objc::autorelease(held);
        }
    });
}
extern "C" fn kinds_for(object: Id, _: Sel, _: usize) -> Id {
    send!(objc::class_of(object).cast(), "writableTypes")
}
extern "C" fn ending(_: Id, _: Sel, kind: Id, _: usize) -> Id {
    let first = kind_called(&text::shown(kind)).and_then(|kind| kind.endings.into_iter().find(|one| one != "*"));
    first.map_or(null_mut(), |ending| text::make(&ending))
}
extern "C" fn said_kind(object: Id, _: Sel) -> Id {
    it(object).said_kind.get()
}
/// The panel gives files the ending of the kind that is chosen in it.
fn ends_as(object: Id, panel: Id, how: usize) {
    let ending = send!(object, "fileNameExtensionForType:saveOperation:", it(object).said_kind.get(), how);
    let all = if ending.is_null() { ending } else { list::make(&[ending]) };
    send!(panel, "setAllowedFileTypes:", all; ());
    let name = text::shown(send!(panel, "nameFieldStringValue"));
    let first = match name.rsplit_once('.') {
        Some((first, _)) if !first.is_empty() => first.into(),
        _ => name,
    };
    if !ending.is_null() {
        send!(panel, "setNameFieldStringValue:", text::make(&format!("{first}.{}", text::shown(ending))); ());
    }
}
extern "C" fn chose_kind(object: Id, _: Sel, from: Id) {
    let all = list::items(send!(object, "writableTypesForSaveOperation:", SAVE_AS));
    if let Some(&kind) = all.get(send!(from, "indexOfSelectedItem"; isize) as usize) {
        it(object).said_kind.set(kind);
        ends_as(object, it(object).panel.get(), SAVE_AS);
    }
}
extern "C" fn save_panel(object: Id, _: Sel, how: usize, who: Id, what: Sel, with: usize) {
    let own = it(object);
    let panel = send!(objc::class("NSSavePanel").cast(), "savePanel");
    let all = list::items(send!(object, "writableTypesForSaveOperation:", how));
    let kind = send!(object, "fileType");
    let at = all.iter().position(|&one| found::alike(one, kind)).unwrap_or(0);
    own.said_kind.set(all.get(at).copied().unwrap_or(kind));
    own.panel.set(panel);
    send!(panel, "setNameFieldStringValue:", send!(object, "displayName"); ());
    let url = send!(object, "fileURL");
    let folder = if url.is_null() { files::make(&text::shown(send!(shared(null_mut(), null()), "currentDirectory"))) } else { send!(url, "URLByDeletingLastPathComponent") };
    send!(panel, "setDirectoryURL:", folder; ());
    if url.is_null() || at > 0 || all.len() > 1 {
        ends_as(object, panel, how);
    }
    if all.len() > 1 && send!(object, "shouldRunSavePanelWithAccessoryView"; bool) {
        let choice = objc::autorelease(objc::begin_as(objc::class("NSPopUpButton"), null_mut(), wolfos_cocoa::shape::Rect::new(0., 0., 220., 26.)));
        for &one in &all {
            send!(choice, "addItemWithTitle:", send!(shared(null_mut(), null()), "displayNameForType:", one); ());
        }
        send!(choice, "selectItemAtIndex:", at as isize; ());
        control::sends(choice, object, sel!("wolfKind:"));
        send!(panel, "setAccessoryView:", choice; ());
    }
    if !send!(object, "prepareSavePanel:", panel; bool) {
        return tell(who, what, object, false, with);
    }
    for held in [object, panel] {
        objc::retain(held);
    }
    panel::choose(send!(object, "windowForSheet"), panel, move |answer| {
        if answer == 1 {
            send!(object, "saveToURL:ofType:forSaveOperation:delegate:didSaveSelector:contextInfo:", send!(panel, "URL"), it(object).said_kind.get(), how, who, what, with; ());
        } else {
            tell(who, what, object, false, with);
        }
        for held in [object, panel] {
            objc::autorelease(held);
        }
    });
}
extern "C" fn revert(object: Id, _: Sel, _: Id) {
    let url = send!(object, "fileURL");
    if url.is_null() {
        return;
    }
    objc::retain(object);
    let title = format!("Do you want to revert to the last saved version of the document “{}”?", text::shown(send!(object, "displayName")));
    panel::ask(send!(object, "windowForSheet"), &title, "Your current changes will be lost.", &["Revert", "Cancel"], move |answer| {
        let mut error: Id = null_mut();
        if answer == 1000 && !send!(object, "revertToContentsOfURL:ofType:error:", url, send!(object, "fileType"), &raw mut error; bool) && !error.is_null() {
            send!(object, "presentError:", error; bool);
        }
        objc::autorelease(object);
    });
}
extern "C" fn revert_to(object: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> bool {
    if !send!(object, "readFromURL:ofType:error:", url, kind, error; bool) {
        return false;
    }
    send!(object, "setFileModificationDate:", changed_at(url); ());
    if !it(object).undo.get().is_null() {
        send!(it(object).undo.get(), "removeAllActions"; ());
    }
    send!(object, "updateChangeCount:", 2usize; ());
    true
}

// What was changed since.

extern "C" fn is_edited(object: Id, _: Sel) -> bool {
    it(object).changes.get() != 0 || it(object).is_other.get()
}
extern "C" fn change(object: Id, _: Sel, what: usize) {
    let its = it(object);
    let changes = its.changes.get();
    match what & 0xff {
        // Done after something was taken back that the file has: nothing leads there again.
        0 if changes < 0 => {
            its.is_other.set(true);
            its.changes.set(1);
        }
        0 | 5 => its.changes.set(changes + 1),
        1 => its.changes.set(changes - 1),
        2 => {
            its.changes.set(0);
            its.is_other.set(false);
        }
        3 => its.is_other.set(true),
        _ => {}
    }
    let is = send!(object, "isDocumentEdited"; bool);
    for one in list::items(its.controllers.get()) {
        send!(one, "setDocumentEdited:", is; ());
    }
}
extern "C" fn token(object: Id, _: Sel, _: usize) -> Id {
    found::number::whole(it(object).changes.get())
}
extern "C" fn change_with(object: Id, _: Sel, token: Id, how: usize) {
    if how != SAVE_TO {
        // What was changed while it was written is still to be saved.
        let since = it(object).changes.get() - send!(token, "longLongValue"; i64);
        send!(object, "updateChangeCount:", 2usize; ());
        for _ in 0..since.max(0) {
            send!(object, "updateChangeCount:", 0usize; ());
        }
    }
}
extern "C" fn undo_manager(object: Id, _: Sel) -> Id {
    let its = it(object);
    if its.undo.get().is_null() && !its.no_undo.get() {
        let new = objc::autorelease(objc::new("NSUndoManager"));
        set_undo_manager(object, null(), new);
    }
    its.undo.get()
}
extern "C" fn set_undo_manager(object: Id, _: Sel, new: Id) {
    note_undo(object, new);
    it(object).no_undo.set(new.is_null());
}
/// Listen to this one, and no more to the one before.
fn note_undo(object: Id, new: Id) {
    let its = it(object);
    let center = note::center(null_mut(), null());
    let old = its.undo.get();
    let all = [("NSUndoManagerWillCloseUndoGroupNotification", sel!("wolfClosesGroup:")), ("NSUndoManagerDidUndoChangeNotification", sel!("wolfUndid:")), ("NSUndoManagerDidRedoChangeNotification", sel!("wolfRedid:"))];
    for (name, what) in all {
        if !old.is_null() {
            send!(center, "removeObserver:name:object:", object, text::make(name), old; ());
        }
        if !new.is_null() {
            send!(center, "addObserver:selector:name:object:", object, what, text::make(name), new; ());
        }
    }
    its.undo.set(new);
}
extern "C" fn has_undo(object: Id, _: Sel) -> bool {
    !it(object).no_undo.get()
}
extern "C" fn set_has_undo(object: Id, _: Sel, has: bool) {
    if !has {
        note_undo(object, null_mut());
    }
    it(object).no_undo.set(!has);
}
extern "C" fn closes_group(object: Id, _: Sel, _: Id) {
    if undo::ends_change(it(object).undo.get()) {
        send!(object, "updateChangeCount:", 0usize; ());
    }
}
extern "C" fn undid(object: Id, _: Sel, _: Id) {
    send!(object, "updateChangeCount:", 1usize; ());
}
extern "C" fn redid(object: Id, _: Sel, _: Id) {
    send!(object, "updateChangeCount:", 5usize; ());
}

// Closing.

extern "C" fn can_close(object: Id, _: Sel, who: Id, what: Sel, with: usize) {
    if !send!(object, "isDocumentEdited"; bool) {
        return tell(who, what, object, true, with);
    }
    objc::retain(object);
    let parent = send!(object, "windowForSheet");
    if !parent.is_null() {
        window::front(parent);
    }
    let title = format!("Do you want to save the changes you made in the document “{}”?", text::shown(send!(object, "displayName")));
    panel::ask(parent, &title, "Your changes will be lost if you don’t save them.", &["Save", "Cancel", "Don’t Save"], move |answer| {
        if answer == 1000 {
            let (own, name) = asked(move |did| tell(who, what, object, did, with));
            send!(object, "saveDocumentWithDelegate:didSaveSelector:contextInfo:", own, name, 0usize; ());
        } else {
            tell(who, what, object, answer == 1002, with);
        }
        objc::autorelease(object);
    });
}
/// Whether the document ends with this window.
fn is_last(object: Id, controller: Id) -> bool {
    let all = list::items(it(object).controllers.get());
    all.iter().all(|&one| one == controller) || send!(controller, "shouldCloseDocument"; bool)
}
extern "C" fn can_close_window(object: Id, _: Sel, controller: Id, who: Id, what: Sel, with: usize) {
    if is_last(object, controller) {
        send!(object, "canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:", who, what, with; ());
    } else {
        tell(who, what, object, true, with);
    }
}
extern "C" fn close(object: Id, _: Sel) {
    let its = it(object);
    if its.closes.replace(true) {
        return;
    }
    objc::autorelease(objc::retain(object));
    for one in list::items(its.controllers.get()) {
        objc::autorelease(objc::retain(one));
        send!(one, "close"; ());
        send!(object, "removeWindowController:", one; ());
    }
    if !its.undo.get().is_null() {
        send!(its.undo.get(), "removeAllActions"; ());
    }
    send!(shared(null_mut(), null()), "removeDocument:", object; ());
    its.closes.set(false);
}
/// The document a window is of.
fn document_of(window: Id) -> Id {
    let controller = if window.is_null() { window } else { send!(window, "windowController") };
    let document = if controller.is_null() { controller } else { send!(controller, "document") };
    if objc::is_kind(document, objc::class("NSDocument")) { document } else { null_mut() }
}
/// A person closes a window: go on with it, if its document agrees. False: it has none.
pub fn asks(window: Id) -> bool {
    let document = document_of(window);
    if document.is_null() {
        return false;
    }
    objc::retain(window);
    let (own, name) = asked(move |may| {
        if may {
            send!(window, "close"; ());
        }
        objc::autorelease(window);
    });
    send!(document, "shouldCloseWindowController:delegate:shouldCloseSelector:contextInfo:", send!(window, "windowController"), own, name, 0usize; ());
    true
}
/// A window was closed: its document may be over too.
pub fn closed(window: Id) {
    let document = document_of(window);
    if document.is_null() || it(document).closes.get() {
        return;
    }
    let controller = send!(window, "windowController");
    let is_last = is_last(document, controller);
    for held in [document, controller] {
        objc::autorelease(objc::retain(held));
    }
    if is_last {
        send!(document, "close"; ());
    } else {
        send!(document, "removeWindowController:", controller; ());
    }
}

// Its windows.

extern "C" fn controllers(object: Id, _: Sel) -> Id {
    list::make(&list::items(it(object).controllers.get()))
}
extern "C" fn make_controllers(object: Id, _: Sel) {
    let nib = send!(object, "windowNibName");
    if nib.is_null() {
        return;
    }
    let new = objc::autorelease(send!(send!(objc::class("NSWindowController").cast(), "alloc"), "initWithWindowNibName:owner:", nib, object));
    send!(object, "addWindowController:", new; ());
}
extern "C" fn add_controller(object: Id, _: Sel, new: Id) {
    let its = it(object);
    if its.controllers.get().is_null() {
        its.controllers.set(objc::autorelease(objc::new("NSMutableArray")));
    }
    let before = send!(new, "document");
    if before == object {
        return;
    }
    if !before.is_null() {
        send!(before, "removeWindowController:", new; ());
    }
    send!(its.controllers.get(), "addObject:", new; ());
    send!(new, "setDocument:", object; ());
}
extern "C" fn remove_controller(object: Id, _: Sel, old: Id) {
    let all = it(object).controllers.get();
    if list::items(all).contains(&old) {
        objc::autorelease(objc::retain(old));
        send!(all, "removeObjectIdenticalTo:", old; ());
        send!(old, "setDocument:", null_mut::<u8>(); ());
    }
}
extern "C" fn show(object: Id, _: Sel) {
    for one in list::items(it(object).controllers.get()) {
        send!(one, "showWindow:", object; ());
        send!(one, "setDocumentEdited:", send!(object, "isDocumentEdited"; bool); ());
    }
}
extern "C" fn set_window(object: Id, _: Sel, new: Id) {
    it(object).window.set(new);
}
/// The window that a file whose owner is a document had for it.
pub fn window_from(owner: Id) -> Id {
    if objc::is_kind(owner, objc::class("NSDocument")) { it(owner).window.get() } else { null_mut() }
}
/// A controller's window comes from its file: its document may want to do something first
/// or then.
pub fn loads(controller: Id, is_done: bool) {
    let document = send!(controller, "document");
    if !objc::is_kind(document, objc::class("NSDocument")) {
    } else if is_done {
        send!(document, "windowControllerDidLoadNib:", controller; ());
    } else {
        send!(document, "windowControllerWillLoadNib:", controller; ());
    }
}
extern "C" fn for_sheet(object: Id, _: Sel) -> Id {
    let key = window::key();
    if document_of(key) == object {
        return key;
    }
    let all: Vec<Id> = list::items(it(object).controllers.get()).into_iter().map(|one| send!(one, "window")).collect();
    all.into_iter().find(|one| !one.is_null()).unwrap_or(null_mut())
}
extern "C" fn present(object: Id, _: Sel, error: Id) -> bool {
    let error = send!(object, "willPresentError:", error);
    app::present(error)
}
extern "C" fn present_in(object: Id, _: Sel, error: Id, parent: Id, who: Id, what: Sel, with: usize) {
    let error = send!(object, "willPresentError:", error);
    app::present_in(error, parent, who, what, with);
}
/// What a menu can do with it now.
extern "C" fn can(object: Id, _: Sel, item: Id) -> bool {
    let what = menu::action_of(item).0;
    if what == sel!("revertDocumentToSaved:") {
        !it(object).url.get().is_null() && send!(object, "isDocumentEdited"; bool)
    } else if what == sel!("saveDocument:") || what == sel!("saveDocumentAs:") {
        !list::items(send!(object, "writableTypesForSaveOperation:", usize::from(what != sel!("saveDocument:")))).is_empty()
    } else {
        true
    }
}
// Work that is done one after the other: here it is done at once.
extern "C" fn activity(_: Id, _: Sel, _: bool, what: Id) {
    block::call_with(what, block::new(|_| {}) as usize);
}
extern "C" fn access(_: Id, _: Sel, what: Id) {
    block::call_with(what, block::new(|_| {}) as usize);
}
extern "C" fn access_now(_: Id, _: Sel, what: Id) {
    block::call(what);
}

// All documents.

/// The first that is made, which may be of a program's own class.
static SHARED: AtomicPtr<u8> = AtomicPtr::new(null_mut());
extern "C" fn begin(object: Id, _: Sel) -> Id {
    kept::<Controller>(object).all.set(objc::autorelease(objc::new("NSMutableArray")));
    if SHARED.compare_exchange(null_mut(), object, AcqRel, Acquire).is_ok() {
        objc::retain(object);
    }
    object
}
extern "C" fn shared(_: Id, _: Sel) -> Id {
    let known = SHARED.load(Acquire);
    if !known.is_null() {
        return known;
    }
    objc::autorelease(objc::new("NSDocumentController"));
    SHARED.load(Acquire)
}
/// The one there is, if there is one.
fn known() -> Id {
    SHARED.load(Acquire)
}
fn all_of(object: Id) -> Vec<Id> {
    list::items(kept::<Controller>(object).all.get())
}
extern "C" fn all(object: Id, _: Sel) -> Id {
    list::make(&all_of(object))
}
extern "C" fn add(object: Id, _: Sel, new: Id) {
    if !all_of(object).contains(&new) {
        send!(kept::<Controller>(object).all.get(), "addObject:", new; ());
    }
}
extern "C" fn remove(object: Id, _: Sel, old: Id) {
    send!(kept::<Controller>(object).all.get(), "removeObjectIdenticalTo:", old; ());
}
extern "C" fn of_window(_: Id, _: Sel, window: Id) -> Id {
    document_of(window)
}
extern "C" fn current(_: Id, _: Sel) -> Id {
    let key = window::key();
    let its = document_of(key);
    if !its.is_null() || !key.is_null() && !objc::is_kind(key, objc::class("NSPanel")) {
        return its;
    }
    // A panel works with the window that was in front before.
    window::all().into_iter().rev().filter(|&one| window::is_shown(one)).map(document_of).find(|one| !one.is_null()).unwrap_or(null_mut())
}
extern "C" fn folder(object: Id, _: Sel) -> Id {
    let current = send!(object, "currentDocument");
    let url = if current.is_null() { current } else { send!(current, "fileURL") };
    if url.is_null() { text::make(&files::place(9)) } else { send!(send!(url, "URLByDeletingLastPathComponent"), "path") }
}
extern "C" fn with_url(object: Id, _: Sel, url: Id) -> Id {
    all_of(object).into_iter().find(|&one| {
        let own = send!(one, "fileURL");
        !own.is_null() && !url.is_null() && files::path_of(own) == files::path_of(url)
    }).unwrap_or(null_mut())
}
extern "C" fn with_path(object: Id, name: Sel, path: Id) -> Id {
    with_url(object, name, files::make(&text::shown(path)))
}
extern "C" fn any_edited(object: Id, _: Sel) -> bool {
    all_of(object).into_iter().any(|one| send!(one, "isDocumentEdited"; bool))
}
extern "C" fn save_all(object: Id, _: Sel, from: Id) {
    for one in all_of(object) {
        if send!(one, "isDocumentEdited"; bool) {
            send!(one, "saveDocument:", from; ());
        }
    }
}

// Which kinds there are.

extern "C" fn first_kind(_: Id, _: Sel) -> Id {
    kinds().iter().find(|kind| kind.writes && !class_of_kind(kind).is_null()).map_or(null_mut(), first_name)
}
fn kind_by(ending: &str) -> Id {
    let all = kinds();
    let has = |kind: &&Kind, ending: &str| kind.endings.iter().any(|one| one.eq_ignore_ascii_case(ending));
    all.iter().find(|kind| !ending.is_empty() && has(kind, ending)).or_else(|| all.iter().find(|kind| has(kind, "*"))).map_or(null_mut(), first_name)
}
extern "C" fn kind_from(_: Id, _: Sel, ending: Id) -> Id {
    kind_by(&text::shown(ending))
}
extern "C" fn kind_of(_: Id, _: Sel, url: Id, error: *mut Id) -> Id {
    maybe(error, null_mut());
    let found = kind_by(&text::shown(send!(url, "pathExtension")));
    if found.is_null() {
        wrong(error, 259, url, &format!("The document “{}” could not be opened. {} cannot open files of this type.", last_of(url), app::title()));
    }
    found
}
extern "C" fn endings_of(_: Id, _: Sel, kind: Id) -> Id {
    let all: Vec<Id> = kind_called(&text::shown(kind)).map_or(Vec::new(), |kind| kind.endings).iter().map(|one| text::make(one)).collect();
    list::make(&all)
}
extern "C" fn class_for(_: Id, _: Sel, kind: Id) -> Id {
    kind_called(&text::shown(kind)).map_or(null_mut(), |kind| class_of_kind(&kind))
}
extern "C" fn class_names(_: Id, _: Sel) -> Id {
    let mut all: Vec<String> = kinds().into_iter().map(|kind| kind.class).filter(|class| !class.is_empty()).collect();
    all.dedup();
    let all: Vec<Id> = all.iter().map(|one| text::make(one)).collect();
    list::make(&all)
}
extern "C" fn kind_name(_: Id, _: Sel, kind: Id) -> Id {
    kind_called(&text::shown(kind)).filter(|kind| !kind.shown.is_empty()).map_or(kind, |kind| text::make(&kind.shown))
}

// Opening.

extern "C" fn new(object: Id, _: Sel, _: Id) {
    let mut error: Id = null_mut();
    if send!(object, "openUntitledDocumentAndDisplay:error:", true, &raw mut error).is_null() && !error.is_null() {
        send!(object, "presentError:", error; bool);
    }
}
fn enter(object: Id, document: Id, shows: bool) {
    send!(object, "addDocument:", document; ());
    if shows {
        send!(document, "makeWindowControllers"; ());
        send!(document, "showWindows"; ());
    }
}
extern "C" fn open_new(object: Id, _: Sel, shows: bool, error: *mut Id) -> Id {
    let new = send!(object, "makeUntitledDocumentOfType:error:", send!(object, "defaultType"), error);
    if !new.is_null() {
        enter(object, new, shows);
    }
    new
}
extern "C" fn open_new_kind(object: Id, _: Sel, kind: Id, shows: bool) -> Id {
    let new = send!(object, "makeUntitledDocumentOfType:error:", kind, null_mut::<Id>());
    if !new.is_null() {
        enter(object, new, shows);
    }
    new
}
extern "C" fn make_new(object: Id, _: Sel, kind: Id, error: *mut Id) -> Id {
    maybe(error, null_mut());
    let class = send!(object, "documentClassForType:", kind);
    if class.is_null() {
        wrong(error, 256, null_mut(), "A new document could not be made: the program has no kind of document of its own.");
        return class;
    }
    objc::autorelease(send!(send!(class, "alloc"), "initWithType:error:", kind, error))
}
extern "C" fn make_of(object: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> Id {
    let class = send!(object, "documentClassForType:", kind);
    if class.is_null() {
        wrong(error, 256, url, &format!("The document “{}” could not be opened.", last_of(url)));
        return class;
    }
    objc::autorelease(send!(send!(class, "alloc"), "initWithContentsOfURL:ofType:error:", url, kind, error))
}
extern "C" fn make_for(object: Id, _: Sel, url: Id, from: Id, kind: Id, error: *mut Id) -> Id {
    let class = send!(object, "documentClassForType:", kind);
    if class.is_null() { class } else { objc::autorelease(send!(send!(class, "alloc"), "initForURL:withContentsOfURL:ofType:error:", url, from, kind, error)) }
}
extern "C" fn open_url(object: Id, _: Sel, url: Id, shows: bool, error: *mut Id) -> Id {
    maybe(error, null_mut());
    let there = send!(object, "documentForURL:", url);
    if !there.is_null() {
        if shows {
            send!(there, "showWindows"; ());
        }
        return there;
    }
    let kind = send!(object, "typeForContentsOfURL:error:", url, error);
    if kind.is_null() {
        return kind;
    }
    let new = send!(object, "makeDocumentWithContentsOfURL:ofType:error:", url, kind, error);
    if !new.is_null() {
        enter(object, new, shows);
        send!(object, "noteNewRecentDocument:", new; ());
    }
    new
}
extern "C" fn open_url_then(object: Id, _: Sel, url: Id, shows: bool, then: Id) {
    let there = !send!(object, "documentForURL:", url).is_null();
    let mut error: Id = null_mut();
    let new = send!(object, "openDocumentWithContentsOfURL:display:error:", url, shows, &raw mut error);
    if !then.is_null() {
        block::call_three(then, new as usize, usize::from(there), if new.is_null() { error as usize } else { 0 });
    }
}
extern "C" fn reopen(object: Id, _: Sel, _: Id, from: Id, shows: bool, then: Id) {
    send!(object, "openDocumentWithContentsOfURL:display:completionHandler:", from, shows, then; ());
}
extern "C" fn open_path(object: Id, _: Sel, path: Id, shows: bool) -> Id {
    send!(object, "openDocumentWithContentsOfURL:display:error:", files::make(&text::shown(path)), shows, null_mut::<Id>())
}
/// Open one and say what is wrong if that can't be done.
fn open_one(object: Id, url: Id) {
    let then = block::new_three(move |_, _, error| {
        if error != 0 && !is_cancel(error as Id) {
            send!(object, "presentError:", error as Id; bool);
        }
    });
    send!(object, "openDocumentWithContentsOfURL:display:completionHandler:", url, true, then; ());
}
extern "C" fn open(object: Id, _: Sel, _: Id) {
    for url in list::items(send!(object, "URLsFromRunningOpenPanel")) {
        open_one(object, url);
    }
}
/// The endings that can be opened, or null if any can.
fn openable() -> Id {
    let all: Vec<String> = kinds().into_iter().filter(|kind| !class_of_kind(kind).is_null()).flat_map(|kind| kind.endings).collect();
    if all.is_empty() || all.iter().any(|one| one == "*") { null_mut() } else { list::make(&all.iter().map(|one| text::make(one)).collect::<Vec<Id>>()) }
}
fn open_panel(object: Id) -> Id {
    let panel = send!(objc::class("NSOpenPanel").cast(), "openPanel");
    send!(panel, "setAllowsMultipleSelection:", true; ());
    send!(panel, "setDirectoryURL:", files::make(&text::shown(send!(object, "currentDirectory"))); ());
    panel
}
extern "C" fn from_panel(object: Id, _: Sel) -> Id {
    let panel = open_panel(object);
    if send!(object, "runModalOpenPanel:forTypes:", panel, openable(); isize) == 1 { send!(panel, "URLs") } else { null_mut() }
}
extern "C" fn run_panel(_: Id, _: Sel, panel: Id, kinds: Id) -> isize {
    send!(panel, "setAllowedFileTypes:", kinds; ());
    send!(panel, "runModal"; isize)
}
extern "C" fn begin_panel(object: Id, _: Sel, panel: Id, kinds: Id, then: Id) {
    let answer = send!(object, "runModalOpenPanel:forTypes:", panel, kinds; isize);
    block::call_with(then, answer as usize);
}
extern "C" fn begin_panel_then(object: Id, _: Sel, then: Id) {
    block::call_with(then, send!(object, "URLsFromRunningOpenPanel") as usize);
}

// Closing them, one after the other.

fn close_next(object: Id, mut left: Vec<Id>, then: Box<dyn FnOnce(bool)>) {
    let Some(next) = left.pop() else { return then(true) };
    // It may have gone while another was asked about.
    if !all_of(object).contains(&next) {
        return close_next(object, left, then);
    }
    objc::retain(next);
    let (own, name) = asked(move |may| {
        if may {
            send!(next, "close"; ());
            objc::autorelease(next);
            close_next(object, left, then);
        } else {
            objc::autorelease(next);
            then(false);
        }
    });
    send!(next, "canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:", own, name, 0usize; ());
}
extern "C" fn close_all(object: Id, _: Sel, who: Id, what: Sel, with: usize) {
    close_next(object, all_of(object), Box::new(move |did| tell(who, what, object, did, with)));
}
extern "C" fn review(object: Id, _: Sel, title: Id, may_stop: bool, who: Id, what: Sel, with: usize) {
    let edited = all_of(object).into_iter().filter(|&one| send!(one, "isDocumentEdited"; bool)).count();
    let go = move || send!(object, "closeAllDocumentsWithDelegate:didCloseAllSelector:contextInfo:", who, what, with; ());
    if edited < 2 {
        // One is asked about by itself.
        return if edited == 0 { tell(who, what, object, true, with) } else { go() };
    }
    let title = if title.is_null() { format!("You have {edited} documents with unsaved changes. Do you want to review these changes before quitting?") } else { text::shown(title) };
    let buttons: &[&str] = if may_stop { &["Review Changes…", "Cancel", "Discard Changes"] } else { &["Review Changes…", "Discard Changes"] };
    panel::ask(null_mut(), &title, "If you don’t review your documents, all your changes will be lost.", buttons, move |answer| {
        if answer == 1000 {
            go();
        } else {
            tell(who, what, object, answer == if may_stop { 1002 } else { 1001 }, with);
        }
    });
}
/// The program is to end: go on with it once no document has anything to lose.
pub fn before_end(then: impl FnOnce(bool) + 'static) {
    let known = known();
    if known.is_null() || !send!(known, "hasEditedDocuments"; bool) {
        return then(true);
    }
    let (own, name) = asked(then);
    send!(known, "reviewUnsavedDocumentsWithAlertTitle:cancellable:delegate:didReviewAllSelector:contextInfo:", null_mut::<u8>(), true, own, name, 0usize; ());
}

// Those that were open lately.

const RECENT: &str = "NSRecentDocumentPaths";
const MOST: usize = 10;
fn recent_paths() -> Vec<String> {
    let all = send!(send!(objc::class("NSUserDefaults").cast(), "standardUserDefaults"), "arrayForKey:", text::make(RECENT));
    if all.is_null() { Vec::new() } else { list::items(all).into_iter().map(text::shown).collect() }
}
fn keep_recent(all: &[String]) {
    let all: Vec<Id> = all.iter().map(|one| text::make(one)).collect();
    send!(send!(objc::class("NSUserDefaults").cast(), "standardUserDefaults"), "setObject:forKey:", list::make(&all), text::make(RECENT); ());
}
extern "C" fn recent(_: Id, _: Sel) -> Id {
    let all: Vec<Id> = recent_paths().iter().filter(|path| files::kind(path).is_some()).map(|path| files::make(path)).collect();
    list::make(&all)
}
extern "C" fn most_recent(_: Id, _: Sel) -> usize {
    MOST
}
extern "C" fn note_document(object: Id, _: Sel, document: Id) {
    let url = send!(document, "fileURL");
    if !url.is_null() {
        send!(object, "noteNewRecentDocumentURL:", url; ());
    }
}
extern "C" fn note_url(object: Id, _: Sel, url: Id) {
    let path = files::path_of(url);
    let mut all = recent_paths();
    all.retain(|one| *one != path);
    all.insert(0, path);
    all.truncate(send!(object, "maximumRecentDocumentCount"; usize));
    keep_recent(&all);
}
extern "C" fn clear_recent(_: Id, _: Sel, _: Id) {
    keep_recent(&[]);
}
extern "C" fn open_recent(object: Id, _: Sel, from: Id) {
    let url = send!(from, "representedObject");
    if !url.is_null() {
        open_one(object, url);
    }
}
/// A menu opens: one that can clear the list has the list before that.
pub fn in_menu(object: Id) {
    let all = list::items(send!(object, "itemArray"));
    if !all.iter().any(|&one| menu::action_of(one).0 == sel!("clearRecentDocuments:")) {
        return;
    }
    for old in all.into_iter().filter(|&one| menu::action_of(one).0 == sel!("wolfOpenRecent:")) {
        send!(object, "removeItem:", old; ());
    }
    let shared = shared(null_mut(), null());
    for (at, url) in list::items(send!(shared, "recentDocumentURLs")).into_iter().enumerate() {
        let new = send!(object, "insertItemWithTitle:action:keyEquivalent:atIndex:", send!(url, "lastPathComponent"), sel!("wolfOpenRecent:"), text::make(""), at);
        send!(new, "setTarget:", shared; ());
        send!(new, "setRepresentedObject:", url; ());
    }
}
extern "C" fn controller_can(object: Id, _: Sel, item: Id) -> bool {
    let what = menu::action_of(item).0;
    if what == sel!("newDocument:") {
        !send!(object, "defaultType").is_null()
    } else if what == sel!("saveAllDocuments:") {
        send!(object, "hasEditedDocuments"; bool)
    } else if what == sel!("clearRecentDocuments:") {
        !recent_paths().is_empty()
    } else {
        true
    }
}

// Who does what a menu says, and what the program begins with.

/// Who else can do something: the document of the window that has the keyboard, and
/// behind the program the controller of all.
pub fn who_does(window: Id) -> [Id; 2] {
    let of_window = document_of(window);
    [if of_window.is_null() { current(null_mut(), null()) } else { of_window }, if known().is_null() && has_kinds() { shared(null_mut(), null()) } else { known() }]
}
/// The files that were named when the program was started; words that begin with a line
/// say something else, and have a value behind them.
fn named() -> Vec<Id> {
    let mut words = crate::process::all_words().skip(1);
    let mut all = Vec::new();
    while let Some(word) = words.next() {
        if word.starts_with(b"-") {
            words.next();
        } else if let Ok(word) = core::str::from_utf8(word)
            && !word.is_empty()
        {
            all.push(files::make(word));
        }
    }
    all
}
pub fn at_start(app: Id) {
    let who = send!(app, "delegate");
    let has_kinds = has_kinds();
    let all = named();
    if all.is_empty() {
        if !app::ask(who, "applicationShouldOpenUntitledFile:", app, true) {
        } else if objc::responds(who, sel!("applicationOpenUntitledFile:")) {
            send!(who, "applicationOpenUntitledFile:", app; bool);
        } else if has_kinds {
            let shared = shared(null_mut(), null());
            // Some only open files.
            if !send!(shared, "defaultType").is_null() {
                new(shared, null(), null_mut());
            }
        }
        return;
    }
    let paths: Vec<Id> = all.iter().map(|&url| send!(url, "path")).collect();
    if objc::responds(who, sel!("application:openURLs:")) {
        send!(who, "application:openURLs:", app, list::make(&all); ());
    } else if objc::responds(who, sel!("application:openFiles:")) {
        send!(who, "application:openFiles:", app, list::make(&paths); ());
    } else if objc::responds(who, sel!("application:openFile:")) {
        for path in paths {
            send!(who, "application:openFile:", app, path; bool);
        }
    } else if has_kinds {
        for url in all {
            open_one(shared(null_mut(), null()), url);
        }
    }
}
