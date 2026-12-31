"""The nib files of `hut.app` and `paper.app`, test programs for macOS whose windows are
not made in their code (ADR-0581, ADR-0582). They are archives as Interface Builder's compiler writes them;
the names of what is in them are those that published programs' files have.
"""
from __future__ import annotations

from collections.abc import Callable
from pathlib import Path
from plistlib import FMT_BINARY, UID, dumps

COMMAND = 1 << 20
VIEW = ("NSView", "NSResponder", "NSObject")
CONTROL = ("NSControl", *VIEW)
CELL = ("NSCell", "NSObject")
ACTION_CELL = ("NSActionCell", *CELL)


class Thing:
    """An object of a file: its class, that class's parents, and what it has."""

    def __init__(self, kind: str, *parents: str, **has: object) -> None:
        self.kinds, self.has = (kind, *(parents or ("NSObject",))), has


def array(*all_: object, kind: str = "NSMutableArray") -> Thing:
    return Thing(kind, **{"NS.objects": list(all_)})


def table(**all_: object) -> Thing:
    return Thing("NSDictionary", **{"NS.keys": list(all_), "NS.objects": list(all_.values())})


class Whole:
    """A number that is there as an object, as those in lists are."""

    def __init__(self, value: object) -> None:
        self.value = value


def archive(top: dict[str, Thing]) -> bytes:
    objects: list[object] = ["$null"]
    known: dict[object, UID] = {}

    def number(one: object) -> UID:
        key = one if isinstance(one, str) else id(one)
        if key in known:
            return known[key]
        at = known[key] = UID(len(objects))
        objects.append(None)
        if isinstance(one, Thing):
            told = {name: value(name, it) for name, it in one.has.items()}
            told["$class"] = classes(one.kinds)
            objects[at.data] = told
        else:
            objects[at.data] = one.value if isinstance(one, Whole) else one
        return at

    def classes(kinds: tuple[str, ...]) -> UID:
        if kinds not in known:
            known[kinds] = UID(len(objects))
            objects.append({"$classname": kinds[0], "$classes": list(kinds)})
        return known[kinds]

    def value(name: str, it: object) -> object:
        if it is None:
            return UID(0)
        if isinstance(it, list):
            return [number(Whole(one) if isinstance(one, (int, float)) else one) for one in it]
        return number(it) if isinstance(it, (str, Thing, Whole)) else it

    return dumps({"$version": 100000, "$archiver": "NSKeyedArchiver", "$top": {name: number(it) for name, it in top.items()}, "$objects": objects}, fmt=FMT_BINARY)


def outlet(of: Thing, name: str, to: Thing) -> Thing:
    return Thing("NSNibOutletConnector", "NSNibConnector", "NSObject", NSSource=of, NSDestination=to, NSLabel=name)


def action(of: Thing, name: str, to: Thing | None) -> Thing:
    return Thing("NSNibControlConnector", "NSNibConnector", "NSObject", NSSource=of, NSDestination=to, NSLabel=name)


def binding(of: Thing, name: str, to: Thing, path: str, **options: object) -> Thing:
    more = {"NSOptions": table(**options)} if options else {}
    return Thing("NSNibBindingConnector", "NSNibConnector", "NSObject", NSSource=of, NSDestination=to, NSLabel=f"{name}: {path}", NSBinding=name, NSKeyPath=path,
                 NSNibBindingConnectorVersion=2, **more)


def nib(owner: str, objects: list[Thing], ties: list[Thing], windows: list[Thing] | None = None, within: list[Thing] | None = None) -> bytes:
    """`within` are objects that others of the file have."""
    root = Thing("NSCustomObject", NSClassName=owner)
    for tie in ties:
        for side in ("NSSource", "NSDestination"):
            if tie.has[side] is OWNER:
                tie.has[side] = root
    inner = within or []
    keys = [*objects, *inner]
    parents = [root] * len(objects) + objects[:1] * len(inner)
    data = Thing("NSIBObjectData", NSRoot=root, NSVisibleWindows=array(*(windows or []), kind="NSMutableSet"), NSConnections=array(*ties),
                 NSObjectsKeys=array(*keys, kind="NSArray"), NSObjectsValues=array(*parents, kind="NSArray"), NSOidsKeys=array(kind="NSArray"), NSOidsValues=array(kind="NSArray"))
    return archive({"IB.objectdata": data})


# Who the file is for.
OWNER = Thing("NSCustomObject")


def item(title: str, key: str = "", keys: int = COMMAND, **more: object) -> Thing:
    return Thing("NSMenuItem", NSTitle=title, NSKeyEquiv=key, NSKeyEquivModMask=keys, NSMnemonicLoc=0x7FFFFFFF, **more)


def menu(title: str, *items: Thing, **more: object) -> Thing:
    all_ = array(*items)
    new = Thing("NSMenu", NSTitle=title, NSMenuItems=all_, **more)
    for one in items:
        one.has["NSMenu"] = new
        if below := one.has.get("NSSubmenu"):
            one.has |= {"NSTarget": below, "NSAction": "submenuAction:"}
    return new


def font(size: float = 13.0, flags: int = 1044) -> Thing:
    return Thing("NSFont", NSSize=size, NSfFlags=flags, NSName=".AppleSystemUIFont")


def colour(name: str) -> Thing:
    return Thing("NSColor", NSColorSpace=6, NSCatalogName="System", NSColorName=name, NSColor=Thing("NSColor", NSColorSpace=3, NSWhite=b"0.5\0"))


def view(kind: str, place: tuple[float, float, float, float], *parents: str, flags: int = 0x100 | 0xC, **more: object) -> Thing:
    x, y, width, height = place
    return Thing(kind, *(parents or VIEW[1:]), NSFrame=f"{{{{{x:g}, {y:g}}}, {{{width:g}, {height:g}}}}}", NSvFlags=flags, NSNextResponder=None, **more)


def control(kind: str, place: tuple[float, float, float, float], cell: Thing, *parents: str, flags: int = 0x100 | 0xC, **more: object) -> Thing:
    new = view(kind, place, *(parents or CONTROL), flags=flags, NSEnabled=True, NSCell=cell, **more)
    cell.has["NSControlView"] = new
    return new


def words(text: str, place: tuple[float, float, float, float], editable: bool = False, **more: object) -> Thing:
    # Editable, selectable, with an edge that is let in.
    flags = (0x1000_0000 | 0x0020_0000 | 0x0040_0000 | 0x0400_0000) if editable else 0x0400_0000
    cell = Thing("NSTextFieldCell", *ACTION_CELL, NSCellFlags=flags, NSCellFlags2=0x1000_0000, NSContents=text, NSSupport=font(), NSBackgroundColor=colour("textBackgroundColor" if editable else "controlColor"),
                 NSTextColor=colour("controlTextColor"), **({"NSDrawsBackground": True} if editable else {}), **more)
    return control("NSTextField", place, cell)


def button(text: str, place: tuple[float, float, float, float], source: str | None = None, state: bool = False, key: str = "") -> Thing:
    mark = {"NSAlternateImage": Thing("NSButtonImageSource", NSImageName=source)} if source else {}
    looks = 0x4800_0000 | 0x20_0000 if source else 0x0080_0000
    cell = Thing("NSButtonCell", *ACTION_CELL, NSCellFlags=0x0400_0000 | (0x8000_0000 if state else 0), NSCellFlags2=0x0800_0000, NSButtonFlags=looks, NSButtonFlags2=2 if source else 1, NSContents=text,
                 NSSupport=font(), NSKeyEquivalent=key, NSAlternateContents="", NSPeriodicDelay=400, NSPeriodicInterval=75, **mark)
    return control("NSButton", place, cell)


def window(title: str, place: tuple[float, float, float, float], inside: list[Thing], style: int = 15, kind: str = "NSWindow", **more: object) -> Thing:
    x, y, width, height = place
    content = Thing("NSView", *VIEW[1:], NSvFlags=0x100, NSFrameSize=f"{{{width:g}, {height:g}}}", NSSubviews=array(*inside), NSNextResponder=None)
    for one in inside:
        one.has["NSSuperview"] = content
    return Thing("NSWindowTemplate", NSWindowStyleMask=style, NSWindowBacking=2, NSWindowRect=f"{{{{{x:g}, {y:g}}}, {{{width:g}, {height:g}}}}}", NSWTFlags=0x4000_0000, NSWindowTitle=title,
                 NSWindowClass=kind, NSViewClass=None, NSWindowView=content, NSScreenRect="{{0, 0}, {1440, 877}}", NSMaxSize="{10000000000000, 10000000000000}", **more)


def main_menu() -> bytes:
    """What the program begins with: menus, a window, and who looks after them."""
    keeper = Thing("NSCustomObject", NSClassName="Keeper")
    choices = Thing("NSUserDefaultsController", NSSharedInstance=True)
    nobody = Thing("NSCustomObject", NSClassName="FirstResponder")
    quit_, copy, light = item("Quit Hut", "q"), item("Copy", "c"), item("Light the fire", "l")
    menus = menu("Main", item("Hut", NSSubmenu=menu("Hut", light, Thing("NSMenuItem", NSIsSeparator=True, NSTitle="", NSKeyEquiv="", NSIsDisabled=True), quit_, NSName="_NSAppleMenu")),
                 item("Edit", NSSubmenu=menu("Edit", copy)), NSName="_NSMainMenu")

    said, name = words("a wolf in a hut", (20, 260, 200, 17)), words("", (20, 226, 200, 22), editable=True, NSPlaceholderString="who is there")
    press = button("Light", (14, 186, 92, 32), key="\r")
    smoke, door = button("Smoke", (20, 160, 120, 18), "NSSwitch", state=True), button("Door open", (150, 160, 120, 18), "NSRadioButton")
    pop_up = menu("OtherViews", item("Pine", keys=0, NSTag=3), item("Birch", keys=0, NSTag=5), item("Oak", keys=0, NSTag=7))
    wood_cell = Thing("NSPopUpButtonCell", "NSMenuItemCell", "NSButtonCell", *ACTION_CELL, NSCellFlags=0x0400_0000, NSCellFlags2=0x0800_0000, NSButtonFlags=0x0080_0000, NSButtonFlags2=1, NSContents=None,
                      NSSupport=font(), NSMenu=pop_up, NSMenuItem=pop_up.has["NSMenuItems"].has["NS.objects"][1], NSUsesItemFromMenu=True, NSAltersState=True, NSArrowPosition=2, NSPreferredEdge=1,
                      NSSelectedIndex=1, NSKeyEquivalent="", NSAlternateContents="")
    wood = control("NSPopUpButton", (118, 188, 110, 26), wood_cell, "NSButton", *CONTROL)
    parts = [Thing("NSSegmentItem", NSSegmentItemLabel=label, NSSegmentItemTag=tag, NSSegmentItemImageScaling=0, **more) for label, tag, more in
             (("Day", 1, {}), ("Dusk", 2, {"NSSegmentItemSelected": True}), ("Night", 4, {"NSSegmentItemWidth": 60.0}))]
    times = control("NSSegmentedControl", (18, 122, 170, 24), Thing("NSSegmentedCell", *ACTION_CELL, NSCellFlags=0x0400_0000, NSCellFlags2=0, NSSupport=font(), NSSegmentImages=array(*parts), NSSelectedSegment=1,
                                                                 NSSegmentStyle=1))
    heat = control("NSSlider", (18, 92, 200, 24), Thing("NSSliderCell", *ACTION_CELL, NSCellFlags=0x0408_0000, NSCellFlags2=0, NSContents="", NSMaxValue=30.0, NSMinValue=10.0, NSValue=21.0, NSAltIncValue=0.0,
                                                       NSNumberOfTickMarks=0, NSTickMarkPosition=1, NSAllowsTickMarkValuesOnly=False, NSVertical=False))
    bar = view("NSProgressIndicator", (20, 70, 200, 20), NSMaxValue=50.0, NSpiFlags=0x4000)
    head = lambda text: Thing("NSTableHeaderCell", "NSTextFieldCell", *ACTION_CELL, NSCellFlags=0x0400_0000, NSCellFlags2=0x1000_0000, NSContents=text, NSSupport=font(11.0, 3100), NSTextColor=colour("headerTextColor"))
    shown = lambda: Thing("NSTextFieldCell", *ACTION_CELL, NSCellFlags=0x1420_0040, NSCellFlags2=0x1000_0800, NSContents="Text Cell", NSSupport=font(), NSBackgroundColor=colour("controlBackgroundColor"), NSTextColor=colour("controlTextColor"))
    columns = [Thing("NSTableColumn", NSIdentifier=name_, NSWidth=wide, NSMinWidth=40.0, NSMaxWidth=1000.0, NSHeaderCell=head(title), NSDataCell=shown(), NSResizingMask=3, NSIsResizeable=True, NSIsEditable=True)
               for name_, title, wide in (("who", "Who", 90.0), ("where", "Where", 80.0))]
    guests = view("NSTableView", (0, 0, 190, 100), *CONTROL, flags=0x112, NSEnabled=True, NSTableColumns=array(*columns), NSRowHeight=17.0, NSIntercellSpacingWidth=3.0, NSIntercellSpacingHeight=2.0,
                  NSTvFlags=0x9200_0000 - 0x1_0000_0000, NSBackgroundColor=colour("controlBackgroundColor"), NSGridColor=colour("gridColor"), NSColumnAutoresizingStyle=4,
                  NSHeaderView=view("NSTableHeaderView", (0, 0, 190, 17)), NSDataSource=None, NSDelegate=None)
    clip = view("NSClipView", (1, 1, 190, 128), flags=0x900, NSDocView=guests, NSSubviews=array(guests), NSBGColor=colour("controlBackgroundColor"), NScvFlags=4)
    scroll = view("NSScrollView", (240, 146, 192, 130), flags=0x112, NSContentView=clip, NSSubviews=array(clip), NSsFlags=0x20012 | 0x200)
    # A view of the program's, as the file has it and as it has the class of another in its place.
    fire = view("NSCustomView", (240, 20, 90, 110), NSClassName="Fire", NSViewConstraints=None)
    ember = view("NSClassSwapper", (20, 20, 90, 30), NSClassName="Ember", NSOriginalClassName="NSButton", NSEnabled=True)
    ember.has["NSCell"] = Thing("NSButtonCell", *ACTION_CELL, NSCellFlags=0x0400_0000, NSCellFlags2=0x0800_0000, NSButtonFlags=0x0080_0000, NSButtonFlags2=1, NSContents="Ember", NSSupport=font(), NSControlView=ember)
    # What nobody here has: as much of it as it has in common with others is there.
    far = view("FarView", (340, 20, 90, 110), *VIEW, NSSubviews=array(words("far", (4, 80, 60, 17))))
    hut = window("Hut", (120, 300, 452, 296), [said, name, press, smoke, door, wood, times, heat, bar, scroll, fire, ember, far], NSWindowContentMinSize="{300, 200}")
    ties = [
        outlet(OWNER, "delegate", keeper), outlet(keeper, "window", hut), outlet(keeper, "said", said), outlet(keeper, "name", name), outlet(keeper, "wood", wood), outlet(keeper, "times", times),
        outlet(keeper, "heat", heat), outlet(keeper, "bar", bar), outlet(keeper, "guests", guests), outlet(keeper, "fire", fire), outlet(keeper, "ember", ember), outlet(keeper, "smoke", smoke),
        outlet(keeper, "door", door), outlet(keeper, "press", press), outlet(guests, "dataSource", keeper), outlet(guests, "delegate", keeper), outlet(hut, "delegate", keeper), outlet(keeper, "far", far),
        action(quit_, "terminate:", OWNER), action(copy, "copy:", nobody), action(light, "light:", keeper), action(press, "light:", keeper), action(times, "time:", keeper), action(heat, "warm:", keeper),
        binding(smoke, "value", choices, "values.smoke"), binding(door, "enabled", choices, "values.smoke", NSValueTransformerName="NSNegateBoolean"), binding(name, "value", choices, "values.guest"),
    ]
    return nib("NSApplication", [nobody, menus, hut, keeper, choices], ties, [hut], [said, name, press, smoke, door, wood, times, heat, bar, scroll, fire, ember, far, quit_, copy, light])


def panel() -> bytes:
    """The window of a window's controller, laid out by rules."""
    text, close = words("behind the door", (20, 40, 120, 17)), button("Shut", (20, 8, 80, 24))
    room = window("Room", (0, 0, 260, 90), [text, close], NSUserInterfaceItemIdentifier="room")
    content = room.has["NSWindowView"]

    def rule(a: Thing, side: int, b: Thing | None, other: int, plus: float, **more: object) -> Thing:
        return Thing("NSLayoutConstraint", NSFirstItem=a, NSFirstAttribute=side, NSFirstAttributeV2=side, NSSecondItem=b, NSSecondAttribute=other, NSSecondAttributeV2=other, NSRelation=0, NSConstant=plus,
                     NSConstantV2=plus, NSShouldBeArchived=True, **more)

    for one in (text, close):
        one.has["NSDoNotTranslateAutoresizingMask"] = True
    content.has["NSViewConstraints"] = array(rule(text, 5, content, 5, 30.0), rule(text, 3, content, 3, 12.0), rule(content, 6, close, 6, 14.0), rule(content, 4, close, 4, 10.0))
    close.has["NSViewConstraints"] = array(rule(close, 7, None, 0, 100.0, NSPriority=900))
    ties = [outlet(OWNER, "window", room), outlet(OWNER, "text", text), outlet(OWNER, "shut", close), action(close, "close", OWNER), outlet(room, "delegate", OWNER)]
    return nib("Room", [room], ties, within=[text, close])


def shelf() -> bytes:
    """The view of a view's controller."""
    text = words("three jars", (10, 10, 100, 17))
    box = view("NSBox", (0, 0, 160, 90), NSBoxType=0, NSBorderType=3, NSTitlePosition=2, NSTransparent=False, NSOffsets="{5, 5}",
               NSTitleCell=Thing("NSTextFieldCell", *ACTION_CELL, NSCellFlags=0x0400_0000, NSCellFlags2=0, NSContents="Shelf", NSSupport=font(11.0, 3100)),
               NSContentView=Thing("NSView", *VIEW[1:], NSvFlags=0x112, NSFrame="{{2, 2}, {156, 70}}", NSSubviews=array(text)))
    whole = Thing("NSCustomView", *VIEW, NSClassName="NSView", NSvFlags=0x10C, NSFrameSize="{180, 100}", NSSubviews=array(box))
    return nib("Shelf", [whole], [outlet(OWNER, "view", whole), outlet(OWNER, "jars", text)], within=[box, text])


def paper_menu() -> bytes:
    """The menus of a program whose windows are of files: nobody is named who does it."""
    keeper, nobody = Thing("NSCustomObject", NSClassName="Keeper"), Thing("NSCustomObject", NSClassName="FirstResponder")
    told = {item(title, key): what for title, key, what in (
        ("New", "n", "newDocument:"), ("Open…", "o", "openDocument:"), ("Close", "w", "performClose:"), ("Save", "s", "saveDocument:"), ("Save As…", "S", "saveDocumentAs:"),
        ("Revert to Saved", "", "revertDocumentToSaved:"), ("Undo", "z", "undo:"), ("Redo", "Z", "redo:"), ("Cut", "x", "cut:"), ("Copy", "c", "copy:"), ("Paste", "v", "paste:"))}
    files, edits = list(told)[:6], list(told)[6:]
    clear, quit_ = item("Clear Menu"), item("Quit Paper", "q")
    files.insert(2, item("Open Recent", NSSubmenu=menu("Open Recent", clear, NSName="_NSRecentDocumentsMenu")))
    menus = menu("Main", item("Paper", NSSubmenu=menu("Paper", quit_, NSName="_NSAppleMenu")), item("File", NSSubmenu=menu("File", *files)), item("Edit", NSSubmenu=menu("Edit", *edits)), NSName="_NSMainMenu")
    ties = [outlet(OWNER, "delegate", keeper), action(quit_, "terminate:", OWNER), action(clear, "clearRecentDocuments:", nobody), *(action(one, what, nobody) for one, what in told.items())]
    return nib("NSApplication", [nobody, menus, keeper], ties, within=[quit_, clear, *told])


def paper() -> bytes:
    """The window of a document, which has it from its file."""
    sheet = window("Window", (90, 200, 380, 220), [])
    return nib("Paper", [sheet], [outlet(OWNER, "window", sheet), outlet(sheet, "delegate", OWNER)])


HUT = {"MainMenu": main_menu, "Room": panel, "Shelf": shelf}
PAPER = {"MainMenu": paper_menu, "Paper": paper}


def write(folder: Path, all_: dict[str, Callable[[], bytes]]) -> None:
    for name, what in all_.items():
        (folder / f"{name}.nib").write_bytes(what())
