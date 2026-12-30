(function (own) {
  "use strict";
  const { ask, node, make, id, give, handler, described } = own;
  const window = globalThis;
  const define = (object, key, get, set) => Object.defineProperty(object, key, { get, set, enumerable: true, configurable: true });
  const tagged = (kind, name) => Object.defineProperty(kind.prototype, Symbol.toStringTag, { value: name, configurable: true });

  class DOMException extends Error {
    constructor(message = "", name = "Error") { super(message); Object.defineProperty(this, "name", { value: name, configurable: true }); }
  }
  const refuse = (name, why) => { throw new DOMException(why, name); };

  // Events.

  class Event {
    #stopped = false; #halted = false; #prevented = false; #passive = false; #sent = false;
    constructor(type, more = {}) {
      this.type = String(type);
      this.bubbles = !!more.bubbles;
      this.cancelable = !!more.cancelable;
      this.composed = !!more.composed;
      this.target = null;
      this.currentTarget = null;
      this.eventPhase = 0;
      this.isTrusted = false;
      this.timeStamp = performance.now();
    }
    get defaultPrevented() { return this.#prevented; }
    get srcElement() { return this.target; }
    get returnValue() { return !this.#prevented; }
    set returnValue(on) { if (!on) this.preventDefault(); }
    get cancelBubble() { return this.#stopped; }
    set cancelBubble(on) { if (on) this.#stopped = true; }
    preventDefault() { if (this.cancelable && !this.#passive) this.#prevented = true; }
    stopPropagation() { this.#stopped = true; }
    stopImmediatePropagation() { this.#stopped = this.#halted = true; }
    composedPath() { return this.target ? pathOf(this.target) : []; }
    initEvent(type, bubbles, cancelable) { this.type = String(type); this.bubbles = !!bubbles; this.cancelable = !!cancelable; }
    initCustomEvent(type, bubbles, cancelable, detail) { this.initEvent(type, bubbles, cancelable); this.detail = detail; }

    static send(event, target) {
      if (event.#sent) refuse("InvalidStateError", "the event is on its way");
      event.#sent = true;
      event.#stopped = event.#halted = false;
      event.target = target;
      const path = pathOf(target);
      const at = (one, phase, capture) => {
        if (event.#stopped) return;
        event.currentTarget = one;
        event.eventPhase = phase;
        const all = listeners.get(one);
        const list = all && all.get(event.type);
        if (list) {
          for (const entry of [...list]) {
            if (event.#halted) break;
            if (entry.gone || (phase !== 2 && entry.capture !== capture) || (phase === 2 && entry.capture !== capture)) continue;
            if (entry.once) drop(one, event.type, entry);
            event.#passive = entry.passive;
            window.event = event;
            try {
              if (typeof entry.f === "function") {
                const said = entry.f.call(one, event);
                if (entry.handler && (said === false || (event.type === "beforeunload" && said !== undefined))) event.preventDefault();
              } else entry.f.handleEvent(event);
            } catch (error) { own.failed(error); }
            window.event = undefined;
            event.#passive = false;
          }
        }
      };
      for (let i = path.length - 1; i > 0; i--) at(path[i], 1, true);
      at(target, 2, true);
      at(target, 2, false);
      if (event.bubbles) for (let i = 1; i < path.length; i++) at(path[i], 3, false);
      event.currentTarget = null;
      event.eventPhase = 0;
      event.#sent = false;
      return !event.#prevented;
    }
  }
  const send = Event.send;
  delete Event.send;
  for (const [name, phase] of [["NONE", 0], ["CAPTURING_PHASE", 1], ["AT_TARGET", 2], ["BUBBLING_PHASE", 3]]) Event[name] = Event.prototype[name] = phase;

  // Each kind with what it says besides.
  const kinds = {
    CustomEvent: [Event, { detail: null }], UIEvent: [Event, { view: null, detail: 0 }], MessageEvent: [Event, { data: null, origin: "", source: null }], ErrorEvent: [Event, { message: "", filename: "", lineno: 0, error: null }],
    PopStateEvent: [Event, { state: null }], HashChangeEvent: [Event, { oldURL: "", newURL: "" }], ProgressEvent: [Event, { lengthComputable: false, loaded: 0, total: 0 }], SubmitEvent: [Event, { submitter: null }],
    PromiseRejectionEvent: [Event, { promise: null, reason: undefined }], StorageEvent: [Event, { key: null, oldValue: null, newValue: null }], ToggleEvent: [Event, { oldState: "", newState: "" }],
  };
  const under = {
    FocusEvent: ["UIEvent", { relatedTarget: null }], InputEvent: ["UIEvent", { data: null, inputType: "" }],
    MouseEvent: ["UIEvent", { clientX: 0, clientY: 0, screenX: 0, screenY: 0, button: 0, buttons: 0, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, relatedTarget: null }],
    KeyboardEvent: ["UIEvent", { key: "", code: "", keyCode: 0, which: 0, repeat: false, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, isComposing: false, location: 0 }],
  };
  const kindOf = {};
  const eventKind = (name, parent, fields) => {
    const kind = { [name]: class extends parent {
      constructor(type, more = {}) { super(type, more); for (const key of Object.keys(fields)) this[key] = more[key] === undefined ? fields[key] : more[key]; }
    } }[name];
    tagged(kind, name);
    kindOf[name] = kind;
    return kind;
  };
  for (const name of Object.keys(kinds)) eventKind(name, ...kinds[name]);
  for (const name of Object.keys(under)) eventKind(name, kindOf[under[name][0]], under[name][1]);
  eventKind("PointerEvent", kindOf.MouseEvent, { pointerId: 1, pointerType: "mouse", isPrimary: true });
  eventKind("WheelEvent", kindOf.MouseEvent, { deltaX: 0, deltaY: 0, deltaMode: 0 });
  Object.defineProperties(kindOf.MouseEvent.prototype, { pageX: { get() { return this.clientX + window.scrollX; } }, pageY: { get() { return this.clientY + window.scrollY; } }, x: { get() { return this.clientX; } }, y: { get() { return this.clientY; } } });
  give(kindOf.KeyboardEvent.prototype, { getModifierState(key) { return !!{ Control: this.ctrlKey, Shift: this.shiftKey, Alt: this.altKey, Meta: this.metaKey }[key]; } });

  const listeners = new WeakMap();
  const pathOf = (target) => {
    const path = [target];
    if (target instanceof Node) {
      for (let at = target.parentNode; at; at = at.parentNode) path.push(at);
      if (path[path.length - 1] === document) path.push(window);
    }
    return path;
  };
  const listOf = (target, type) => {
    let all = listeners.get(target);
    if (!all) listeners.set(target, all = new Map());
    let list = all.get(type);
    if (!list) all.set(type, list = []);
    return list;
  };
  const drop = (target, type, entry) => {
    entry.gone = true;
    const list = listOf(target, type), at = list.indexOf(entry);
    if (at >= 0) list.splice(at, 1);
  };
  const eventful = {
    addEventListener(type, f, more) {
      if (f === null || f === undefined) return;
      const on = this === undefined ? window : this;
      const { once = false, passive = false, capture = false, signal } = typeof more === "object" && more !== null ? more : { capture: !!more };
      if (signal && signal.aborted) return;
      const list = listOf(on, String(type));
      if (list.some((entry) => entry.f === f && entry.capture === !!capture && !entry.handler)) return;
      const entry = { f, once: !!once, passive: !!passive, capture: !!capture };
      list.push(entry);
      if (signal) signal.addEventListener("abort", () => drop(on, String(type), entry));
    },
    removeEventListener(type, f, more) {
      const on = this === undefined ? window : this;
      const capture = typeof more === "object" && more !== null ? !!more.capture : !!more;
      const entry = listOf(on, String(type)).find((entry) => entry.f === f && entry.capture === capture && !entry.handler);
      if (entry) drop(on, String(type), entry);
    },
    dispatchEvent(event) {
      if (!(event instanceof Event)) throw new TypeError("this is no Event");
      return send(event, this === undefined ? window : this);
    },
  };
  class EventTarget {}
  give(EventTarget.prototype, eventful);

  // `onclick` and its like, as a property and as an attribute.
  const handled = ("abort animationend animationstart beforeunload blur change click contextmenu dblclick drag dragend dragenter dragleave dragover dragstart drop error focus focusin focusout hashchange input invalid keydown keypress keyup load loadend loadstart " +
    "message mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup offline online pagehide pageshow paste pointercancel pointerdown pointerenter pointerleave pointermove pointerup popstate progress readystatechange reset resize scroll select storage submit timeout toggle touchcancel touchend touchmove touchstart transitionend unhandledrejection unload wheel").split(" ");
  const handlers = (object, names) => {
    for (const name of names) {
      define(object, "on" + name, function () {
        const on = this === undefined ? window : this;
        const all = listeners.get(on), list = all && all.get(name), entry = list && list.find((entry) => entry.handler);
        return entry ? entry.f : null;
      }, function (f) {
        const on = this === undefined ? window : this;
        const list = listOf(on, name), had = list.find((entry) => entry.handler);
        if (typeof f !== "function" && (typeof f !== "object" || f === null)) { if (had) drop(on, name, had); } else if (had) had.f = f;
        else list.push({ f, once: false, passive: false, capture: false, handler: true });
      });
    }
  };
  const attributed = (element, name, value) => {
    const type = name.slice(2);
    if (!handled.includes(type)) return;
    const on = element instanceof HTMLBodyElement && ["load", "unload", "beforeunload", "resize", "hashchange", "message", "popstate", "storage", "error", "blur", "focus", "scroll", "online", "offline"].includes(type) ? window : element;
    if (value === null) { on["on" + type] = null; return; }
    if (!ask("inline")) return;
    try { on["on" + type] = handler("on" + type, value); } catch (error) { own.failed(error); }
  };

  // Parts of the page.

  const wrap = (at) => {
    if (at === undefined || at < 0) return null;
    if (at === "document") return document;
    const known = node(at);
    if (known) return known;
    return make(at, classOf(ask("name", at)).prototype);
  };
  const all = (ids) => new NodeList(ids.map(wrap));
  const part = (value) => {
    const at = id(value);
    if (at === undefined) throw new TypeError("this is no part of a page");
    return at;
  };
  const some = (at) => { if (at === undefined) refuse("QuotaExceededError", "the page has too many parts"); return at; };
  const asPart = (value) => (value instanceof Node ? value : document.createTextNode(value));

  // Lists of parts, as they are at the time.
  class NodeList extends Array {
    static get [Symbol.species]() { return Array; }
    constructor(all) { super(); if (Array.isArray(all)) for (const one of all) this.push(one); }
    item(at) { return this[at] === undefined ? null : this[at]; }
    namedItem(name) { return this.find((one) => one.id === name || one.getAttribute("name") === name) || null; }
  }

  let observers = [];
  const note = (type, target, more) => {
    for (const one of observers) one.told({ type, target, addedNodes: [], removedNodes: [], previousSibling: null, nextSibling: null, attributeName: null, oldValue: null, ...more });
  };

  class Node extends EventTarget {
    get nodeType() { const name = ask("name", part(this)); return name === undefined ? 3 : name === "#comment" ? 8 : name === "#fragment" ? 11 : 1; }
    get nodeName() { const name = ask("name", part(this)); return name === undefined ? "#text" : name === "#fragment" ? "#document-fragment" : name[0] === "#" ? name : name.toUpperCase(); }
    get nodeValue() { return this.nodeType === 1 || this.nodeType === 11 ? null : ask("text", part(this)); }
    set nodeValue(text) { if (this.nodeType !== 1 && this.nodeType !== 11) this.textContent = text; }
    get ownerDocument() { return document; }
    get baseURI() { return document.baseURI; }
    get parentNode() { const at = part(this); return at === 0 ? document : wrap(ask("around", at, "parent")); }
    get parentElement() { const parent = this.parentNode; return parent instanceof Element ? parent : null; }
    get childNodes() { return all(ask("children", part(this), false)); }
    get firstChild() { return wrap(ask("around", part(this), "first")); }
    get lastChild() { return wrap(ask("around", part(this), "last")); }
    get nextSibling() { return wrap(ask("around", part(this), "next")); }
    get previousSibling() { return wrap(ask("around", part(this), "before")); }
    get isConnected() { return ask("top", part(this)) === 0; }
    getRootNode() { const top = ask("top", part(this)); return top === 0 ? document : wrap(top); }
    hasChildNodes() { return this.firstChild !== null; }
    contains(other) { return other === null || other === undefined ? false : ask("within", part(other), part(this)); }
    isSameNode(other) { return this === other; }
    isEqualNode(other) { return other instanceof Node && ask("written", part(this), true) === ask("written", part(other), true); }
    compareDocumentPosition(other) {
      if (this === other) return 0;
      const [a, b] = [part(this), part(other)];
      if (ask("top", a) !== ask("top", b)) return 1 | 32 | 2;
      if (ask("within", b, a)) return 16 | 4;
      if (ask("within", a, b)) return 8 | 2;
      return ask("follows", b, a) ? 4 : 2;
    }
    get textContent() { return ask("text", part(this)); }
    set textContent(text) {
      const removed = observers.length ? [...this.childNodes] : [];
      gone(this.nodeType === 1 ? [...ask("children", part(this), true)] : []);
      ask("write", part(this), text === null || text === undefined ? "" : String(text));
      if (this.nodeType === 1 || this.nodeType === 11) note("childList", this, { removedNodes: removed, addedNodes: observers.length ? [...this.childNodes] : [] }); else note("characterData", this, {});
    }
    insertBefore(one, before) {
      if (!(one instanceof Node)) throw new TypeError("this is no part of a page");
      const parts = one.nodeType === 11 ? [...one.childNodes] : [one];
      const was = one.nodeType !== 11 && observers.length ? one.parentNode : null;
      const was_there = one.nodeType !== 11 && defined.size > 0 && one.isConnected;
      if (!ask("put", part(one), part(this), before === null || before === undefined ? -1 : part(before))) refuse("HierarchyRequestError", "the part cannot be put there");
      if (was) note("childList", was, { removedNodes: [one] });
      note("childList", this, { addedNodes: parts });
      if (was_there) gone([part(one)]);
      came(parts);
      return one;
    }
    appendChild(one) { return this.insertBefore(one, null); }
    removeChild(one) {
      if (!(one instanceof Node) || one.parentNode !== this) refuse("NotFoundError", "the part is not in this one");
      const there = defined.size > 0 && one.isConnected;
      ask("take", part(one));
      if (there) gone([part(one)]);
      note("childList", this, { removedNodes: [one] });
      return one;
    }
    replaceChild(one, old) { const next = old.nextSibling; this.removeChild(old); this.insertBefore(one, next === one ? next.nextSibling : next); return old; }
    cloneNode(deep) { const copy = wrap(some(ask("copy", part(this), !!deep))); upgraded(copy); return copy; }
    normalize() {}
  }
  for (const [name, number] of [["ELEMENT_NODE", 1], ["TEXT_NODE", 3], ["COMMENT_NODE", 8], ["DOCUMENT_NODE", 9], ["DOCUMENT_FRAGMENT_NODE", 11], ["DOCUMENT_POSITION_DISCONNECTED", 1], ["DOCUMENT_POSITION_PRECEDING", 2], ["DOCUMENT_POSITION_FOLLOWING", 4], ["DOCUMENT_POSITION_CONTAINS", 8], ["DOCUMENT_POSITION_CONTAINED_BY", 16]]) Node[name] = Node.prototype[name] = number;

  const beside = {
    before(...more) { const parent = this.parentNode; if (parent) for (const one of more) parent.insertBefore(asPart(one), this); },
    after(...more) { const parent = this.parentNode; if (parent) { const next = this.nextSibling; for (const one of more) parent.insertBefore(asPart(one), next); } },
    replaceWith(...more) { const parent = this.parentNode; if (parent) { const next = this.nextSibling; parent.removeChild(this); for (const one of more) parent.insertBefore(asPart(one), next); } },
    remove() { const parent = this.parentNode; if (parent) parent.removeChild(this); },
    get nextElementSibling() { let at = this.nextSibling; while (at && at.nodeType !== 1) at = at.nextSibling; return at; },
    get previousElementSibling() { let at = this.previousSibling; while (at && at.nodeType !== 1) at = at.previousSibling; return at; },
  };
  const selected = (from, text, one) => {
    const found = ask("select", from, String(text), one);
    if (found === undefined) refuse("SyntaxError", "'" + text + "' is no selector");
    return found;
  };
  const quoted = (text) => '"' + String(text).replace(/["\\]/g, "\\$&") + '"';
  const holding = {
    append(...more) { for (const one of more) this.appendChild(asPart(one)); },
    prepend(...more) { const first = this.firstChild; for (const one of more) this.insertBefore(asPart(one), first); },
    replaceChildren(...more) { this.textContent = ""; this.append(...more); },
    get children() { return all(ask("children", part(this), true)); },
    get childElementCount() { return ask("children", part(this), true).length; },
    get firstElementChild() { return wrap(ask("children", part(this), true)[0]); },
    get lastElementChild() { return wrap(ask("children", part(this), true).at(-1)); },
    querySelector(text) { return wrap(selected(part(this), text, true)[0]); },
    querySelectorAll(text) { return all(selected(part(this), text, false)); },
  };
  const finding = {
    getElementsByTagName(name) { return all(name === "*" ? selected(part(this), "*", false) : ask("named", part(this), String(name).toLowerCase())); },
    getElementsByTagNameNS(_, name) { return this.getElementsByTagName(name); },
    getElementsByClassName(names) { return all(selected(part(this), String(names).trim().split(/\s+/).map((name) => "[class~=" + quoted(name) + "]").join(""), false)); },
  };

  class CharacterData extends Node {
    get data() { return this.textContent; }
    set data(text) { this.textContent = text; }
    get length() { return this.data.length; }
    appendData(text) { this.data += text; }
    substringData(from, count) { return this.data.substr(from, count); }
    deleteData(from, count) { const text = this.data; this.data = text.slice(0, from) + text.slice(from + count); }
    insertData(from, more) { const text = this.data; this.data = text.slice(0, from) + more + text.slice(from); }
    replaceData(from, count, more) { const text = this.data; this.data = text.slice(0, from) + more + text.slice(from + count); }
  }
  give(CharacterData.prototype, beside);
  class Text extends CharacterData {
    constructor(text = "") { return make(some(ask("newText", String(text))), new.target.prototype); }
    get wholeText() { return this.data; }
    splitText(at) { const rest = document.createTextNode(this.data.slice(at)); this.data = this.data.slice(0, at); if (this.parentNode) this.parentNode.insertBefore(rest, this.nextSibling); return rest; }
  }
  class Comment extends CharacterData {}
  class DocumentFragment extends Node {
    constructor() { return make(some(ask("newElement", "#fragment")), new.target.prototype); }
    getElementById(name) { return wrap(selected(part(this), "[id=" + quoted(name) + "]", true)[0]); }
  }
  give(DocumentFragment.prototype, holding);

  const camel = (name) => name.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
  const kebab = (name) => name.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());

  class DOMTokenList {
    #of; #name;
    constructor(of, name) { this.#of = of; this.#name = name; }
    #all() { return [...new Set((this.#of.getAttribute(this.#name) || "").split(/\s+/).filter((one) => one))]; }
    #set(all) { this.#of.setAttribute(this.#name, all.join(" ")); }
    get length() { return this.#all().length; }
    get value() { return this.#of.getAttribute(this.#name) || ""; }
    set value(text) { this.#of.setAttribute(this.#name, text); }
    item(at) { return this.#all()[at] || null; }
    contains(name) { return this.#all().includes(String(name)); }
    add(...names) { const had = this.#all(), now = [...new Set([...had, ...names.map(String)])]; if (now.length !== had.length) this.#set(now); }
    remove(...names) { const had = this.#all(), now = had.filter((one) => !names.includes(one)); if (now.length !== had.length) this.#set(now); }
    toggle(name, on) { const has = this.contains(name); if (on === undefined) on = !has; if (on && !has) this.add(name); else if (!on && has) this.remove(name); return !!on; }
    replace(old, name) { if (!this.contains(old)) return false; this.#set(this.#all().map((one) => (one === old ? name : one))); return true; }
    forEach(f, self) { this.#all().forEach((one, at) => f.call(self, one, at, this)); }
    [Symbol.iterator]() { return this.#all()[Symbol.iterator](); }
    values() { return this.#all().values(); }
    toString() { return this.value; }
  }

  // What `style` says, as the attribute does.
  const declared = (text) => {
    const found = new Map();
    let from = 0, deep = 0, quote = "";
    const add = (one) => { const at = one.indexOf(":"); if (at > 0) { const name = one.slice(0, at).trim(); found.set(name.startsWith("--") ? name : name.toLowerCase(), one.slice(at + 1).trim()); } };
    for (let at = 0; at < text.length; at++) {
      const c = text[at];
      if (quote) { if (c === quote) quote = ""; } else if (c === '"' || c === "'") quote = c; else if (c === "(") deep++; else if (c === ")") deep--;
      else if (c === ";" && deep <= 0) { add(text.slice(from, at)); from = at + 1; }
    }
    add(text.slice(from));
    return found;
  };
  const styleOf = (read, write) => {
    const set = (name, value, urgent) => {
      const all = declared(read());
      value = value === null || value === undefined ? "" : String(value).trim();
      if (value === "") all.delete(name); else all.set(name, value + (urgent ? " !important" : ""));
      write([...all].map(([name, value]) => name + ": " + value + ";").join(" "));
    };
    const get = (name) => (declared(read()).get(name) || "").replace(/\s*!important$/, "");
    const own = {
      setProperty: (name, value, urgent) => set(name.startsWith("--") ? name : name.toLowerCase(), value, urgent === "important"),
      getPropertyValue: (name) => get(name),
      getPropertyPriority: (name) => ((declared(read()).get(name) || "").endsWith("!important") ? "important" : ""),
      removeProperty: (name) => { const had = get(name); set(name, ""); return had; },
      item: (at) => [...declared(read()).keys()][at] || "",
    };
    return new Proxy(own, {
      get(own, key) {
        if (typeof key === "symbol" || key in own) return own[key];
        if (key === "cssText") return read();
        if (key === "length") return declared(read()).size;
        return get(key === "cssFloat" ? "float" : key.startsWith("webkit") ? "-" + kebab(key) : kebab(key));
      },
      set(_, key, value) { if (key === "cssText") write(String(value)); else set(key === "cssFloat" ? "float" : key.startsWith("webkit") ? "-" + kebab(key) : kebab(key), value); return true; },
      has: (own, key) => typeof key === "string" && (key in own || key === "cssText" || /^[a-zA-Z-]+$/.test(key)),
    });
  };

  class DOMRect {
    constructor(x = 0, y = 0, width = 0, height = 0) { Object.assign(this, { x, y, width, height, left: x, top: y, right: x + width, bottom: y + height }); }
    toJSON() { return { ...this }; }
  }

  // Selectors for the page alone are made for all of a part.
  class Element extends Node {
    get tagName() { return this.nodeName; }
    get localName() { return ask("name", part(this)); }
    get namespaceURI() { return "http://www.w3.org/1999/xhtml"; }
    get prefix() { return null; }
    getAttribute(name) { const value = ask("attribute", part(this), String(name).toLowerCase()); return value === undefined ? null : value; }
    setAttribute(name, value) {
      name = String(name).toLowerCase();
      value = String(value);
      if (!name || /[\s"'>/=]/.test(name)) refuse("InvalidCharacterError", "this is no name for an attribute");
      const had = observers.length || defined.size ? this.getAttribute(name) : null;
      if (!ask("setAttribute", part(this), name, value)) refuse("QuotaExceededError", "it has too many attributes");
      if (name.startsWith("on")) attributed(this, name, value);
      changedAttribute(this, name, had, value);
    }
    removeAttribute(name) {
      name = String(name).toLowerCase();
      const had = this.getAttribute(name);
      if (had === null) return;
      ask("removeAttribute", part(this), name);
      if (name.startsWith("on")) attributed(this, name, null);
      changedAttribute(this, name, had, null);
    }
    hasAttribute(name) { return this.getAttribute(name) !== null; }
    hasAttributes() { return ask("attributes", part(this)).length > 0; }
    toggleAttribute(name, on = !this.hasAttribute(name)) { if (on) { if (!this.hasAttribute(name)) this.setAttribute(name, ""); } else this.removeAttribute(name); return !!on; }
    getAttributeNames() { return ask("attributes", part(this)).map(([name]) => name); }
    getAttributeNS(_, name) { return this.getAttribute(name); }
    setAttributeNS(_, name, value) { this.setAttribute(name, value); }
    removeAttributeNS(_, name) { this.removeAttribute(name); }
    getAttributeNode(name) { return this.attributes.find((one) => one.name === name) || null; }
    get attributes() {
      const list = new NodeList(ask("attributes", part(this)).map(([name, value]) => ({ name, value, nodeName: name, nodeValue: value, localName: name, specified: true, ownerElement: this })));
      Object.defineProperty(list, "getNamedItem", { value: (name) => list.find((one) => one.name === name) || null });
      return list;
    }
    get id() { return this.getAttribute("id") || ""; }
    set id(value) { this.setAttribute("id", value); }
    get className() { return this.getAttribute("class") || ""; }
    set className(value) { this.setAttribute("class", value); }
    get classList() { return new DOMTokenList(this, "class"); }
    set classList(value) { this.setAttribute("class", value); }
    get slot() { return this.getAttribute("slot") || ""; }
    get innerHTML() { return ask("written", part(this), false); }
    set innerHTML(text) {
      const read = wrap(some(ask("read", text === null ? "" : String(text))));
      this.textContent = "";
      if (this instanceof HTMLTemplateElement) this.content.replaceChildren(read); else this.appendChild(read);
    }
    get outerHTML() { return ask("written", part(this), true); }
    set outerHTML(text) { this.replaceWith(wrap(some(ask("read", String(text))))); }
    insertAdjacentElement(where, one) {
      where = where.toLowerCase();
      if (where === "beforebegin") this.before(one); else if (where === "afterbegin") this.prepend(one); else if (where === "beforeend") this.append(one); else if (where === "afterend") this.after(one); else refuse("SyntaxError", "no such place");
      return one;
    }
    insertAdjacentHTML(where, text) { this.insertAdjacentElement(where, wrap(some(ask("read", String(text))))); }
    insertAdjacentText(where, text) { this.insertAdjacentElement(where, document.createTextNode(text)); }
    matches(text) { const is = ask("matches", part(this), String(text)); if (is === undefined) refuse("SyntaxError", "'" + text + "' is no selector"); return is; }
    webkitMatchesSelector(text) { return this.matches(text); }
    closest(text) { for (let at = this; at instanceof Element; at = at.parentNode) if (at.matches(text)) return at; return null; }
    getBoundingClientRect() { const [x, y, w, h] = ask("rect", part(this)); return new DOMRect(x - window.scrollX, y - window.scrollY, w, h); }
    getClientRects() { const rect = this.getBoundingClientRect(); return rect.width || rect.height ? [rect] : []; }
    get clientWidth() { return part(this) === 0 ? window.innerWidth : ask("rect", part(this))[2]; }
    get clientHeight() { return part(this) === 0 ? window.innerHeight : ask("rect", part(this))[3]; }
    get clientTop() { return 0; }
    get clientLeft() { return 0; }
    get scrollWidth() { return part(this) === 0 ? ask("page")[0] : this.clientWidth; }
    get scrollHeight() { return part(this) === 0 || this instanceof HTMLBodyElement ? ask("page")[1] : this.clientHeight; }
    get scrollTop() { return part(this) === 0 ? window.scrollY : 0; }
    set scrollTop(y) { if (part(this) === 0 || this instanceof HTMLBodyElement) window.scrollTo(window.scrollX, y); }
    get scrollLeft() { return part(this) === 0 ? window.scrollX : 0; }
    set scrollLeft(x) { if (part(this) === 0) window.scrollTo(x, window.scrollY); }
    scrollIntoView() { ask("see", part(this)); }
    scrollTo(...to) { if (part(this) === 0) window.scrollTo(...to); }
    animate() { return { finished: Promise.resolve(), cancel() {}, play() {}, pause() {}, finish() {}, addEventListener() {} }; }
    getAnimations() { return []; }
    attachShadow() { refuse("NotSupportedError", "WolfBrowser has no shadow trees"); }
    get shadowRoot() { return null; }
  }
  give(Element.prototype, beside);
  give(Element.prototype, holding);
  give(Element.prototype, finding);
  const changedAttribute = (element, name, had, value) => {
    note("attributes", element, { attributeName: name, oldValue: had });
    const kind = defined.size && defined.get(element.localName);
    if (kind && kind.watches.has(name) && typeof element.attributeChangedCallback === "function") guarded(() => element.attributeChangedCallback(name, had, value));
  };

  class HTMLElement extends Element {
    constructor() {
      // Only what `customElements` knows can be made so.
      if (pending) { const made = make(id(pending), new.target.prototype); pending = null; return made; }
      const name = [...defined].find(([, one]) => one.kind === new.target);
      if (!name) throw new TypeError("this element is made with createElement");
      return make(some(ask("newElement", name[0])), new.target.prototype);
    }
    get style() {
      let style = styles.get(this);
      if (!style) styles.set(this, style = styleOf(() => this.getAttribute("style") || "", (text) => (text ? this.setAttribute("style", text) : this.removeAttribute("style"))));
      return style;
    }
    set style(text) { this.setAttribute("style", text); }
    get dataset() {
      const name = (key) => "data-" + kebab(key);
      return new Proxy({}, {
        get: (_, key) => { if (typeof key === "symbol") return undefined; const value = this.getAttribute(name(key)); return value === null ? undefined : value; },
        set: (_, key, value) => { this.setAttribute(name(key), value); return true; },
        has: (_, key) => typeof key === "string" && this.hasAttribute(name(key)),
        deleteProperty: (_, key) => { this.removeAttribute(name(key)); return true; },
        ownKeys: (own) => { const keys = this.getAttributeNames().filter((one) => one.startsWith("data-")).map((one) => camel(one.slice(5))); for (const key of keys) own[key] = this.getAttribute(name(key)); return keys; },
      });
    }
    get innerText() { return ask("words", part(this)); }
    set innerText(text) { this.textContent = ""; String(text).split("\n").forEach((line, at) => { if (at) this.append(document.createElement("br")); if (line) this.append(line); }); }
    get outerText() { return this.innerText; }
    get offsetWidth() { return ask("rect", part(this))[2]; }
    get offsetHeight() { return ask("rect", part(this))[3]; }
    get offsetLeft() { return ask("rect", part(this))[0]; }
    get offsetTop() { return ask("rect", part(this))[1]; }
    get offsetParent() { const [, , w, h] = ask("rect", part(this)); return w || h ? document.body : null; }
    get tabIndex() { const value = parseInt(this.getAttribute("tabindex")); return isNaN(value) ? (/^(A|BUTTON|INPUT|SELECT|TEXTAREA)$/.test(this.tagName) ? 0 : -1) : value; }
    set tabIndex(value) { this.setAttribute("tabindex", value); }
    get isContentEditable() { return false; }
    click() { if (!this.disabled) clicked(this, {}); }
    focus() { focused(this); }
    blur() { if (wrap(ask("focused")) === this) focused(null); }
  }
  const focused = (to) => {
    const old = wrap(ask("focused"));
    if (old === to) return;
    ask("focus", to ? part(to) : -1);
    for (const [one, other, kinds] of [[old, to, ["blur", "focusout"]], [to, old, ["focus", "focusin"]]]) {
      if (one) for (const kind of kinds) send(new kindOf.FocusEvent(kind, { bubbles: kind.length > 5, relatedTarget: other }), one);
    }
  };
  const styles = new WeakMap();
  handlers(Element.prototype, handled);

  // Attributes as properties: a text, there or not, a number, an address.
  const reflect = (kind, texts, bools = "", numbers = "", addresses = "") => {
    const each = (names, f) => names.split(" ").filter((name) => name).forEach((name) => f(name, { httpEquiv: "http-equiv", htmlFor: "for", acceptCharset: "accept-charset" }[name] || name.toLowerCase()));
    each(texts, (name, attribute) => define(kind.prototype, name, function () { return this.getAttribute(attribute) || ""; }, function (value) { this.setAttribute(attribute, value); }));
    each(bools, (name, attribute) => define(kind.prototype, name, function () { return this.hasAttribute(attribute); }, function (on) { this.toggleAttribute(attribute, !!on); }));
    each(numbers, (name, attribute) => define(kind.prototype, name, function () { return parseInt(this.getAttribute(attribute)) || 0; }, function (value) { this.setAttribute(attribute, value); }));
    each(addresses, (name, attribute) => define(kind.prototype, name, function () {
      const value = this.getAttribute(attribute);
      if (value === null) return "";
      try { return new URL(value, document.baseURI).href; } catch (_) { return value; }
    }, function (value) { this.setAttribute(attribute, value); }));
  };
  reflect(HTMLElement, "title lang dir accessKey role nonce", "hidden inert autofocus draggable");
  const classes = {};
  const html = (names, body = class extends HTMLElement {}) => { for (const name of names.split(" ")) classes[name] = body; return body; };

  const linked = (kind) => {
    for (const name of ["protocol", "host", "hostname", "port", "pathname", "search", "hash", "origin"]) {
      define(kind.prototype, name, function () { try { return new URL(this.href)[name]; } catch (_) { return ""; } }, function (value) { try { const url = new URL(this.href); url[name] = value; this.href = url.href; } catch (_) {} });
    }
    give(kind.prototype, { toString() { return this.href; } });
  };
  class HTMLAnchorElement extends HTMLElement { get text() { return this.textContent; } set text(text) { this.textContent = text; } get relList() { return new DOMTokenList(this, "rel"); } }
  reflect(HTMLAnchorElement, "target rel type download hreflang name", "", "", "href");
  linked(HTMLAnchorElement);
  html("a area", HTMLAnchorElement);
  class HTMLImageElement extends HTMLElement {
    get complete() { return ask("picture", part(this)) !== undefined; }
    get naturalWidth() { const size = ask("picture", part(this)); return size ? size[0] : 0; }
    get naturalHeight() { const size = ask("picture", part(this)); return size ? size[1] : 0; }
    get currentSrc() { return this.src; }
    decode() { return Promise.resolve(); }
  }
  reflect(HTMLImageElement, "alt srcset sizes loading decoding crossOrigin name useMap", "isMap", "width height", "src");
  html("img", HTMLImageElement);
  class HTMLScriptElement extends HTMLElement { get text() { return this.textContent; } set text(text) { this.textContent = text; } static supports(kind) { return kind === "classic"; } }
  reflect(HTMLScriptElement, "type charset crossOrigin integrity", "async defer noModule", "", "src");
  html("script", HTMLScriptElement);
  class HTMLLinkElement extends HTMLElement { get relList() { return new DOMTokenList(this, "rel"); } get sheet() { return null; } }
  reflect(HTMLLinkElement, "rel type media as crossOrigin integrity", "disabled", "", "href");
  html("link", HTMLLinkElement);
  class HTMLStyleElement extends HTMLElement { get sheet() { return null; } }
  reflect(HTMLStyleElement, "type media");
  html("style", HTMLStyleElement);
  const MetaElement = html("meta"); reflect(MetaElement, "name content httpEquiv charset");
  const BodyElement = class HTMLBodyElement extends HTMLElement {};
  const HTMLBodyElement = html("body", BodyElement);
  class HTMLTemplateElement extends HTMLElement {
    get content() {
      let content = contents.get(this);
      if (!content) { contents.set(this, content = document.createDocumentFragment()); while (this.firstChild) content.appendChild(this.firstChild); }
      return content;
    }
  }
  const contents = new WeakMap();
  html("template", HTMLTemplateElement);
  class HTMLCanvasElement extends HTMLElement { getContext() { return null; } }
  reflect(HTMLCanvasElement, "", "", "width height");
  html("canvas", HTMLCanvasElement);
  class HTMLIFrameElement extends HTMLElement { get contentWindow() { return null; } get contentDocument() { return null; } }
  reflect(HTMLIFrameElement, "name allow width height sandbox loading srcdoc", "allowFullscreen", "", "src");
  html("iframe frame", HTMLIFrameElement);
  class HTMLMediaElement extends HTMLElement {
    canPlayType() { return ""; }
    load() {}
    play() { return Promise.reject(new DOMException("WolfBrowser plays no sound or film in a page", "NotSupportedError")); }
    pause() {}
    get paused() { return true; }
  }
  reflect(HTMLMediaElement, "preload", "autoplay loop muted controls", "", "src");
  html("audio video", HTMLMediaElement);
  class HTMLDetailsElement extends HTMLElement {}
  reflect(HTMLDetailsElement, "", "open");
  html("details", HTMLDetailsElement);
  class HTMLDialogElement extends HTMLElement {
    returnValue = "";
    show() { this.open = true; }
    showModal() { this.open = true; }
    close(value) { if (value !== undefined) this.returnValue = String(value); if (this.open) { this.open = false; this.dispatchEvent(new Event("close")); } }
  }
  reflect(HTMLDialogElement, "", "open");
  html("dialog", HTMLDialogElement);
  const TableElement = class HTMLTableElement extends HTMLElement {
    get rows() { return this.querySelectorAll("tr"); }
    get tBodies() { return this.querySelectorAll("tbody"); }
    insertRow(at = -1) { const row = document.createElement("tr"), rows = this.rows, home = rows.length ? rows.at(-1).parentNode : this.querySelector("tbody") || this.appendChild(document.createElement("tbody")); if (at < 0 || at >= rows.length) home.append(row); else rows[at].before(row); return row; }
    deleteRow(at) { const row = this.rows.at(at); if (row) row.remove(); }
  };
  html("table tbody thead tfoot", TableElement);
  class HTMLTableRowElement extends HTMLElement {
    get cells() { return this.querySelectorAll("td, th"); }
    get rowIndex() { const table = this.closest("table"); return table ? table.rows.indexOf(this) : -1; }
    insertCell(at = -1) { const cell = document.createElement("td"), cells = this.cells; if (at < 0 || at >= cells.length) this.append(cell); else cells[at].before(cell); return cell; }
    deleteCell(at) { const cell = this.cells.at(at); if (cell) cell.remove(); }
  }
  html("tr", HTMLTableRowElement);
  const CellElement = html("td th"); reflect(CellElement, "", "", "colSpan rowSpan");

  // Fields and forms: what the person wrote is what `value` says.
  const labels = { get form() { return wrap(ask("form", part(this))); }, get labels() { return this.id ? document.querySelectorAll("label[for=" + quoted(this.id) + "]") : new NodeList(); } };
  const checking = {
    checkValidity() { return ask("valid", part(this)) !== false; }, reportValidity() { return this.checkValidity(); }, setCustomValidity(text) { ask("wrongField", part(this), String(text)); },
    get willValidate() { return true; }, get validity() { const valid = this.checkValidity(); return { valid, valueMissing: !valid }; }, get validationMessage() { return ask("wrongField", part(this)) || ""; },
  };
  const fielded = (kind) => { give(kind.prototype, labels); give(kind.prototype, checking); return kind; };
  const writing = {
    get value() { return ask("value", part(this)); }, set value(value) { ask("setValue", part(this), value === null || value === undefined ? "" : String(value)); },
    get defaultValue() { return this.tagName === "TEXTAREA" ? this.textContent : this.getAttribute("value") || ""; }, set defaultValue(value) { if (this.tagName === "TEXTAREA") this.textContent = value; else this.setAttribute("value", value); },
    select() { this.focus(); }, setSelectionRange() {}, get selectionStart() { return this.value.length; }, set selectionStart(_) {}, get selectionEnd() { return this.value.length; }, set selectionEnd(_) {},
  };
  const HTMLInputElement = fielded(class HTMLInputElement extends HTMLElement {
    get type() { return (this.getAttribute("type") || "text").toLowerCase(); }
    set type(value) { this.setAttribute("type", value); }
    get checked() { return ask("checked", part(this)); }
    set checked(on) { ask("setChecked", part(this), !!on); }
    get valueAsNumber() { return this.value === "" ? NaN : Number(this.value); }
    set valueAsNumber(value) { this.value = String(value); }
    get files() { return []; }
    get list() { return document.getElementById(this.getAttribute("list")); }
  });
  give(HTMLInputElement.prototype, writing);
  reflect(HTMLInputElement, "name placeholder pattern min max step accept autocomplete alt inputMode", "disabled required readOnly multiple indeterminate", "maxLength minLength size width height", "src formAction");
  define(HTMLInputElement.prototype, "defaultChecked", function () { return this.hasAttribute("checked"); }, function (on) { this.toggleAttribute("checked", !!on); });
  html("input", HTMLInputElement);
  const HTMLTextAreaElement = fielded(class HTMLTextAreaElement extends HTMLElement { get type() { return "textarea"; } get textLength() { return this.value.length; } });
  give(HTMLTextAreaElement.prototype, writing);
  reflect(HTMLTextAreaElement, "name placeholder autocomplete wrap", "disabled required readOnly", "rows cols maxLength minLength");
  html("textarea", HTMLTextAreaElement);
  const HTMLButtonElement = fielded(class HTMLButtonElement extends HTMLElement { get type() { return (this.getAttribute("type") || "submit").toLowerCase(); } set type(value) { this.setAttribute("type", value); } });
  reflect(HTMLButtonElement, "name value", "disabled", "", "formAction");
  html("button", HTMLButtonElement);
  const HTMLSelectElement = fielded(class HTMLSelectElement extends HTMLElement {
    get type() { return this.multiple ? "select-multiple" : "select-one"; }
    get options() { return this.querySelectorAll("option"); }
    get length() { return this.options.length; }
    get selectedIndex() { return this.options.length ? ask("chosen", part(this)) : -1; }
    set selectedIndex(at) { ask("choose", part(this), Number(at)); }
    get selectedOptions() { const one = this.options[this.selectedIndex]; return new NodeList(one ? [one] : []); }
    get value() { const one = this.options[this.selectedIndex]; return one ? one.value : ""; }
    set value(value) { ask("choose", part(this), this.options.findIndex((one) => one.value === String(value))); }
    add(one, before) { this.insertBefore(one, typeof before === "number" ? this.options[before] || null : before || null); }
    item(at) { return this.options[at] || null; }
  });
  reflect(HTMLSelectElement, "name autocomplete", "disabled required multiple", "size");
  html("select", HTMLSelectElement);
  class HTMLOptionElement extends HTMLElement {
    get value() { const value = this.getAttribute("value"); return value === null ? this.text : value; }
    set value(value) { this.setAttribute("value", value); }
    get text() { return this.textContent.replace(/\s+/g, " ").trim(); }
    set text(text) { this.textContent = text; }
    get label() { return this.getAttribute("label") || this.text; }
    get index() { const list = this.closest("select"); return list ? list.options.indexOf(this) : 0; }
    get selected() { const list = this.closest("select"); return list ? list.selectedIndex === this.index : this.hasAttribute("selected"); }
    set selected(on) { const list = this.closest("select"); if (list && on) list.selectedIndex = this.index; else if (!list) this.toggleAttribute("selected", !!on); }
  }
  reflect(HTMLOptionElement, "", "disabled defaultSelected");
  html("option", HTMLOptionElement);
  const LabelElement = html("label"); reflect(LabelElement, "htmlFor");
  define(LabelElement.prototype, "control", function () { return this.htmlFor ? document.getElementById(this.htmlFor) : this.querySelector("input, select, textarea, button"); });
  class HTMLFormElement extends HTMLElement {
    get elements() { return document.querySelectorAll("input, select, textarea, button").filter((one) => one.form === this).reduce((all, one) => { all.push(one); for (const name of [one.name, one.id]) if (name && !(name in all)) all[name] = one; return all; }, new NodeList()); }
    get length() { return this.elements.length; }
    submit() { ask("submit", part(this), -1); }
    requestSubmit(by) { if (this.noValidate || this.checkValidity()) sent(this, by || null); }
    reset() { if (this.dispatchEvent(new Event("reset", { bubbles: true, cancelable: true }))) ask("reset", part(this)); }
    checkValidity() { return this.elements.every((one) => one.checkValidity()); }
    reportValidity() { return this.checkValidity(); }
  }
  reflect(HTMLFormElement, "name method enctype target autocomplete acceptCharset", "noValidate", "", "action");
  html("form", HTMLFormElement);
  // What frameworks look for by name alone.
  const plain = { div: "HTMLDivElement", span: "HTMLSpanElement", p: "HTMLParagraphElement", ul: "HTMLUListElement", li: "HTMLLIElement", h1: "HTMLHeadingElement", html: "HTMLHtmlElement", head: "HTMLHeadElement", svg: "SVGElement", pre: "HTMLPreElement" };
  for (const name of Object.keys(plain)) window[plain[name]] = html(name === "h1" ? "h1 h2 h3 h4 h5 h6" : name);

  // Elements a page makes up.
  const defined = new Map();
  let pending = null;
  const guarded = (f) => { try { f(); } catch (error) { own.failed(error); } };
  const upgrade = (element, one) => {
    if (element instanceof one.kind) return;
    pending = element;
    let made;
    try { made = new one.kind(); } catch (error) { own.failed(error); } finally { pending = null; }
    if (!made) return;
    for (const name of one.watches) { const value = made.getAttribute(name); if (value !== null && typeof made.attributeChangedCallback === "function") guarded(() => made.attributeChangedCallback(name, null, value)); }
    if (made.isConnected && typeof made.connectedCallback === "function") guarded(() => made.connectedCallback());
  };
  const upgraded = (from) => { if (defined.size && from.nodeType !== 3 && from.nodeType !== 8) for (const at of ask("own", part(from))) { const one = wrap(at), kind = defined.get(one.localName); if (kind) upgrade(one, kind); } };
  // Parts that are in the page now, and those that are no longer.
  const came = (parts) => {
    if (!defined.size) return;
    for (const one of parts) {
      if (one.nodeType === 3 || one.nodeType === 8 || !one.isConnected) continue;
      for (const at of ask("own", part(one))) {
        const inner = wrap(at), kind = defined.get(inner.localName);
        if (!kind) continue;
        if (!(inner instanceof kind.kind)) upgrade(inner, kind); else if (typeof inner.connectedCallback === "function") guarded(() => inner.connectedCallback());
      }
    }
  };
  const gone = (parts) => {
    if (!defined.size) return;
    for (const from of parts) for (const at of ask("own", from)) { const inner = node(at); if (inner && defined.has(inner.localName) && typeof inner.disconnectedCallback === "function") guarded(() => inner.disconnectedCallback()); }
  };
  const whenDefined = new Map();
  const customElements = {
    define(name, kind) {
      if (!/^[a-z][^A-Z\s]*-[^A-Z\s]*$/.test(name)) refuse("SyntaxError", "'" + name + "' is no name for an element");
      if (defined.has(name)) refuse("NotSupportedError", "'" + name + "' is there already");
      const one = { kind, watches: new Set(kind.observedAttributes || []) };
      defined.set(name, one);
      for (const at of ask("named", 0, name)) upgrade(wrap(at), one);
      const waits = whenDefined.get(name);
      if (waits) waits.resolve(kind);
    },
    get(name) { const one = defined.get(name); return one && one.kind; },
    whenDefined(name) {
      if (defined.has(name)) return Promise.resolve(defined.get(name).kind);
      if (!whenDefined.has(name)) whenDefined.set(name, Promise.withResolvers());
      return whenDefined.get(name).promise;
    },
    upgrade: upgraded,
  };
  const HTMLUnknownElement = class HTMLUnknownElement extends HTMLElement {};
  const classOf = (name) => {
    if (name === undefined) return Text;
    if (name === "#comment") return Comment;
    if (name === "#fragment") return DocumentFragment;
    return Object.hasOwn(classes, name) ? classes[name] : name.includes("-") || ask("known", name) ? HTMLElement : HTMLUnknownElement;
  };

  // The document.

  class Document extends Node {
    get nodeType() { return 9; }
    get nodeName() { return "#document"; }
    get nodeValue() { return null; }
    get textContent() { return null; }
    get parentNode() { return null; }
    get childNodes() { return new NodeList([this.documentElement]); }
    get firstChild() { return this.documentElement; }
    get lastChild() { return this.documentElement; }
    get nextSibling() { return null; }
    get previousSibling() { return null; }
    get isConnected() { return true; }
    get ownerDocument() { return null; }
    getRootNode() { return this; }
    contains(other) { return other === this || (other instanceof Node && other.isConnected); }
    get children() { return this.childNodes; }
    get firstElementChild() { return this.documentElement; }
    get documentElement() { return wrap(0); }
    get scrollingElement() { return wrap(0); }
    get head() { return wrap(ask("named", 0, "head")[0]); }
    get body() { return wrap(ask("named", 0, "body")[0]); }
    get title() { return ask("title"); }
    set title(text) { let title = this.querySelector("title"); if (!title) { title = this.createElement("title"); (this.head || this.documentElement).appendChild(title); } title.textContent = text; }
    get doctype() { return null; }
    get URL() { return location.href; }
    get documentURI() { return location.href; }
    get baseURI() { return ask("base"); }
    get domain() { return location.hostname; }
    get referrer() { return ""; }
    get location() { return location; }
    set location(to) { location.href = to; }
    get defaultView() { return window; }
    get characterSet() { return "UTF-8"; }
    get charset() { return "UTF-8"; }
    get contentType() { return "text/html"; }
    get compatMode() { return "CSS1Compat"; }
    get readyState() { return state; }
    get hidden() { return ask("hidden"); }
    get visibilityState() { return this.hidden ? "hidden" : "visible"; }
    get currentScript() { return running; }
    get activeElement() { return wrap(ask("focused")) || this.body; }
    get cookie() { return ask("cookies"); }
    set cookie(text) { ask("setCookie", String(text)); }
    get forms() { return this.getElementsByTagName("form"); }
    get images() { return this.getElementsByTagName("img"); }
    get links() { return this.querySelectorAll("a[href], area[href]"); }
    get scripts() { return this.getElementsByTagName("script"); }
    get styleSheets() { return []; }
    get fonts() { return { ready: Promise.resolve(), load: () => Promise.resolve([]), check: () => true, addEventListener() {} }; }
    get implementation() { return { hasFeature: () => true }; }
    hasFocus() { return !this.hidden; }
    createElement(name) {
      name = String(name).toLowerCase();
      if (!/^[a-z][^\s/>]*$/.test(name)) refuse("InvalidCharacterError", "'" + name + "' is no name for an element");
      const kind = defined.get(name);
      return kind ? new kind.kind() : wrap(some(ask("newElement", name)));
    }
    createElementNS(_, name) { return this.createElement(name); }
    createTextNode(text) { return new Text(text); }
    createComment(text) { const made = wrap(some(ask("newElement", "#comment"))); ask("write", part(made), String(text)); return made; }
    createDocumentFragment() { return new DocumentFragment(); }
    createEvent(kind) { const name = { mouseevents: "MouseEvent", customevent: "CustomEvent", keyboardevent: "KeyboardEvent", uievents: "UIEvent" }[kind.toLowerCase()]; return name ? new kindOf[name]("") : new Event(""); }
    createTreeWalker(root, shown = 0xffffffff, filter = null) {
      const wanted = (one) => { if (!(shown & (1 << (one.nodeType - 1)))) return 3; if (!filter) return 1; return typeof filter === "function" ? filter(one) : filter.acceptNode(one); };
      const after = (at, goes) => { if (goes && at.firstChild) return at.firstChild; while (at && at !== root) { if (at.nextSibling) return at.nextSibling; at = at.parentNode; } return null; };
      return { root, currentNode: root, nextNode() { let goes = true; for (let at = after(this.currentNode, true); at; at = after(at, goes)) { const is = wanted(at); if (is === 1) return (this.currentNode = at); goes = is !== 2; } return null; } };
    }
    importNode(one, deep) { return one.cloneNode(deep); }
    adoptNode(one) { one.remove(); return one; }
    getElementById(name) { return wrap(ask("byId", String(name))); }
    getElementsByName(name) { return this.querySelectorAll("[name=" + quoted(name) + "]"); }
    getElementsByTagName(name) { return String(name).toLowerCase() === "html" ? this.childNodes : finding.getElementsByTagName.call(this.documentElement, name); }
    getElementsByClassName(names) { return finding.getElementsByClassName.call(this.documentElement, names); }
    querySelector(text) { return wrap(selected(-1, text, true)[0]); }
    querySelectorAll(text) { return all(selected(-1, text, false)); }
    elementFromPoint(x, y) { return wrap(ask("at", x + window.scrollX, y + window.scrollY)); }
    write(...texts) { if (!running) return console.warn("document.write is only for scripts of the page as it loads"); const read = wrap(some(ask("read", texts.join(""), true))); 
      for (const one of [...read.childNodes]) {
        const from = written || running;
        // What is seen does not belong in the head.
        if (from.parentNode === document.head && !(one instanceof HTMLElement ? /^(BASE|LINK|META|TITLE|STYLE|SCRIPT|NOSCRIPT|TEMPLATE)$/.test(one.tagName) : one.nodeType === 8 || !one.data.trim())) document.body.prepend(one);
        else from.after(one);
        written = one;
      }
    }
    writeln(...texts) { this.write(...texts, "\n"); }
    open() { return this; }
    close() {}
    execCommand() { return false; }
    getSelection() { return window.getSelection(); }
    appendChild() { refuse("HierarchyRequestError", "the page has its one element"); }
    insertBefore() { refuse("HierarchyRequestError", "the page has its one element"); }
    removeChild() { refuse("NotFoundError", "the page keeps its one element"); }
  }
  handlers(Document.prototype, handled);
  let state = "loading", running = null, written = null;
  // It is no part by a number.
  const document = Object.create(Document.prototype);

  // Addresses.

  const PORTS = { "http:": "80", "https:": "443", "ftp:": "21", "ws:": "80", "wss:": "443" };
  const escapes = (text, more) => text.replace(/[^\x21-\x7e]|["<>`{}]/g, (c) => encodeURIComponent(c)).replace(more, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase());
  const hexed = (text) => encodeURIComponent(text).replace(/[!'()~]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase()).replace(/%20/g, "+");
  const read = (text) => { try { return decodeURIComponent(text.replace(/\+/g, " ")); } catch (_) { return text; } };
  class URLSearchParams {
    #all = []; #told;
    constructor(from = "", told) {
      this.#told = told;
      if (typeof from === "string" || from instanceof String) this.#read(String(from));
      else if (from instanceof FormData || typeof from[Symbol.iterator] === "function") this.#all = [...from].map(([name, value]) => [String(name), String(value)]);
      else this.#all = Object.entries(from).map(([name, value]) => [name, String(value)]);
    }
    #read(text) { this.#all = text.replace(/^\?/, "").split("&").filter((one) => one).map((one) => { const at = one.indexOf("="); return at < 0 ? [read(one), ""] : [read(one.slice(0, at)), read(one.slice(at + 1))]; }); }
    #tell() { if (this.#told) this.#told(this.toString()); }
    get size() { return this.#all.length; }
    append(name, value) { this.#all.push([String(name), String(value)]); this.#tell(); }
    delete(name) { this.#all = this.#all.filter(([one]) => one !== String(name)); this.#tell(); }
    get(name) { const found = this.#all.find(([one]) => one === String(name)); return found ? found[1] : null; }
    getAll(name) { return this.#all.filter(([one]) => one === String(name)).map(([, value]) => value); }
    has(name) { return this.#all.some(([one]) => one === String(name)); }
    set(name, value) { const at = this.#all.findIndex(([one]) => one === String(name)); if (at < 0) return this.append(name, value); this.#all[at][1] = String(value); this.#all = this.#all.filter(([one], place) => place <= at || one !== String(name)); this.#tell(); }
    sort() { this.#all.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)); this.#tell(); }
    forEach(f, self) { for (const [name, value] of this.#all) f.call(self, value, name, this); }
    keys() { return this.#all.map(([name]) => name).values(); }
    values() { return this.#all.map(([, value]) => value).values(); }
    entries() { return this.#all.map((one) => [...one]).values(); }
    [Symbol.iterator]() { return this.entries(); }
    toString() { return this.#all.map(([name, value]) => hexed(name) + "=" + hexed(value)).join("&"); }
  }
  class URL {
    #parts; #search;
    constructor(text, base) {
      const parts = URL.#parse(String(text).trim().replace(/[\t\n\r]/g, ""), base === undefined ? undefined : new URL(base).#parts);
      if (!parts) throw new TypeError("'" + text + "' is no address");
      this.#parts = parts;
    }
    static #parse(text, base) {
      let [, protocol, , host, path, search = "", hash = ""] = /^([a-zA-Z][a-zA-Z0-9+.-]*:)?(\/\/([^\/?#\\]*))?([^?#]*)(\?[^#]*)?(#[\s\S]*)?$/.exec(text);
      let user = "";
      protocol = protocol && protocol.toLowerCase();
      if (protocol && !(protocol in PORTS)) return { protocol, user, host: host || "", port: "", path: (host === undefined ? "" : "") + escapes(path, /[#?]/g), search, hash, opaque: host === undefined };
      if (protocol && host === undefined) { if (base && base.protocol === protocol && !path.startsWith("/")) protocol = undefined; else { const more = /^[\/\\]*([^\/\\]*)([\s\S]*)$/.exec(path); host = more[1]; path = more[2]; } }
      if (!protocol) {
        if (!base) return null;
        protocol = base.protocol;
        if (host === undefined) {
          if (base.opaque) return hash && !path && !search ? { ...base, hash: escapes(hash, /`/g) } : null;
          ({ user, host } = base);
          if (base.port) host += ":" + base.port;
          if (!path) { path = base.path; if (!search) search = base.search; } else if (!/^[\/\\]/.test(path)) path = base.path.replace(/[^\/]*$/, "") + path;
        }
      }
      const at = host.lastIndexOf("@");
      if (at >= 0) { user = host.slice(0, at); host = host.slice(at + 1); }
      const told = /^(\[[0-9a-fA-F:.]+\]|[^:\[\]\s<>^|%]*)(?::(\d*))?$/.exec(host);
      if (!told || !told[1]) return null;
      let port = told[2] || "";
      if (port) { if (Number(port) > 65535) return null; port = String(Number(port)); }
      if (port === PORTS[protocol]) port = "";
      host = told[1].toLowerCase();
      if (/[^\x21-\x7e]/.test(host)) return null;
      const parts = [];
      const pieces = path.replace(/\\/g, "/").split("/").slice(/^[\/\\]/.test(path) ? 1 : 0);
      pieces.forEach((piece, place) => {
        const small = piece.toLowerCase().replace(/%2e/g, "."), last = place === pieces.length - 1;
        if (small === "..") { parts.pop(); if (last) parts.push(""); } else if (small === ".") { if (last) parts.push(""); } else parts.push(piece);
      });
      return { protocol, user, host, port, path: "/" + escapes(parts.join("/"), /[?#]/g), search: search === "?" ? "" : escapes(search, /['#]/g), hash: hash === "#" ? "" : escapes(hash, /`/g) };
    }
    get href() { const { protocol, user, host, port, path, search, hash, opaque } = this.#parts; return protocol + (opaque ? "" : "//") + (user ? user + "@" : "") + host + (port ? ":" + port : "") + path + search + hash; }
    set href(text) { const parts = URL.#parse(String(text)); if (!parts) throw new TypeError("'" + text + "' is no address"); this.#parts = parts; this.#search = undefined; }
    #change(more) { const parts = URL.#parse(new URL(this.href).#with(more)); if (parts) { this.#parts = parts; this.#search = undefined; } }
    #with(more) { Object.assign(this.#parts, more); return this.href; }
    get origin() { return this.protocol in PORTS ? this.protocol + "//" + this.host : "null"; }
    get protocol() { return this.#parts.protocol; }
    set protocol(value) { this.#change({ protocol: String(value).replace(/:.*$/, "") + ":" }); }
    get host() { return this.#parts.host + (this.port ? ":" + this.port : ""); }
    set host(value) { const [host, port = ""] = String(value).split(":"); this.#change({ host, port }); }
    get hostname() { return this.#parts.host; }
    set hostname(host) { this.#change({ host: String(host) }); }
    get port() { return this.#parts.port; }
    set port(port) { this.#change({ port: String(port) }); }
    get pathname() { return this.#parts.path; }
    set pathname(path) { path = String(path).replace(/[?#]/g, encodeURIComponent); this.#change({ path: path.startsWith("/") ? path : "/" + path }); }
    get search() { return this.#parts.search; }
    set search(search) { search = String(search).replace(/#/g, "%23"); this.#change({ search: !search || search.startsWith("?") ? search : "?" + search }); }
    get hash() { return this.#parts.hash; }
    set hash(hash) { hash = String(hash); this.#change({ hash: !hash || hash.startsWith("#") ? hash : "#" + hash }); }
    get username() { return this.#parts.user.split(":")[0]; }
    get password() { return this.#parts.user.split(":").slice(1).join(":"); }
    get searchParams() { if (!this.#search) this.#search = new URLSearchParams(this.search, (text) => { this.#parts.search = text ? "?" + text : ""; }); return this.#search; }
    toString() { return this.href; }
    toJSON() { return this.href; }
    static canParse(text, base) { try { new URL(text, base); return true; } catch (_) { return false; } }
    static parse(text, base) { try { return new URL(text, base); } catch (_) { return null; } }
    static createObjectURL() { refuse("NotSupportedError", "WolfBrowser has no addresses of its own for parts of a script"); }
    static revokeObjectURL() {}
  }

  const goes = (to, replaces) => ask("go", new URL(to, document.baseURI).href, replaces);
  const location = {
    get href() { return ask("address"); }, set href(to) { goes(to, false); },
    assign(to) { goes(to, false); }, replace(to) { goes(to, true); }, reload() { ask("reload"); }, toString() { return this.href; },
    get origin() { return new URL(this.href).origin; },
    get ancestorOrigins() { return []; },
  };
  for (const name of ["protocol", "host", "hostname", "port", "pathname", "search", "hash"]) define(location, name, () => new URL(location.href)[name], (value) => { const url = new URL(location.href); url[name] = value; goes(url.href, false); });
  // The places this page was at, its own and those in it, and which it is at.
  const past = [{ address: location.href, kept: null }];
  let at_past = 0;
  const come = (address, kept) => { past.length = at_past + 1; past.push({ address, kept }); if (past.length > 32) past.shift(); at_past = past.length - 1; };
  const history = {
    get length() { return past.length; }, get state() { return past[at_past].kept; }, scrollRestoration: "auto",
    pushState(what, _, to) { moved(what, to, true); }, replaceState(what, _, to) { moved(what, to, false); },
    back() { ask("history", -1); }, forward() { ask("history", 1); }, go(by) { if (by) ask("history", Math.sign(by)); else ask("reload"); },
  };
  const moved = (what, to, comes) => {
    const kept = structuredClone(what);
    let address = location.href;
    if (to !== undefined && to !== null) {
      const url = new URL(to, document.baseURI);
      if (url.origin !== location.origin) refuse("SecurityError", "another site's address cannot be shown");
      address = url.href;
    }
    ask("rename", address, comes);
    if (comes) come(address, kept); else past[at_past] = { address, kept };
  };

  // What a site keeps, as long as the window is open; one tab's own, as long as it is.
  const storage = (kind) => {
    const own = {
      getItem: (key) => { const value = ask("kept", kind, String(key)); return value === undefined ? null : value; },
      setItem: (key, value) => { if (!ask("keep", kind, String(key), String(value))) refuse("QuotaExceededError", "the site keeps too much"); },
      removeItem: (key) => { ask("keep", kind, String(key)); }, clear: () => { ask("keep", kind); }, key: (at) => { const key = ask("keptKeys", kind)[at]; return key === undefined ? null : key; },
    };
    return new Proxy({}, {
      get: (_, key) => (typeof key === "symbol" || key in own ? own[key] : key === "length" ? ask("keptKeys", kind).length : ask("kept", kind, key)), set: (_, key, value) => { own.setItem(key, value); return true; },
      has: (_, key) => key in own || (typeof key === "string" && ask("kept", kind, key) !== undefined), deleteProperty: (_, key) => { own.removeItem(key); return true; },
      ownKeys: (all) => { const keys = ask("keptKeys", kind); for (const key of keys) all[key] = true; return keys; },
    });
  };

  // Time.

  const timers = new Map();
  let nextTimer = 1, frames = [];
  const later = (f, wait, every, given) => {
    if (typeof f !== "function") { console.warn("a timer needs a function, not text"); return 0; }
    if (timers.size > 5000) refuse("QuotaExceededError", "too many timers");
    wait = Math.max(Number(wait) || 0, every ? 10 : 0);
    timers.set(nextTimer, { f, due: Date.now() + wait, every: every ? wait : -1, given });
    return nextTimer++;
  };
  const started = Date.now();
  const performance = { now: () => Date.now() - started, timeOrigin: started, mark() {}, measure() {}, getEntriesByType: () => [], getEntriesByName: () => [], clearMarks() {}, clearMeasures() {}, timing: { navigationStart: started } };

  // The console tells the program's own.
  const lines = (kind) => (...what) => { ask("console", kind, what.map((one) => (typeof one === "string" ? one : described(one))).join(" ")); };
  const counts = new Map();
  const console = {
    log: lines("log"), info: lines("info"), warn: lines("warning"), error: lines("error"), debug() {}, trace() {}, table: lines("log"), dir: lines("log"), group: lines("log"), groupCollapsed: lines("log"), groupEnd() {}, time() {}, timeEnd() {}, timeLog() {}, clear() {},
    assert(is, ...what) { if (!is) lines("error")("assertion failed:", ...what); }, count(name = "default") { counts.set(name, (counts.get(name) || 0) + 1); console.log(name + ": " + counts.get(name)); },
  };

  // Asking servers.

  class AbortSignal extends EventTarget {
    aborted = false; reason = undefined;
    throwIfAborted() { if (this.aborted) throw this.reason; }
    static abort(reason) { const one = new AbortController(); one.abort(reason); return one.signal; }
    static timeout(wait) { const one = new AbortController(); later(() => one.abort(new DOMException("it took too long", "TimeoutError")), wait, false, []); return one.signal; }
  }
  handlers(AbortSignal.prototype, ["abort"]);
  class AbortController {
    signal = new AbortSignal();
    abort(reason = new DOMException("it was given up", "AbortError")) { if (!this.signal.aborted) { this.signal.aborted = true; this.signal.reason = reason; send(new Event("abort"), this.signal); } }
  }
  class Headers {
    #all = new Map();
    constructor(from) { if (from) for (const [name, value] of typeof from[Symbol.iterator] === "function" ? from : Object.entries(from)) this.append(name, value); }
    append(name, value) { name = String(name).toLowerCase(); this.#all.set(name, this.#all.has(name) ? this.#all.get(name) + ", " + value : String(value)); }
    set(name, value) { this.#all.set(String(name).toLowerCase(), String(value)); }
    get(name) { const value = this.#all.get(String(name).toLowerCase()); return value === undefined ? null : value; }
    has(name) { return this.#all.has(String(name).toLowerCase()); }
    delete(name) { this.#all.delete(String(name).toLowerCase()); }
    forEach(f, self) { this.#all.forEach((value, name) => f.call(self, value, name, this)); }
    keys() { return this.#all.keys(); } values() { return this.#all.values(); } entries() { return this.#all.entries(); } [Symbol.iterator]() { return this.#all.entries(); }
  }
  class FormData {
    #all = [];
    constructor(form) { if (form) for (const [name, value] of ask("fields", part(form))) this.append(name, value); }
    append(name, value) { this.#all.push([String(name), String(value)]); }
    set(name, value) { this.delete(name); this.append(name, value); }
    get(name) { const found = this.#all.find(([one]) => one === name); return found ? found[1] : null; }
    getAll(name) { return this.#all.filter(([one]) => one === name).map(([, value]) => value); }
    has(name) { return this.#all.some(([one]) => one === name); }
    delete(name) { this.#all = this.#all.filter(([one]) => one !== name); }
    forEach(f, self) { for (const [name, value] of this.#all) f.call(self, value, name, this); }
    keys() { return this.#all.map(([name]) => name).values(); } values() { return this.#all.map(([, value]) => value).values(); } entries() { return this.#all.map((one) => [...one]).values(); } [Symbol.iterator]() { return this.entries(); }
  }
  class Response {
    #text; bodyUsed = false; type = "basic"; redirected = false;
    constructor(text = "", { status = 200, statusText = "", headers, url = "" } = {}) { this.#text = text === null ? "" : String(text); Object.assign(this, { status, statusText, url, ok: status >= 200 && status < 300, headers: new Headers(headers) }); }
    async text() { if (this.bodyUsed) throw new TypeError("the answer was read already"); this.bodyUsed = true; return this.#text; }
    async json() { return JSON.parse(await this.text()); }
    async formData() { const form = new FormData(); for (const [name, value] of new URLSearchParams(await this.text())) form.append(name, value); return form; }
    async arrayBuffer() { throw new DOMException("WolfBrowser gives scripts no bytes", "NotSupportedError"); }
    async blob() { return this.arrayBuffer(); }
    clone() { return new Response(this.#text, this); }
    static json(value, more) { return new Response(JSON.stringify(value), more); }
    static error() { return new Response("", { status: 0 }); }
  }
  class Request {
    constructor(to, more = {}) {
      const from = to instanceof Request ? to : {};
      this.url = to instanceof Request ? to.url : new URL(to, document.baseURI).href;
      this.method = String(more.method || from.method || "GET").toUpperCase();
      this.headers = new Headers(more.headers || from.headers);
      this.body = more.body === undefined ? from.body : more.body;
      this.signal = more.signal || from.signal;
      this.credentials = more.credentials || from.credentials || "same-origin";
      this.mode = more.mode || from.mode || "cors";
    }
  }
  const asked = new Map();
  let nextAsked = 1;
  const fetch = (to, more) => new Promise((yes, no) => {
    const request = new Request(to, more);
    const { signal, method, headers } = request;
    if (signal && signal.aborted) return no(signal.reason);
    let body = request.body;
    if (body !== undefined && body !== null) {
      if (method === "GET" || method === "HEAD") throw new TypeError(method + " sends nothing along");
      if (body instanceof URLSearchParams || body instanceof FormData) { if (!headers.has("content-type")) headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8"); body = new URLSearchParams(body).toString(); } else if (!headers.has("content-type")) headers.set("content-type", "text/plain;charset=UTF-8");
      body = String(body);
    }
    const number = nextAsked++;
    const why = ask("fetch", number, request.url, method, [...headers], body, request.credentials !== "omit");
    if (why) return no(new TypeError(why));
    asked.set(number, { yes, no });
    if (signal) signal.addEventListener("abort", () => { if (asked.delete(number)) no(signal.reason); });
  });

  class XMLHttpRequest extends EventTarget {
    readyState = 0; status = 0; statusText = ""; responseText = ""; responseURL = ""; responseType = ""; timeout = 0; withCredentials = false; #to; #how; #headers; #got = new Headers(); #stop; upload = new EventTarget();
    open(how, to, later = true) { if (later === false) refuse("NotSupportedError", "WolfBrowser does not wait for a server"); this.#how = how; this.#to = to; this.#headers = new Headers(); this.#turn(1); }
    setRequestHeader(name, value) { this.#headers.append(name, value); }
    getResponseHeader(name) { return this.#got.get(name); }
    getAllResponseHeaders() { return [...this.#got].map(([name, value]) => name + ": " + value + "\r\n").join(""); }
    overrideMimeType() {}
    #turn(state) { this.readyState = state; send(new Event("readystatechange"), this); }
    #end(kind) { for (const type of [kind, "loadend"]) send(new kindOf.ProgressEvent(type, { loaded: this.responseText.length, total: this.responseText.length }), this); }
    send(body) {
      const stop = this.#stop = new AbortController();
      if (this.timeout) later(() => { if (this.readyState < 4) { this.#stop = null; stop.abort(); this.#turn(4); this.#end("timeout"); } }, this.timeout, false, []);
      send(new kindOf.ProgressEvent("loadstart"), this);
      fetch(this.#to, { method: this.#how, headers: this.#headers, body: this.#how.toUpperCase() === "GET" ? undefined : body, signal: stop.signal, credentials: this.withCredentials ? "include" : "same-origin" }).then(async (answer) => {
        const text = await answer.text();
        if (this.#stop !== stop) return;
        this.status = answer.status; this.responseURL = answer.url; this.#got = answer.headers;
        this.#turn(2); this.responseText = text; this.#turn(3); this.#turn(4); this.#end("load");
      }, () => { if (this.#stop === stop) { this.#turn(4); this.#end("error"); } });
    }
    abort() { const stop = this.#stop; this.#stop = null; if (stop && this.readyState > 0 && this.readyState < 4) { stop.abort(); this.readyState = 0; this.#end("abort"); } }
    get response() { if (this.responseType === "json") { try { return JSON.parse(this.responseText); } catch (_) { return null; } } return this.responseText; }
    get responseXML() { return null; }
  }
  handlers(XMLHttpRequest.prototype, ["readystatechange", "load", "loadstart", "loadend", "error", "abort", "timeout", "progress"]);
  ["UNSENT", "OPENED", "HEADERS_RECEIVED", "LOADING", "DONE"].forEach((name, at) => { XMLHttpRequest[name] = XMLHttpRequest.prototype[name] = at; });

  // Watching the page.

  class MutationObserver {
    #f; #on = []; #kept = []; #waits = false;
    constructor(f) { this.#f = f; }
    observe(target, how = {}) { this.#on = this.#on.filter((one) => one.target !== target); this.#on.push({ target, how }); if (!observers.includes(this)) observers.push(this); }
    disconnect() { this.#on = []; this.#kept = []; observers = observers.filter((one) => one !== this); }
    takeRecords() { const kept = this.#kept; this.#kept = []; return kept; }
    told(record) {
      const wants = this.#on.some(({ target, how }) => {
        if (record.type === "childList" ? !how.childList : record.type === "attributes" ? !(how.attributes || how.attributeFilter || how.attributeOldValue) || (how.attributeFilter && !how.attributeFilter.includes(record.attributeName)) : !how.characterData) return false;
        return record.target === target || (how.subtree && target.contains(record.target));
      });
      if (!wants) return;
      this.#kept.push(record);
      if (!this.#waits) { this.#waits = true; queueMicrotask(() => { this.#waits = false; const kept = this.takeRecords(); if (kept.length) guarded(() => this.#f.call(this, kept, this)); }); }
    }
  }
  // Everything counts as seen: a page that waits to be looked at would stay empty.
  class IntersectionObserver {
    #f; #on = new Set();
    constructor(f, { root = null, rootMargin = "0px", threshold = 0 } = {}) { this.#f = f; Object.assign(this, { root, rootMargin, thresholds: [].concat(threshold) }); }
    observe(target) { this.#on.add(target); later(() => { if (this.#on.has(target)) { const rect = target.getBoundingClientRect(); this.#f([{ target, isIntersecting: true, intersectionRatio: 1, boundingClientRect: rect, intersectionRect: rect, rootBounds: null, time: performance.now() }], this); } }, 0, false, []); }
    unobserve(target) { this.#on.delete(target); }
    disconnect() { this.#on.clear(); }
    takeRecords() { return []; }
  }
  const sizes = new Set();
  class ResizeObserver {
    #f; #on = new Map();
    constructor(f) { this.#f = f; }
    observe(target) { this.#on.set(target, null); sizes.add(this); later(() => this.look(), 0, false, []); }
    unobserve(target) { this.#on.delete(target); }
    disconnect() { this.#on.clear(); sizes.delete(this); }
    look() {
      const changed = [];
      for (const [target, had] of this.#on) { const rect = target.getBoundingClientRect(), size = rect.width + "x" + rect.height; if (size !== had) { this.#on.set(target, size); const box = [{ inlineSize: rect.width, blockSize: rect.height }]; changed.push({ target, contentRect: new DOMRect(0, 0, rect.width, rect.height), borderBoxSize: box, contentBoxSize: box }); } }
      if (changed.length) guarded(() => this.#f(changed, this));
    }
  }

  const asked_media = new Set();
  const matchMedia = (text) => { const list = Object.assign(new EventTarget(), { media: text, matches: ask("media", String(text)), addListener(f) { this.addEventListener("change", f); }, removeListener(f) { this.removeEventListener("change", f); }, onchange: null }); asked_media.add(list); return list; };

  const BASE64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const pointed = (to) => (typeof to[0] === "object" && to[0] !== null ? [to[0].left === undefined ? window.scrollX : to[0].left, to[0].top === undefined ? window.scrollY : to[0].top] : [to[0], to[1]]);
  const channel = class MessageChannel { constructor() { const [a, b] = [new EventTarget(), new EventTarget()]; for (const [one, other] of [[a, b], [b, a]]) { handlers(one, ["message"]); give(one, { postMessage(data) { data = structuredClone(data); later(() => send(new kindOf.MessageEvent("message", { data }), other), 0, false, []); }, start() {}, close() {} }); } this.port1 = a; this.port2 = b; } };

  for (const [name, get] of Object.entries({
    innerWidth: () => ask("window")[0], innerHeight: () => ask("window")[1], outerWidth: () => ask("window")[0], outerHeight: () => ask("window")[1], devicePixelRatio: () => ask("window")[2],
    scrollX: () => ask("window")[3], scrollY: () => ask("window")[4], pageXOffset: () => ask("window")[3], pageYOffset: () => ask("window")[4],
  })) define(window, name, get, function (value) { Object.defineProperty(window, name, { value, writable: true, configurable: true, enumerable: true }); });
  define(window, "location", () => location, (to) => { location.href = to; });
  give(window, eventful);
  handlers(window, handled);
  give(window, {
    addEventListener: eventful.addEventListener, self: window, window, top: window, parent: window, frames: window, frameElement: null, opener: null, closed: false, name: "", length: 0, document, history, console, performance, customElements, fetch, matchMedia, isSecureContext: ask("secure"), origin: location.origin,
    localStorage: storage("site"), sessionStorage: storage("tab"),
    navigator: { userAgent: "WolfOS WolfBrowser", appName: "WolfBrowser", appVersion: "1.0", appCodeName: "WolfBrowser", product: "WolfBrowser", platform: "WolfOS", vendor: "", language: ask("language"), languages: [ask("language")], onLine: true, cookieEnabled: true, doNotTrack: "1", hardwareConcurrency: 1, maxTouchPoints: 0, webdriver: false, plugins: [], mimeTypes: [], javaEnabled: () => false, sendBeacon(to, body) { fetch(to, { method: "POST", body: body === undefined ? "" : body }).catch(() => {}); return true; } },
    get screen() { const [width, height] = ask("window"); return { width, height, availWidth: width, availHeight: height, colorDepth: 24, pixelDepth: 24, orientation: { type: "landscape-primary", angle: 0 } }; },
    setTimeout(f, wait, ...given) { return later(f, wait, false, given); }, setInterval(f, wait, ...given) { return later(f, wait, true, given); }, clearTimeout(number) { timers.delete(number); }, clearInterval(number) { timers.delete(number); },
    requestAnimationFrame(f) { frames.push([nextTimer, f]); return nextTimer++; }, cancelAnimationFrame(number) { frames = frames.filter(([one]) => one !== number); },
    requestIdleCallback(f) { return later(() => f({ didTimeout: false, timeRemaining: () => 10 }), 1, false, []); }, cancelIdleCallback(number) { timers.delete(number); },
    scrollTo(...to) { const [x, y] = pointed(to); ask("scroll", Number(x) || 0, Number(y) || 0); }, scroll(...to) { window.scrollTo(...to); }, scrollBy(...by) { const [x, y] = pointed(by); ask("scroll", window.scrollX + (Number(x) || 0), window.scrollY + (Number(y) || 0)); },
    getComputedStyle(element) { const all = new Map(ask("style", part(element))); return new Proxy({ getPropertyValue: (name) => all.get(name) || element.style.getPropertyValue(name), setProperty() {} }, { get: (own, key) => (typeof key === "symbol" || key in own ? own[key] : own.getPropertyValue(kebab(key))) }); },
    getSelection() { return { rangeCount: 0, isCollapsed: true, toString: () => "", removeAllRanges() {}, addRange() {}, anchorNode: null, focusNode: null }; },
    alert(text = "") { ask("alert", String(text)); }, confirm(text = "") { ask("alert", String(text)); return false; }, prompt(text = "") { ask("alert", String(text)); return null; }, print() {}, close() {}, focus() {}, blur() {}, stop() {},
    open(to = "about:blank") { ask("open", new URL(to, document.baseURI).href); return null; },
    postMessage(data) { data = structuredClone(data); later(() => send(new kindOf.MessageEvent("message", { data, origin: location.origin, source: window }), window), 0, false, []); },
    btoa(text) {
      text = String(text);
      let made = "";
      for (let at = 0; at < text.length; at += 3) {
        const [a, b, c] = [text.charCodeAt(at), text.charCodeAt(at + 1), text.charCodeAt(at + 2)];
        if (a > 255 || b > 255 || c > 255) refuse("InvalidCharacterError", "only letters up to 255");
        made += BASE64[a >> 2] + BASE64[((a & 3) << 4) | (b >> 4)] + (at + 1 < text.length ? BASE64[((b & 15) << 2) | (c >> 6)] : "=") + (at + 2 < text.length ? BASE64[c & 63] : "=");
      }
      return made;
    },
    atob(text) {
      text = String(text).replace(/[\s]|=+$/g, "");
      let made = "", bits = 0, count = 0;
      if (text.length % 4 === 1) refuse("InvalidCharacterError", "this is no base64");
      for (const c of text) { const value = BASE64.indexOf(c); if (value < 0) refuse("InvalidCharacterError", "this is no base64"); bits = ((bits << 6) | value) & 0xffffff; count += 6; if (count >= 8) { count -= 8; made += String.fromCharCode((bits >> count) & 255); } }
      return made;
    },
    crypto: { randomUUID() { const hex = ask("random"); return hex.slice(0, 8) + "-" + hex.slice(8, 12) + "-4" + hex.slice(13, 16) + "-" + "89ab"[parseInt(hex[16], 16) & 3] + hex.slice(17, 20) + "-" + hex.slice(20, 32); } },
    CSS: { supports: () => false, escape: (text) => String(text).replace(/[^\w-\u0080-\uffff]/g, "\\$&") },
    Image: function Image(width, height) { const image = document.createElement("img"); if (width !== undefined) image.width = width; if (height !== undefined) image.height = height; return image; },
    Option: function Option(text = "", value, chosen) { const option = document.createElement("option"); option.text = text; if (value !== undefined) option.value = value; if (chosen) option.setAttribute("selected", ""); return option; },
    NodeFilter: { FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xffffffff, SHOW_ELEMENT: 1, SHOW_TEXT: 4, SHOW_COMMENT: 128 },
    DOMException, Event, EventTarget, Node, NodeList, HTMLCollection: NodeList, CharacterData, Text, Comment, DocumentFragment, Element, HTMLElement, HTMLUnknownElement, Document, HTMLDocument: Document, DOMTokenList, DOMRect, HTMLAnchorElement, HTMLImageElement, HTMLScriptElement, HTMLLinkElement, HTMLStyleElement,
    HTMLMetaElement: MetaElement, HTMLBodyElement, HTMLTemplateElement, HTMLCanvasElement, HTMLIFrameElement, HTMLMediaElement, HTMLVideoElement: HTMLMediaElement, HTMLAudioElement: HTMLMediaElement, HTMLDetailsElement, HTMLDialogElement, HTMLTableElement: TableElement, HTMLTableRowElement, HTMLTableCellElement: CellElement, HTMLInputElement,
    HTMLTextAreaElement, HTMLButtonElement, HTMLSelectElement, HTMLOptionElement, HTMLLabelElement: LabelElement, HTMLFormElement, URL, URLSearchParams, AbortController, AbortSignal, Headers, Request, Response, FormData, XMLHttpRequest, MutationObserver, IntersectionObserver, ResizeObserver, MessageChannel: channel,
  });
  give(window, kindOf);
  for (const name of Object.keys(classes)) tagged(classes[name], Object.getOwnPropertyNames(window).find((one) => window[one] === classes[name]) || "HTMLElement");

  // What the browser says happened.

  own.failed = (error) => {
    const message = error instanceof Error ? error.name + ": " + error.message : String(error);
    if (send(new kindOf.ErrorEvent("error", { message, error, cancelable: true }), window)) ask("console", "error", described(error));
  };
  own.unheard = (promise, reason) => { if (send(new kindOf.PromiseRejectionEvent("unhandledrejection", { promise, reason, cancelable: true }), window)) ask("console", "error", "nobody caught " + described(reason)); };

  const sent = (form, by) => { if (send(new kindOf.SubmitEvent("submit", { bubbles: true, cancelable: true, submitter: by }), form)) ask("submit", part(form), by ? part(by) : -1); };
  // A click by a script or the person, and what it does unless a script says no.
  const clicked = (target, more) => {
    const field = target.closest("a[href], button, input, summary, label, select, textarea");
    const turns = field instanceof HTMLInputElement && (field.type === "checkbox" || field.type === "radio") && !field.disabled;
    const before = turns && field.type === "radio" ? document.querySelectorAll("input").find((one) => one.type === "radio" && one.name === field.name && one.form === field.form && one.checked) : null, had = turns && field.checked;
    // A box is on already when it is told.
    if (turns) field.checked = field.type === "radio" || !had;
    const goes_on = send(new kindOf.PointerEvent("click", { bubbles: true, cancelable: true, detail: 1, view: window, ...more }), target);
    if (!goes_on) { if (turns) { field.checked = had; if (before) before.checked = true; } return false; }
    if (turns) { if (field.checked !== had) { for (const type of ["input", "change"]) send(new Event(type, { bubbles: true }), field); } return false; }
    if (!field || field.disabled) return true;
    if (field instanceof LabelElement) { const control = field.control; if (control && control !== target && !control.contains(target)) { control.focus(); if (!(control instanceof HTMLTextAreaElement || control instanceof HTMLSelectElement)) clicked(control, {}); } return false; }
    if ((field instanceof HTMLButtonElement || field instanceof HTMLInputElement) && field.form) {
      if (field.type === "submit" || field.type === "image") { field.form.requestSubmit(field); return false; }
      if (field.type === "reset") { field.form.reset(); return false; }
    }
    ask("press", part(field));
    return false;
  };
  const wake = () => {
    const now = Date.now();
    // Those that are due now, not what they begin.
    for (const [number, timer] of [...timers].filter(([, timer]) => timer.due <= now).sort(([, a], [, b]) => a.due - b.due)) {
      if (!timers.has(number)) continue;
      if (timer.every < 0) timers.delete(number); else timer.due = now + timer.every;
      own.guard(timer.f, timer.given);
    }
    const now_frames = frames;
    frames = [];
    for (const [, f] of now_frames) own.guard(f, [performance.now()]);
  };
  own.guard = (f, given) => { try { f(...given); } catch (error) { own.failed(error); } };
  const next = () => { let due = frames.length ? Date.now() + 16 : Infinity; for (const [, timer] of timers) due = Math.min(due, timer.due); return due === Infinity ? -1 : Math.max(0, due - Date.now()); };

  return (what, ...given) => {
    switch (what) {
      case "begin": for (const at of ask("own", 0)) for (const [name, value] of ask("attributes", at)) if (name.startsWith("on")) attributed(wrap(at), name, value); return;
      case "running": running = given[0] === undefined ? null : wrap(given[0]); written = null; return;
      case "state": state = given[0]; send(new Event("readystatechange"), document); if (state === "interactive") send(new Event("DOMContentLoaded", { bubbles: true }), document); else if (state === "complete") { send(new Event("load"), window); send(new kindOf.UIEvent("pageshow"), window); } return;
      case "wake": wake(); return;
      case "next": return next();
      case "click": { const target = wrap(given[0]); const more = given[1] ? { clientX: given[1][0], clientY: given[1][1], ctrlKey: given[1][2], shiftKey: given[1][3] } : {}; return clicked(target, more); }
      case "mouse": { const target = wrap(given[1]) || document.documentElement; const [x, y, button, buttons] = given[2]; const kind = given[0].startsWith("pointer") ? "PointerEvent" : "MouseEvent"; return send(new kindOf[kind](given[0], { bubbles: !given[0].endsWith("enter") && !given[0].endsWith("leave"), cancelable: true, clientX: x, clientY: y, button, buttons, view: window }), target); }
      case "key": { const target = wrap(given[1]) || document.body || document.documentElement; const [key, code, number, ctrlKey, shiftKey, altKey, repeat] = given[2]; return send(new kindOf.KeyboardEvent(given[0], { bubbles: true, cancelable: true, key, code, keyCode: number, which: number, ctrlKey, shiftKey, altKey, repeat, view: window }), target); }
      case "event": { const target = given[1] === "window" ? window : given[1] === "document" ? document : wrap(given[1]); if (!target) return true; const bubbles = !["focus", "blur", "load", "error", "scroll", "resize"].includes(given[0]); const name = given[0] === "input" ? "InputEvent" : /^(focus|blur)/.test(given[0]) ? "FocusEvent" : "UIEvent"; const event = new kindOf[name](given[0], { bubbles, cancelable: given[0] === "beforeinput" }); if (given[0] === "resize") { for (const one of sizes) one.look(); for (const list of asked_media) { const is = ask("media", list.media); if (is !== list.matches) { list.matches = is; const event = Object.assign(new Event("change"), { matches: is, media: list.media }); send(event, list); if (list.onchange) list.onchange(event); } } } return send(event, target); }
      case "submit": { const form = wrap(given[0]); if (form.noValidate || form.checkValidity()) sent(form, wrap(given[1])); return; }
      case "answer": { const [number, why, status, url, headers, text] = given; const one = asked.get(number); if (!one) return; asked.delete(number); if (why) one.no(new TypeError(why)); else { const answer = new Response(text, { status, url, headers }); one.yes(answer); } return; }
      case "failed": own.failed(given[0]); return;
      case "travel": {
        const to = past[at_past + given[0]], from = location.href;
        if (!to) return;
        at_past += given[0];
        ask("went", to.address);
        send(new kindOf.PopStateEvent("popstate", { state: to.kept }), window);
        if (to.address !== from && to.address.split("#")[0] === from.split("#")[0]) send(new kindOf.HashChangeEvent("hashchange", { oldURL: from, newURL: to.address }), window);
        return to.address;
      }
      case "hash": come(given[1], null); send(new kindOf.HashChangeEvent("hashchange", { oldURL: given[0], newURL: given[1] }), window); return;
    }
  };
})
