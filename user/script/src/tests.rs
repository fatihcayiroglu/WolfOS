//! Scripts, and what they are to come to.
use super::*;
use alloc::string::String;

fn engine() -> Engine {
    let mut engine = Engine::new(8 << 20);
    engine.fuel = 20_000_000;
    engine
}

/// What a script comes to, in words.
fn run(text: &str) -> String {
    let mut engine = engine();
    match engine.evaluate("test", text) {
        Ok(value) => engine.described(&value),
        Err(stop) => format!("! {}", engine.why(&stop).lines().next().unwrap_or("")),
    }
}

fn all(scripts: &[(&str, &str)]) {
    let wrong: Vec<String> = scripts.iter().filter_map(|(text, wanted)| {
        let is = run(text);
        (is != *wanted).then(|| format!("{text}\n  is     {is}\n  wanted {wanted}"))
    }).collect();
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn values_and_signs() {
    all(&[
        ("1 + 2 * 3", "7"), ("'a' + 1 + null", "a1null"), ("let a = 5; a++; a *= 2; a", "12"), ("0.1 + 0.2", "0.30000000000000004"), ("2 ** 3 ** 2", "512"), ("7 % -3", "1"), ("-7 % 3", "-1"), ("1 / 0", "Infinity"), ("5 / 2 | 0", "2"),
        ("-1 >>> 0", "4294967295"), ("1 << 31", "-2147483648"), ("~5", "-6"), ("'5' * '2'", "10"), ("'5' - 2", "3"), ("[] + {}", "[object Object]"), ("[1,2] + ''", "1,2"), ("null == undefined", "true"), ("null == 0", "false"),
        ("'1' == 1", "true"), ("NaN === NaN", "false"), ("typeof null", "object"), ("typeof undefined_thing", "undefined"), ("typeof (() => 1)", "function"), ("void 0", "undefined"), ("(1, 2)", "2"), ("null ?? 'x'", "x"), ("0 || 'x'", "x"),
        ("0 ?? 'x'", "0"), ("1 && 2", "2"), ("let u; u?.a.b.c", "undefined"), ("({a: {b: 1}}).a?.b", "1"), ("'b' in {b: 1}", "true"), ("'10' < '9'", "true"), ("10 < '9'", "false"), ("!'' + 1", "2"), ("+'0x1f'", "31"), ("+''", "0"),
        ("let x = null; x ??= 4; x ||= 5; x &&= 6; x", "6"), ("0x10 + 0b11 + 0o7 + 1_000", "1026"), ("'\\x41\\u0042\\u{1F600}'", "AB\u{1f600}"), ("`a${1 + 1}b${`c${3}`}`", "a2bc3"), ("var s = 'şğ'; s.length + s[1]", "2ğ"),
        ("a = 3; a + globalThis.a", "6"), ("1 < 2 < 3", "true"), ("new Date(5) - 2", "3"), ("[10, 9, 1].sort() + ''", "1,10,9"), ("var r; if (0) r = 1; else r = 2; r", "2"), ("-0 === 0", "true"), ("Object.is(-0, 0)", "false"),
    ]);
}

#[test]
fn statements() {
    all(&[
        ("let s = 0; for (let i = 0; i < 10; i++) { if (i == 3) continue; if (i == 6) break; s += i } s", "12"), ("let s = ''; for (const k in {a: 1, b: 2, 1: 3}) s += k; s", "1ab"), ("let s = 0; for (const v of [1, 2, 3]) s += v; s", "6"),
        ("let i = 0; do { i++ } while (i < 5); i", "5"), ("a: for (let i = 0; ; i++) { for (;;) { if (i > 3) break a; continue a } } 'done'", "done"), ("let r = ''; switch (3) { case 1: r += 'a'; break; case 3: r += 'c'; case 4: r += 'd'; break; default: r += 'e' } r", "cd"),
        ("let r = ''; switch (9) { case 1: r += 'a'; default: r += 'e'; case 2: r += 'f' } r", "ef"), ("let r; try { throw 5 } catch (e) { r = e + 1 } finally { r++ } r", "7"), ("(() => { try { return 1 } finally { return 2 } })()", "2"), ("(() => { for (const x of [1, 2]) { try { continue } finally { if (x == 2) return 'f' + x } } })()", "f2"),
        ("let l = []; (() => { try { try { throw 1 } finally { l.push('a') } } catch (e) { l.push(e) } })(); l + ''", "a,1"), ("var f = []; for (let i = 0; i < 3; i++) f.push(() => i); f.map(g => g()) + ''", "0,1,2"),
        ("var f = []; for (var i = 0; i < 3; i++) f.push(() => i); f.map(g => g()) + ''", "3,3,3"), ("const [a, , b = 7, ...c] = [1, 2, undefined, 4, 5]; `${a} ${b} ${c}`", "1 7 4,5"), ("const {a, b: {c = 3} = {}, ...d} = {a: 1, x: 5, y: 6}; `${a} ${c} ${Object.keys(d)}`", "1 3 x,y"),
        ("let a = 1, b = 2; [a, b] = [b, a]; a + '' + b", "21"), ("let o = {}; ({x: o.p, y: o['q']} = {x: 1, y: 2}); o.p + o.q", "3"), ("const f = ({a, b} = {a: 1, b: 2}, [c] = [3]) => a + b + c; f()", "6"), ("x1; let x1 = 1", "! ReferenceError: x1 is not there yet"),
        ("const c = 1; c = 2", "! TypeError: c is constant"), ("nothing", "! ReferenceError: nothing is not there"), ("null.x", "! TypeError: cannot read x of null"), ("({}).f()", "! TypeError: f is not a function"),
        ("hoisted(); function hoisted() { return 'h' }", "h"), ("typeof later; var later = 1", "undefined"), ("{ function inner() { return 3 } } inner()", "3"), ("var a = 1\nvar b = a\n++b\nb", "2"), ("(function () { return\n5 })()", "undefined"),
        ("let r; for (const [k, v] of Object.entries({a: 1})) r = k + v; r", "a1"), ("let s = 0; for (const x of new Set([1, 1, 2])) s += x; s", "3"), ("let n = 0; while (true) { if (++n > 4) break } n", "5"), ("for (var k of 'a\u{1f600}b') ; k", "b"),
    ]);
    assert!(run("let q = ; 1").starts_with("! SyntaxError"));
}

#[test]
fn functions_and_classes() {
    all(&[
        ("function f(a, b = a + 1, ...c) { return a + b + c.length } f(1) + f(1, 1, 1, 1)", "7"), ("(function () { return arguments.length + arguments[0] })(5, 6)", "7"), ("function f() { return this === globalThis } f()", "true"), ("'use strict'; function f() { return this } f()", "undefined"),
        ("const o = {n: 2, f() { return [1].map(() => this.n)[0] }}; o.f()", "2"), ("function f(n) { return n < 2 ? n : f(n - 1) + f(n - 2) } f(15)", "610"), ("Math.max.apply(null, [1, 5, 3]) + Math.max(...[1, 2], 9)", "14"), ("(function (a) { return this.x + a }).bind({x: 1}, 2)()", "3"),
        ("(function f(n) { return n ? f(n - 1) : 'deep' })(2000)", "deep"), ("(function f() { return f() })()", "! RangeError: too much recursion"), ("const c = (() => { let n = 0; return () => ++n })(); c(); c()", "2"), ("function F(x) { this.x = x } F.prototype.g = function () { return this.x }; new F(4).g()", "4"),
        ("class A { constructor(x) { this.x = x } get d() { return this.x * 2 } set d(v) { this.x = v } static s() { return 's' } m() { return 'A' + this.x } } class B extends A { constructor() { super(3) } m() { return super.m() + 'B' } } const b = new B; b.d = b.d + 1; b.m() + A.s() + B.s()", "A7Bss"),
        ("class A { #p = 1; q = this.#p + 1; static z = 5; #m() { return this.#p } n() { this.#p += 4; return this.#m() + this.q } has(o) { return #p in o } } const a = new A; a.n() + A.z + '' + a.has(a) + a.has({})", "12truefalse"), ("class A { static #c = 0; static n() { return ++A.#c } } A.n(); A.n()", "2"),
        ("class A { m() { return this.#x } #x = 'priv' } new A().m()", "priv"), ("class A {} A()", "! TypeError: class A needs new"), ("class A {} class B extends A {} new B instanceof A && B.name + new B().constructor.name", "BB"), ("(class { static { this.k = 2 } }).k", "2"),
        ("class E extends Error { constructor(m) { super(m); this.name = 'E' } } let r; try { throw new E('w') } catch (e) { r = `${e} ${e instanceof E} ${e instanceof Error} ${e.message}` } r", "E: w true true w"), ("class L extends Array { last() { return this.at(-1) } } const l = new L; l.push(1, 2); l.last() + l.length", "4"),
        ("const o = {a: 1, get b() { return this.a + 1 }, set b(v) { this.a = v }, ['c' + 1]: 3, 'd e': 4}; o.b = 5; o.b + o.c1 + o['d e']", "13"), ("const o = {__proto__: {z: 1}}; o.z + Object.keys(o).length", "1"), ("({...{a: 1}, b: 2, ...null, a: 3}).a", "3"),
        ("const f = x => ({x}); f(2).x", "2"), ("const f = function () {}; const {g} = {g: () => 1}; f.name + g.name", "fg"), ("function f(a, b) {} f.length + f.name", "2f"), ("(x => x).toString()", "x => x"), ("function T() { return new.target === T } T() + '' + (new T() instanceof T)", "falsetrue"),
        ("let t = (s, ...v) => s.join('|') + s.raw[0] + v; t`a\\n${1}b${2}`", "a\n|b|a\\n1,2"), ("var a = {f: null}; a.f?.()", "undefined"), ("const {length} = 'abc'; length", "3"), ("delete ({a: 1}).a", "true"),
    ]);
}

#[test]
fn lists() {
    all(&[
        ("[1, 2, 3].map(x => x * 2).filter(x => x > 2).reduce((a, b) => a + b)", "10"), ("[3, 1, 2].sort((a, b) => b - a) + ''", "3,2,1"), ("[1, [2, [3, [4]]]].flat(Infinity) + ''", "1,2,3,4"), ("const a = [1, 2, 3, 4]; a.splice(1, 2, 'x') + '|' + a", "2,3|1,x,4"),
        ("[1, 2, 3].slice(-2) + '|' + [1, 2, 3].slice(1, -1)", "2,3|2"), ("[1, 2, 3].indexOf(2) + [NaN].indexOf(NaN) + '' + [NaN].includes(NaN)", "0true"), ("Array.from({length: 3}, (_, i) => i * i) + ''", "0,1,4"), ("Array.from('abc').reverse().join('')", "cba"), ("[...'ab', ...[1]].length", "3"),
        ("[1, 2, 3].find(x => x > 1) + [1, 2, 3].findIndex(x => x > 5) + [5, 6].findLast(x => x)", "7"), ("[5, 1].concat(2, [3, [4]]).length", "5"), ("new Array(3).length + new Array(3, 4).length", "5"), ("const a = []; a[5] = 1; a.length + '' + (2 in a)", "6false"), ("const a = [1, 2, 3]; a.length = 1; a + ''", "1"),
        ("[,1].length + '' + [1,,2].map(x => 1).length", "23"), ("Array.isArray([]) && !Array.isArray({})", "true"), ("[1, 2].entries().next().value + ''", "0,1"), ("[3, 2, undefined, 1].sort() + ''", "1,2,3,"), ("[[1, 'b'], [0, 'a']].sort((x, y) => x[0] - y[0])[0][1]", "a"), ("['b', , 'a'].sort().length", "3"),
        ("[1, 2, 3].at(-1) + [1, 2].some(x => x > 1) + [1, 2].every(x => x > 1)", "4"), ("[1, 2, 3].fill(0, 1) + ''", "1,0,0"), ("[1, 2].flatMap(x => [x, x]) + ''", "1,1,2,2"), ("Array.prototype.slice.call({0: 'a', 1: 'b', length: 2}).join()", "a,b"), ("const a = [1]; a.push(...[2, 3]); a.unshift(0); a.shift() + a.pop() + a.length", "5"),
        ("[1, 2, 3].reduceRight((a, b) => a + '-' + b)", "3-2-1"), ("[].reduce((a, b) => a)", "! TypeError: reduce of an empty list without a first value"), ("[1, 2, 3].toSorted((a, b) => b - a).with(0, 9) + ''", "9,2,1"), ("Object.freeze([1]).push(2)", "! TypeError: the list cannot be changed"),
        ("const words = ['kedi', 'at', 'kuş']; words.sort((a, b) => a.length - b.length || a.localeCompare(b)) + ''", "at,kuş,kedi"),
    ]);
}

#[test]
fn texts() {
    all(&[
        ("'a-b-c'.split('-').join('+')", "a+b+c"), ("'abc'.split('') + ''", "a,b,c"), ("'aBc'.toUpperCase() + 'ĞÜ'.toLowerCase()", "ABCğü"), ("'ılık i'.toLocaleUpperCase('tr')", "ILIK İ"), ("'  x '.trim() + '|'", "x|"), ("'7'.padStart(3, '0') + 'a'.padEnd(3, 'xy')", "007axy"), ("'ab'.repeat(2)", "abab"),
        ("'hello'.replace('l', 'L') + 'hello'.replaceAll('l', 'L')", "heLloheLLo"), ("'a1b22'.replace(/\\d+/g, d => d * 2)", "a2b44"), ("'John Smith'.replace(/(\\w+)\\s(\\w+)/, '$2, $1')", "Smith, John"), ("'x'.replace('x', '$&$&$$')", "xx$"), ("'2026-12-30'.match(/(?<y>\\d+)-(\\d+)/).groups.y", "2026"),
        ("'a1b2'.match(/\\d/g) + ''", "1,2"), ("[...'a1b2'.matchAll(/([a-z])(\\d)/g)].map(m => m[2] + m.index) + ''", "10,22"), ("'abc'.match(/x/)", "null"), ("/b/.test('abc') + ' ' + 'abc'.search(/c/)", "true 2"), ("const r = /a/g; r.exec('aa'); r.lastIndex + '' + r.exec('aa').index", "11"), ("'a, b;c'.split(/[,;]\\s*/) + ''", "a,b,c"),
        ("'abc'.split(/(b)/) + ''", "a,b,c"), ("'abc'.split(/(?:)/) + ''", "a,b,c"), ("'abc'.slice(-2) + 'abc'.substring(2, 0) + 'abc'.substr(1, 1)", "bcabb"), ("'abc'.charCodeAt(1) + 'abc'.codePointAt(0) + String.fromCharCode(65)", "195A"), ("'abcabc'.lastIndexOf('b') + 'abc'.indexOf('z')", "3"),
        ("'ş'.localeCompare('s') + 'a'.localeCompare('b') + 'b'.localeCompare('a')", "1"), ("'abc'.at(-1) + 'abc'.charAt(9) + 'abc'[0]", "ca"), ("String(null) + String([1]) + String(Symbol('q'))", "null1Symbol(q)"), ("/[/]\\/x/.source + /a/gi.flags", "[/]\\/xgi"), ("'aaa'.lastIndexOf('a', 1)", "1"), ("'a\\nb'.replace(/^b/m, 'c').length", "3"),
        ("new RegExp('a+', 'g')[Symbol.toStringTag] + new RegExp('/').test('/')", "NaN"), ("'x'.normalize", "undefined"), ("encodeURIComponent('ş&/') + decodeURIComponent('%C5%9F')", "%C5%9F%26%2Fş"), ("'test'.replace(/t(?=e)/, () => 'b')", "best"), ("''.split(',').length + ''.split('').length", "1"),
    ]);
}

#[test]
fn numbers_and_dates() {
    all(&[
        ("(1234.5678).toFixed(2) + (0.000001234).toString() + (1e21)", "1234.570.0000012341e+21"), ("(255).toString(16) + (5).toString(2) + parseInt('ff', 16) + parseInt('12px') + parseFloat('3.5abc')", "ff101255123.5"), ("Number('') + Number('x') + ''", "NaN"),
        ("Math.round(2.5) + Math.round(-2.5) + Math.floor(-1.5) + Math.trunc(1.9)", "0"), ("Math.min() + '' + Math.max()", "Infinity-Infinity"), ("Math.hypot(3, 4) + Math.sign(-3) + Math.cbrt(27)", "7"), ("(1234567.891).toLocaleString() + ' ' + (1234.5).toLocaleString('tr-TR', {minimumFractionDigits: 2})", "1,234,567.891 1.234,50"),
        ("new Date(Date.UTC(2026, 11, 30, 14, 5, 9, 7)).toISOString()", "2026-12-30T14:05:09.007Z"), ("new Date('2024-02-29').getTime()", "1709164800000"), ("new Date(2024, 0, 31).getMonth() + new Date(2024, 1, 30).getDate()", "1"), ("const d = new Date(2024, 0, 31); d.setMonth(1); d.getDate() + ' ' + d.getDay()", "2 6"),
        ("new Date('30 Dec 2026 14:05 GMT+0300').toISOString()", "2026-12-30T11:05:00.000Z"), ("new Date('x').getTime() + '' + new Date('x')", "NaNInvalid Date"), ("JSON.stringify({d: new Date(0)})", "{\"d\":\"1970-01-01T00:00:00.000Z\"}"), ("new Date(1969, 11, 31, 23).getTime()", "-3600000"), ("new Date(0).toString()", "Thu Jan 01 1970 00:00:00 GMT+0000"),
        ("new Date(1e12).toLocaleDateString('tr') + ' ' + new Date(1e12).toLocaleString()", "09.09.2001 9/9/2001, 1:46:40 AM"), ("Number.isInteger(5.0) && !Number.isSafeInteger(2 ** 53)", "true"), ("isNaN('x') + ' ' + isFinite('1')", "true true"), ("(25).toString(36) + (0.5).toString(2) + (1.005).toPrecision(3)", "p0.11.00"),
    ]);
}

#[test]
fn objects_json_and_pairs() {
    all(&[
        ("JSON.stringify({a: [1, 'x', null, undefined, () => 1], b: undefined, c: {d: true}, e: 'q\"\\n'})", "{\"a\":[1,\"x\",null,null,null],\"c\":{\"d\":true},\"e\":\"q\\\"\\n\"}"), ("JSON.stringify([1, {a: 2}], null, 2)", "[\n  1,\n  {\n    \"a\": 2\n  }\n]"), ("JSON.parse('{\"a\": [1, 2.5e1, \"\\\\u015f\"], \"b\": null}').a[1]", "25"),
        ("JSON.parse('{\"a\":1}', (k, v) => k ? v + 1 : v).a", "2"), ("JSON.parse('{a:1}')", "! SyntaxError: JSON: unexpected a at 1"), ("JSON.parse('01')", "! SyntaxError: JSON: unexpected 0 at 0"), ("const o = {}; o.o = o; JSON.stringify(o)", "! TypeError: JSON: an object is in itself"), ("JSON.stringify({a: 1, b: 2}, ['b'])", "{\"b\":2}"),
        ("const m = new Map([['a', 1]]); m.set(NaN, 2).set('a', 3); m.get(NaN) + m.get('a') + m.size", "7"), ("const s = new Set([1, 2]); s.delete(1); s.add(3); [...s] + '' + s.has(1)", "2,3false"), ("const m = new Map([[1, 2]]); let r = ''; m.forEach((v, k) => r += k + v); for (const [k, v] of m) r += k + v; r", "33"),
        ("const m = new Map([[1, 1], [2, 2]]); let n = 0; for (const [k] of m) { m.delete(k); if (n++ < 3) m.set(k + 10, 1) } n", "5"), ("Object.entries({b: 1, a: 2, 1: 0}) + ''", "1,0,b,1,a,2"), ("Object.assign({a: 1}, {b: 2}, null).b", "2"), ("Object.fromEntries([['x', 1]]).x", "1"),
        ("'use strict'; const o = Object.freeze({a: 1}); o.a = 2", "! TypeError: a cannot be changed"), ("const o = Object.freeze({a: 1}); o.a = 2; o.b = 3; o.a + '' + o.b + Object.isFrozen(o)", "1undefinedtrue"), ("const o = {}; Object.defineProperty(o, 'x', {get: () => 5}); o.x + Object.keys(o).length", "5"),
        ("Object.prototype.toString.call([]) + Object.prototype.toString.call(null)", "[object Array][object Null]"), ("Object.getOwnPropertyNames(class { static a() {} }).includes('a')", "true"), ("const s = Symbol('d'); const o = {[s]: 1}; o[s] + s.description + Object.keys(o).length", "1d0"), ("Symbol.for('a') === Symbol.for('a')", "true"),
        ("Object.create({a: 1}, {b: {value: 2}}).a", "1"), ("({toString() { return 't' }}) + '' + ({valueOf() { return 3 }}) * 2", "t6"), ("+{valueOf() { return 3 }}", "3"), ("Object.groupBy([1, 2, 3], x => x % 2 ? 'odd' : 'even').odd + ''", "1,3"), ("structuredClone({a: [1, {b: 2}]}).a[1].b", "2"), ("Reflect.ownKeys({a: 1, 2: 1}) + ''", "2,a"),
        ("eval('1')", "! EvalError: WolfBrowser makes no code from text"), ("new Function('return 1')", "! EvalError: WolfBrowser makes no code from text"), ("const o = {a: 1, b: 2}; delete o.a; o.c = 3; Object.keys(o) + ''", "b,c"), ("const o = {}; for (let i = 0; i < 100; i++) o['k' + i] = i; for (let i = 0; i < 90; i++) delete o['k' + i]; Object.keys(o).length + o.k95", "105"),
        ("Object.prototype.hasOwnProperty.call({a: 1}, 'a') + '' + Object.hasOwn([1], 0)", "truetrue"), ("new WeakMap([[Array, 1]]).get(Array)", "1"),
    ]);
}

#[test]
fn generators_and_promises() {
    all(&[
        ("function* g() { const x = yield 1; yield x * 2; return 9 } const i = g(); i.next().value + i.next(5).value + i.next().value + '' + i.next().done", "20true"), ("function* g() { yield* [1, 2]; const r = yield* h(); yield r } function* h() { yield 3; return 4 } [...g()] + ''", "1,2,3,4"),
        ("const o = {*[Symbol.iterator]() { yield 1; yield 2 }}; Math.max(...o)", "2"), ("function* g() { try { yield 1 } catch (e) { yield 'c' + e } } const i = g(); i.next(); i.throw(7).value", "c7"), ("function* n() { let i = 0; while (true) yield i++ } const [a, b, c] = n(); a + b + c", "3"),
        ("function* g() { yield 1 } const i = g(); i.return(5).value + '' + i.next().done", "5true"),
    ]);
    // What comes later is told by `log`.
    let later = |text: &str| {
        let mut engine = engine();
        let text = format!("var log = []; {text}");
        if let Err(stop) = engine.evaluate("test", &text).and_then(|_| engine.settle()) {
            return format!("! {}", engine.why(&stop));
        }
        match engine.evaluate("test", "log.join(' ')") {
            Ok(value) => engine.described(&value),
            Err(stop) => engine.why(&stop),
        }
    };
    for (text, wanted) in [
        ("Promise.resolve(1).then(x => log.push(x)); log.push(0)", "0 1"), ("new Promise((y, n) => n('e')).catch(e => { log.push(e); return 2 }).finally(() => log.push('f')).then(x => log.push(x))", "e f 2"),
        ("async function f() { log.push('a'); const x = await 5; log.push(x); return x + 1 } f().then(x => log.push(x)); log.push('b')", "a b 5 6"), ("(async () => { try { await Promise.reject(new Error('w')) } catch (e) { log.push(e.message) } finally { log.push('f') } })()", "w f"),
        ("Promise.all([1, Promise.resolve(2)]).then(x => log.push(x)); Promise.race([new Promise(() => 0), 3]).then(x => log.push(x))", "1,2 3"), ("Promise.allSettled([Promise.reject(1), 2]).then(x => log.push(x[0].status, x[1].value)); Promise.any([Promise.reject(1), 4]).then(x => log.push(x))", "4 rejected 2"),
        ("Promise.any([Promise.reject(1)]).catch(e => log.push(e.name, e.errors))", "AggregateError 1"), ("async function* g() { yield 1; await 0; yield 2 } (async () => { for await (const x of g()) log.push(x); for await (const x of [Promise.resolve(3)]) log.push(x) })()", "1 2 3"),
        ("queueMicrotask(() => log.push('m')); Promise.resolve({then(y) { y(8) }}).then(x => log.push(x))", "m 8"), ("const o = {async m() { return this.k }, k: 4}; (async () => log.push(await o.m() + await Promise.all([1, 2].map(async x => x * 2)).then(l => l[1])))()", "8"),
        ("(async () => { throw 1 })().catch(e => log.push('caught' + e))", "caught1"), ("(async () => { for (let i = 0; i < 3; i++) { await null; log.push(i) } })(); (async () => { await null; log.push('x') })()", "0 x 1 2"),
    ] {
        assert_eq!(later(text), wanted, "{text}");
    }
}

#[test]
fn limits() {
    for (text, why) in [
        ("while (true) ;", "! the script took too long"), ("try { while (true) ; } catch (e) { 1 }", "! the script took too long"), ("const a = []; while (true) a.push({a: [1]})", "! the script wants too much memory"), ("let s = 'x'; while (true) s += s", "! the script wants too much memory"),
        ("/(a+)+$/.test('a'.repeat(60) + 'b')", "! a regular expression took too long"), ("'x'.repeat(1e9)", "! RangeError: no such count"), ("const a = []; a.length = 1e9", "! RangeError: no length for a list"),
        ("const o = {toString() { return '' + o }}; o + ''", "! RangeError: too much recursion"), ("let a = []; for (let i = 0; i < 1e4; i++) a = [a]; JSON.stringify(a)", "! RangeError: JSON: it is too deep"), ("const a = []; a[0] = a; a + ''", "! RangeError: too much recursion"),
    ] {
        assert_eq!(run(text), why, "{text}");
    }
    let mut engine = engine();
    engine.fuel = u64::MAX;
    // Much more than fits at once, but never all at once.
    let made = engine.evaluate("test", "let keep = {n: 'kept'}; let last; for (let i = 0; i < 200000; i++) { last = {i, s: 'text ' + i, f: () => i, of: last && {i: last.i}} } keep.n + last.f() + last.of.i");
    assert!(matches!(&made, Ok(Value::Text(text)) if text.is("kept199999199998")), "{made:?}");
    assert!(engine.heap.kept < 4 << 20, "{}", engine.heap.kept);
}

#[test]
fn where_it_went_wrong() {
    let mut engine = engine();
    let Err(stop) = engine.evaluate("page.js", "function f() {\n  throw new TypeError('no')\n}\n\nf()") else { panic!("it did not") };
    assert_eq!(engine.why(&stop), "TypeError: no\n    at f (page.js:2)\n    at the script (page.js:5)");
}

#[test]
fn constructors_that_return_another() {
    all(&[
        ("class A {} class B extends A { constructor() { return {x: 1} } } new B().x", "1"), ("class A {} class B extends A { constructor() { return 1 } } new B()", "! ReferenceError: this is not there before super()"),
        ("class A { constructor() { return Object.create(new.target.prototype, {y: {value: 2}}) } } class B extends A { z = 3; f() { return this.y + this.z } } new B().f()", "5"),
    ]);
}

#[test]
fn proxies() {
    all(&[
        ("const p = new Proxy({a: 1}, {get: (t, k) => k in t ? t[k] : 'no ' + String(k)}); p.a + p.never_named", "1no never_named"), ("const l = []; const p = new Proxy({}, {set(t, k, v) { l.push(k); t[k] = v * 2; return true }}); p.x = 4; p.x + '' + l", "8x"),
        ("const p = new Proxy({a: 1, b: 2}, {has: (t, k) => k == 'z', deleteProperty(t, k) { delete t[k]; return true }}); delete p.a; ('z' in p) + '' + ('a' in p) + Object.keys(p)", "truefalseb"),
        ("const p = new Proxy([1, 2], {}); p.push(3); p.map(x => x * 2) + '' + p.length + Array.isArray(p) + JSON.stringify(p) + [...p]", "2,4,63true[1,2,3]1,2,3"), ("const p = new Proxy(function (a) { return a }, {apply: (f, self, given) => f(...given) + 1}); p(1) + typeof p", "2function"),
        ("class A { constructor(x) { this.x = x } } const P = new Proxy(A, {construct: (C, given) => new C(given[0] * 2)}); const a = new P(4); a.x + '' + (a instanceof A)", "8true"), ("const p = new Proxy({}, {ownKeys: () => ['q'], getOwnPropertyDescriptor: () => 1}); Object.keys(p).length", "0"),
        ("'use strict'; const p = new Proxy({}, {set: () => false}); p.a = 1", "! TypeError: a was not taken"), ("Array.prototype.push.call({length: 1, 0: 'a'}, 'b')", "2"), ("const o = {...new Proxy({a: 1}, {get: () => 7})}; o.a", "7"),
    ]);
}
