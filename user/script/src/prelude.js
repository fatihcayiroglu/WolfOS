(function (own) {
  "use strict";
  const { give, job, resume, replace, isRegular, less, wrong, tell } = own;
  const needs = (f) => { if (typeof f !== "function") wrong(typeof f + " is not a function"); };

  give(Array.prototype, {
    forEach(f, self) {
      needs(f);
      for (let i = 0; i < this.length; i++) if (i in this) f.call(self, this[i], i, this);
    },
    map(f, self) {
      needs(f);
      const all = [];
      all.length = this.length;
      for (let i = 0; i < this.length; i++) if (i in this) all[i] = f.call(self, this[i], i, this);
      return all;
    },
    filter(f, self) {
      needs(f);
      const all = [];
      for (let i = 0; i < this.length; i++) {
        if (i in this) {
          const value = this[i];
          if (f.call(self, value, i, this)) all.push(value);
        }
      }
      return all;
    },
    some(f, self) {
      needs(f);
      for (let i = 0; i < this.length; i++) if (i in this && f.call(self, this[i], i, this)) return true;
      return false;
    },
    every(f, self) {
      needs(f);
      for (let i = 0; i < this.length; i++) if (i in this && !f.call(self, this[i], i, this)) return false;
      return true;
    },
    find(f, self) {
      needs(f);
      for (let i = 0; i < this.length; i++) { const value = this[i]; if (f.call(self, value, i, this)) return value; }
    },
    findIndex(f, self) {
      needs(f);
      for (let i = 0; i < this.length; i++) if (f.call(self, this[i], i, this)) return i;
      return -1;
    },
    findLast(f, self) {
      needs(f);
      for (let i = this.length - 1; i >= 0; i--) { const value = this[i]; if (f.call(self, value, i, this)) return value; }
    },
    findLastIndex(f, self) {
      needs(f);
      for (let i = this.length - 1; i >= 0; i--) if (f.call(self, this[i], i, this)) return i;
      return -1;
    },
    reduce(f, ...first) {
      needs(f);
      let i = 0, all = first[0];
      if (!first.length) {
        while (i < this.length && !(i in this)) i++;
        if (i >= this.length) wrong("reduce of an empty list without a first value");
        all = this[i++];
      }
      for (; i < this.length; i++) if (i in this) all = f(all, this[i], i, this);
      return all;
    },
    reduceRight(f, ...first) {
      needs(f);
      let i = this.length - 1, all = first[0];
      if (!first.length) {
        while (i >= 0 && !(i in this)) i--;
        if (i < 0) wrong("reduce of an empty list without a first value");
        all = this[i--];
      }
      for (; i >= 0; i--) if (i in this) all = f(all, this[i], i, this);
      return all;
    },
    flatMap(f, self) {
      needs(f);
      const all = [];
      for (let i = 0; i < this.length; i++) {
        if (!(i in this)) continue;
        const value = f.call(self, this[i], i, this);
        if (Array.isArray(value)) all.push(...value); else all.push(value);
      }
      return all;
    },
    sort(by) {
      if (by !== undefined) needs(by);
      // What is not there goes last, and what has nothing in it behind that.
      const length = this.length, gone = [];
      let from = [];
      for (let i = 0; i < length; i++) if (i in this) { if (this[i] === undefined) gone.push(undefined); else from.push(this[i]); }
      if (!by && from.some((one) => typeof one === "object")) {
        const texts = new Map(from.map((one) => [one, String(one)]));
        by = (a, b) => (less(texts.get(a), texts.get(b)) ? -1 : 1);
      }
      const count = from.length;
      let to = new Array(count);
      for (let size = 1; size < count; size *= 2) {
        for (let start = 0; start < count; start += 2 * size) {
          const middle = Math.min(start + size, count), end = Math.min(start + 2 * size, count);
          let a = start, b = middle;
          for (let at = start; at < end; at++) {
            if (a < middle && (b >= end || (by ? !(by(from[a], from[b]) > 0) : less(from[a], from[b])))) to[at] = from[a++];
            else to[at] = from[b++];
          }
        }
        [from, to] = [to, from];
      }
      let at = 0;
      for (const value of from) this[at++] = value;
      for (const value of gone) this[at++] = value;
      while (at < length) delete this[at++];
      return this;
    },
    toSorted(by) { return Array.prototype.slice.call(this).sort(by); },
  });

  give(Array, {
    from(all, f, self) {
      if (all === undefined || all === null) wrong("nothing is no list");
      if (f !== undefined) needs(f);
      const list = this === Array || typeof this !== "function" ? [] : new this();
      let at = 0;
      if (typeof all[Symbol.iterator] === "function") {
        for (const value of all) { list[at] = f ? f.call(self, value, at) : value; at++; }
      } else {
        const length = Math.max(0, Math.trunc(Number(all.length)) || 0);
        for (; at < length; at++) list[at] = f ? f.call(self, all[at], at) : all[at];
      }
      list.length = at;
      return list;
    },
  });

  const replaced = (text, pattern, by, all) => {
    if (text === undefined || text === null) wrong("nothing is no text");
    text = String(text);
    const found = replace(text, pattern, by, all);
    if (typeof by !== "function") return found;
    let made = "", last = 0;
    for (const [from, to, given] of found) {
      made += text.slice(last, from) + by.apply(undefined, given);
      last = to;
    }
    return made + text.slice(last);
  };
  give(String.prototype, {
    replace(pattern, by) { return replaced(this, pattern, by, false); },
    replaceAll(pattern, by) { return replaced(this, pattern, by, true); },
  });

  const forEach = {
    forEach(f, self) {
      needs(f);
      for (const [key, value] of this.entries()) f.call(self, value, key, this);
    },
  };
  give(Map.prototype, forEach);
  give(Set.prototype, forEach);
  give(Map, { groupBy(all, by) { return grouped(all, by, new Map()); } });
  give(Set.prototype, {
    union(other) { return new Set([...this, ...other.keys()]); },
    intersection(other) { return new Set([...this].filter((one) => other.has(one))); },
    difference(other) { return new Set([...this].filter((one) => !other.has(one))); },
    symmetricDifference(other) { return new Set([...[...this].filter((one) => !other.has(one)), ...[...other.keys()].filter((one) => !this.has(one))]); },
    isSubsetOf(other) { return [...this].every((one) => other.has(one)); },
    isSupersetOf(other) { return [...other.keys()].every((one) => this.has(one)); },
    isDisjointFrom(other) { return ![...this].some((one) => other.has(one)); },
  });
  const grouped = (all, by, map) => {
    needs(by);
    let at = 0;
    for (const value of all) {
      const key = by(value, at++);
      if (map.has(key)) map.get(key).push(value); else map.set(key, [value]);
    }
    return map;
  };
  give(Object, {
    groupBy(all, by) {
      const made = Object.create(null);
      for (const [key, values] of grouped(all, (value, at) => { const key = by(value, at); return typeof key === "symbol" ? key : String(key); }, new Map())) made[key] = values;
      return made;
    },
  });

  // Promises.
  const lost = new Set();
  const isObject = (value) => (typeof value === "object" && value !== null) || typeof value === "function";

  class Promise {
    #state = 0;
    #value;
    #waiting = [];

    constructor(run) {
      needs(run);
      const [yes, no] = Promise.#ends(this);
      try { run(yes, no); } catch (error) { no(error); }
    }

    static #ends(promise) {
      let done = false;
      return [
        (value) => { if (!done) { done = true; promise.#resolve(value); } },
        (error) => { if (!done) { done = true; promise.#settle(2, error); } },
      ];
    }

    #resolve(value) {
      if (value === this) return this.#settle(2, new TypeError("a promise cannot wait for itself"));
      if (!isObject(value)) return this.#settle(1, value);
      let then;
      try { then = value.then; } catch (error) { return this.#settle(2, error); }
      if (typeof then !== "function") return this.#settle(1, value);
      const [yes, no] = Promise.#ends(this);
      job(() => { try { then.call(value, yes, no); } catch (error) { no(error); } });
    }

    #settle(state, value) {
      this.#state = state;
      this.#value = value;
      const waiting = this.#waiting;
      this.#waiting = undefined;
      if (state === 2 && !waiting.length) lost.add(this);
      for (const one of waiting) job(one);
    }

    then(yes, no) {
      let made, ends;
      const kind = this.constructor;
      if (kind === Promise || typeof kind !== "function") {
        made = new Promise(() => {});
        ends = Promise.#ends(made);
      } else made = new kind((a, b) => { ends = [a, b]; });
      const on = () => {
        const f = this.#state === 1 ? yes : no;
        if (typeof f !== "function") return ends[this.#state - 1](this.#value);
        let value;
        try { value = f(this.#value); } catch (error) { return ends[1](error); }
        ends[0](value);
      };
      if (this.#state) { lost.delete(this); job(on); } else this.#waiting.push(on);
      return made;
    }
    catch(no) { return this.then(undefined, no); }
    finally(f) {
      if (typeof f !== "function") return this.then(f, f);
      return this.then((value) => Promise.resolve(f()).then(() => value), (error) => Promise.resolve(f()).then(() => { throw error; }));
    }

    static lost() {
      if (!lost.size) return;
      const all = [...lost];
      lost.clear();
      for (const one of all) if (typeof own.unheard === "function") own.unheard(one, one.#value); else tell("unheard", one.#value);
    }

    static resolve(value) { return value instanceof Promise && value.constructor === this ? value : new this((yes) => yes(value)); }
    static reject(error) { return new this((_, no) => no(error)); }
    static withResolvers() {
      const made = {};
      made.promise = new this((yes, no) => { made.resolve = yes; made.reject = no; });
      return made;
    }
    static try(f, ...given) { return new this((yes) => yes(f(...given))); }
    static all(all) {
      return new this((yes, no) => {
        const values = [];
        let left = 1, at = 0;
        for (const one of all) {
          const place = at++;
          left++;
          this.resolve(one).then((value) => { values[place] = value; if (!--left) yes(values); }, no);
        }
        if (!--left) yes(values);
      });
    }
    static allSettled(all) {
      return this.all(Array.from(all, (one) => this.resolve(one).then((value) => ({ status: "fulfilled", value }), (reason) => ({ status: "rejected", reason }))));
    }
    static race(all) { return new this((yes, no) => { for (const one of all) this.resolve(one).then(yes, no); }); }
    static any(all) {
      return new this((yes, no) => {
        const errors = [];
        let left = 1, at = 0;
        const over = () => { if (!--left) no(new AggregateError(errors, "all promises failed")); };
        for (const one of all) {
          const place = at++;
          left++;
          this.resolve(one).then(yes, (error) => { errors[place] = error; over(); });
        }
        over();
      });
    }
  }
  const told = Promise.lost;
  delete Promise.lost;
  Object.defineProperty(Promise.prototype, Symbol.toStringTag, { value: "Promise", configurable: true });

  class AggregateError extends Error {
    constructor(errors, message, more) {
      super(message, more);
      Object.defineProperty(this, "errors", { value: [...errors], writable: true, configurable: true });
    }
  }
  Object.defineProperty(AggregateError.prototype, "name", { value: "AggregateError", writable: true, configurable: true });

  // Async functions: at each `await` they are left, and gone on with later.
  const asks = (value) => (value instanceof Promise ? value : Promise.resolve(value));
  const run = (generator) => new Promise((yes, no) => {
    const on = (throws, value) => {
      let way;
      try { [way, value] = resume(generator, throws, value); } catch (error) { return no(error); }
      if (way === 1) yes(value); else asks(value).then((value) => on(false, value), (error) => on(true, error));
    };
    on(false);
  });

  const flowing = Object.create(null);
  give(flowing, { [Symbol.asyncIterator]() { return this; } });
  const flow = (generator) => {
    const asked = [];
    let busy = false, over = false;
    const next = () => {
      if (busy || !asked.length) return;
      const [how, value, yes, no] = asked[0];
      busy = true;
      const done = (end, value) => { busy = false; asked.shift(); end(value); next(); };
      if (over || how === 2) {
        over = true;
        if (how === 1) done(no, value); else if (how === 0) done(yes, { value: undefined, done: true });
        else asks(value).then((value) => done(yes, { value, done: true }), (error) => done(no, error));
        return;
      }
      const on = (throws, value) => {
        let way;
        try { [way, value] = resume(generator, throws, value); } catch (error) { over = true; return done(no, error); }
        if (way === 2) return asks(value).then((value) => on(false, value), (error) => on(true, error));
        if (way === 1) { over = true; return done(yes, { value, done: true }); }
        asks(value).then((value) => done(yes, { value, done: false }), (error) => on(true, error));
      };
      on(how === 1, value);
    };
    const ask = (how, value) => new Promise((yes, no) => { asked.push([how, value, yes, no]); next(); });
    const made = Object.create(flowing);
    give(made, { next(value) { return ask(0, value); }, throw(error) { return ask(1, error); }, return(value) { return ask(2, value); } });
    return made;
  };
  const waiting = (all) => {
    const each = all[Symbol.iterator]();
    return {
      next() { const { value, done } = each.next(); return asks(value).then((value) => ({ value, done })); },
      return() { if (each.return) each.return(); return asks({ done: true }); },
    };
  };
  own.hooks(run, flow, told, waiting);

  const cloned = (value, known) => {
    if (typeof value === "function" || typeof value === "symbol") wrong("this cannot be cloned");
    if (typeof value !== "object" || value === null) return value;
    if (known.has(value)) return known.get(value);
    let made;
    if (value instanceof Date) made = new Date(value.getTime());
    else if (isRegular(value)) made = new RegExp(value.source, value.flags);
    else if (value instanceof Map) { made = new Map(); known.set(value, made); for (const [key, one] of value) made.set(cloned(key, known), cloned(one, known)); return made; }
    else if (value instanceof Set) { made = new Set(); known.set(value, made); for (const one of value) made.add(cloned(one, known)); return made; }
    else if (value instanceof Error) made = new (globalThis[value.name] || Error)(value.message);
    else {
      made = Array.isArray(value) ? [] : {};
      known.set(value, made);
      for (const key of Object.keys(value)) made[key] = cloned(value[key], known);
      if (Array.isArray(value)) made.length = value.length;
    }
    known.set(value, made);
    return made;
  };

  give(globalThis, {
    Promise, AggregateError,
    queueMicrotask(f) { needs(f); job(f); },
    structuredClone(value) { return cloned(value, new Map()); },
  });
  return own;
})
