//! Pages with scripts, and what becomes of them.
use super::*;
use core::cell::Cell;

struct Test {
    now: Cell<f64>,
    cookies: RefCell<String>,
    /// How long what runs between two looks takes.
    slow: f64,
}

impl Outside for Test {
    fn now(&self) -> f64 {
        self.now.get()
    }
    fn goes_on(&self) -> bool {
        self.now.set(self.now.get() + self.slow);
        true
    }
    fn cookies(&self) -> String {
        self.cookies.borrow().clone()
    }
    fn set_cookie(&self, told: &str) {
        *self.cookies.borrow_mut() = told.split(';').next().unwrap().into();
    }
    fn random(&self) -> [u8; 16] {
        [0xab; 16]
    }
}

struct Try {
    outside: Rc<Test>,
    shown: Shown,
    scripts: Scripts,
    /// What the console was told, line by line.
    said: String,
    wishes: Vec<Wish>,
}

const MEDIA: Media = Media { width: 600, height: 400, dark: false };

impl Try {
    fn with(html: &str, policy: &str) -> Self {
        let outside = Rc::new(Test { now: Cell::new(1e12), cookies: RefCell::default(), slow: if html.contains("for (;;)") { 100.0 } else { 0.0 } });
        let place = Place { address: "https://a.example/dir/page?q=1".into(), base: "https://a.example/dir/page?q=1".into(), language: "tr" };
        let (mut rules, around) = (Policy::default(), Around { media: MEDIA, scroll: (0, 0), ratio: 1.0 });
        rules.add(policy);
        let scripts = Scripts::new(outside.clone(), place, rules, around, Rc::default(), Rc::default()).unwrap();
        assert_eq!(scripts.ended(), None);
        let mut one = Self { outside, shown: Shown { document: Document::parse_live(html), ..Shown::default() }, scripts, said: String::new(), wishes: Vec::new() };
        one.scripts.begin(&mut one.shown);
        one.go_on();
        one
    }

    fn new(html: &str) -> Self {
        Self::with(html, "")
    }

    /// Do all there is to do now.
    fn go_on(&mut self) {
        loop {
            self.scripts.changed(&self.shown.document);
            for wish in self.scripts.wishes() {
                if let Wish::Console(line) = wish { self.said += &line; self.said += "\n"; } else { self.wishes.push(wish) }
            }
            match self.scripts.step(&mut self.shown) {
                Next::More => {}
                Next::Bring(id, to) => {
                    let code = to.strip_prefix("say-").map(|name| format!("console.log('{name}')"));
                    self.scripts.came(&mut self.shown, id, &to, code.as_deref());
                }
                Next::Nothing => break,
            }
        }
    }

    fn wait(&mut self, time: f64) {
        self.outside.now.set(self.outside.now.get() + time);
        self.scripts.wake(&mut self.shown);
        self.go_on();
    }

    fn id(&self, name: &str) -> Id {
        self.shown.document.elements().find(|(_, element)| element.attribute("id") == Some(name)).unwrap().0
    }

    fn body(&self) -> String {
        let mut all = String::new();
        self.shown.document.written(self.shown.document.first("body").unwrap(), false, &mut all);
        all
    }
}

fn says(script: &str) -> String {
    let one = Try::new(&format!("<title>T</title><body><div id=a class='x y' data-some-key=5><p>one<p>two <b>b</b></div><form id=f><input id=i name=n value=v><input type=checkbox id=c><select id=s><option>1<option value=2 selected>two</select></form><script>{script}</script>"));
    let mut said = one.said.trim_end().to_string();
    if let Some(why) = one.scripts.ended() {
        said += why;
    }
    said
}

#[test]
fn scripts_see_and_change_the_page() {
    let mut wrong = Vec::new();
    for (script, wanted) in [
        ("console.log(document.title, location.pathname, location.origin, document.body.tagName)", "log: T /dir/page https://a.example BODY"),
        ("const a = document.getElementById('a'); console.log(a.className, a.classList.contains('y'), a.dataset.someKey, a.children.length, a.firstChild.textContent)", "log: x y true 5 2 one"),
        ("const a = document.querySelector('#a'); a.innerHTML = '<i>1</i>&amp;'; console.log(a.innerHTML, a.childNodes.length, a.lastChild.data)", "log: <i>1</i>&amp; 2 &"),
        ("const p = document.createElement('p'); p.append('hi ', document.createElement('br')); p.id = 'new'; document.body.prepend(p); console.log(document.body.firstChild === p, document.querySelector('#new').outerHTML)", "log: true <p id=\"new\">hi <br></p>"),
        ("const all = document.querySelectorAll('#a p'); all.forEach((p, i) => p.textContent += i); console.log([...all].map(p => p.textContent).join('|'), all instanceof NodeList)", "log: one0|two b1 true"),
        ("const a = document.getElementById('a'); a.style.backgroundColor = 'red'; a.style.setProperty('--x', '1'); console.log(a.getAttribute('style'), a.style.backgroundColor, a.style.cssText.length > 5)", "log: background-color: red; --x: 1; red true"),
        ("const a = document.getElementById('a'); a.classList.add('z', 'x'); a.classList.toggle('y'); a.classList.replace('z', 'q'); console.log(a.className)", "log: x q"),
        ("const i = document.getElementById('i'); i.value = 'new'; const f = i.form; console.log(f.id, new FormData(f).get('n'), f.elements.n === i, new URLSearchParams(new FormData(f)).toString())", "log: f new true n=new"),
        ("const s = document.getElementById('s'); s.value = '1'; console.log(s.selectedIndex, s.options.length, s.options[1].value, s.value)", "log: 0 2 2 1"),
        ("const b = document.querySelector('b'); b.remove(); console.log(b.isConnected, b.parentNode, document.querySelector('b'), b.outerHTML)", "log: false null null <b>b</b>"),
        ("const b = document.querySelector('b'); console.log(b.closest('div').id, b.matches('p > b'), b.closest('ul'), document.body.contains(b))", "log: a true null true"),
        ("const f = document.createDocumentFragment(); for (const x of [1, 2]) { const li = document.createElement('li'); li.textContent = x; f.append(li) } const u = document.createElement('ul'); u.append(f); console.log(u.outerHTML, f.childNodes.length)", "log: <ul><li>1</li><li>2</li></ul> 0"),
        ("try { document.querySelector('<<') } catch (e) { console.log(e.name, e instanceof DOMException) }", "log: SyntaxError true"), ("try { document.body.appendChild(document.documentElement) } catch (e) { console.log(e.name) }", "log: HierarchyRequestError"),
        ("const u = new URL('../a/./b?x=1#h', 'https://q.example:443/d/e/f'); u.searchParams.append('y', 'ş '); console.log(u.href, u.host, u.hash)", "log: https://q.example/d/a/b?x=1&y=%C5%9F+#h q.example #h"),
        ("localStorage.a = 1; localStorage.setItem('b', 'x'); console.log(localStorage.length, localStorage.a, localStorage.getItem('none'), Object.keys(localStorage).join())", "log: 2 1 null a,b"),
        ("document.cookie = 'k=v; path=/'; console.log(document.cookie)", "log: k=v"), ("console.log(btoa('hello'), atob('aGVsbG8='), crypto.randomUUID())", "log: aGVsbG8= hello abababab-abab-4bab-aaba-bababababab".trim_end_matches("ab-aaba-bababababab")),
        ("console.log(matchMedia('(max-width: 700px)').matches, innerWidth, navigator.language)", "log: true 600 tr"), ("console.log(typeof eval, document.createElement('video').canPlayType('x') === '')", "log: function true"),
        ("history.pushState({a: 1}, '', '/other'); console.log(location.href, history.state.a)", "log: https://a.example/other 1"), ("try { history.pushState(1, '', 'https://b.example/') } catch (e) { console.log(e.name) }", "log: SecurityError"),
        ("class X extends HTMLElement { connectedCallback() { this.textContent = 'up ' + this.getAttribute('n') } static observedAttributes = ['n']; attributeChangedCallback(a, b, c) { console.log(a, b, c) } } document.body.insertAdjacentHTML('beforeend', '<x-a n=1></x-a>'); customElements.define('x-a', X); document.querySelector('x-a').setAttribute('n', 2); console.log(document.querySelector('x-a').textContent)", "log: n null 1\nlog: n 1 2\nlog: up 1"),
        ("const t = document.createElement('template'); t.innerHTML = '<b>q</b>'; const c = t.content.cloneNode(true); document.body.append(c); console.log(document.body.lastChild.outerHTML, t.content.childNodes.length)", "log: <b>q</b> 1"),
        ("new MutationObserver(all => console.log(all.length, all[0].type, all[1].addedNodes.length)).observe(document.body, {childList: true, attributes: true, subtree: true}); document.getElementById('a').id = 'z'; document.body.append('x')", "log: 2 attributes 1"),
        ("nothing()", "error: ReferenceError: nothing is not there"), ("window.onerror = undefined; window.addEventListener('error', e => { console.log(e.message); e.preventDefault() }); throw new TypeError('q')", "log: TypeError: q"),
        ("Promise.reject(new Error('lost'))", "error: nobody caught Error: lost"), ("const p = document.createElement('p'); p.innerText = 'a\\nb'; console.log(p.innerHTML, document.getElementById('a').compareDocumentPosition(document.getElementById('f')))", "log: a<br>b 4"),
        ("const w = document.createTreeWalker(document.getElementById('a'), NodeFilter.SHOW_TEXT); let s = ''; while (w.nextNode()) s += w.currentNode.data + '|'; console.log(s)", "log: one|two |b|"),
        ("console.log(new Date().getFullYear(), Object.prototype.toString.call(document.body), String(document.createElement('div')))", "log: 2001 [object HTMLBodyElement] [object HTMLDivElement]"),
    ] {
        let said = says(script);
        if !said.starts_with(wanted) {
            wrong.push(format!("{script}\n  is     {said}\n  wanted {wanted}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn scripts_run_in_their_order() {
    let page = Try::new("<script>console.log(1, document.readyState); document.addEventListener('DOMContentLoaded', () => console.log('ready')); onload = () => console.log('load')</script>
        <script src=say-async async></script><script src=say-defer defer></script><script src=say-plain></script><script type=module>console.log('no')</script><script type=application/json>{}</script>
        <script src=none onerror=\"console.log('lost', this.src)\"></script><script>document.write('<p id=w>w<script>console.log(\"written\")<\\/script>'); const s = document.createElement('script'); s.textContent = 'console.log(\"put\", document.currentScript === s)'; document.head.append(s);
        const d = document.createElement('div'); d.innerHTML = '<script>console.log(\"never\")<\\/script>'; document.body.append(d)</script><noscript>none</noscript>");
    // What the first wrote is seen, and its place is in the body.
    let (written, body) = (page.id("w"), page.shown.document.first("body").unwrap());
    assert!(page.shown.document.within(written, body));
    assert_eq!(page.said, "log: 1 loading\nlog: plain\nlog: lost https://a.example/dir/none\nlog: put true\nlog: written\nlog: defer\nlog: ready\nlog: async\nlog: load\n");
}

#[test]
fn a_site_says_what_runs() {
    let page = Try::with("<script nonce=n>console.log('yes'); document.body.innerHTML = '<p id=p onclick=\"console.log(1)\">'</script><script>console.log('no')</script>", "script-src 'nonce-n'");
    assert_eq!(page.said, "log: yes\nthe site does not allow a script in its page\n");
    let mut page = Try::with("<body><p id=p onclick=\"console.log(1)\">x", "script-src 'self'");
    let p = page.id("p");
    assert!(page.scripts.click(&mut page.shown, p, (1, 1), false, false));
    page.go_on();
    assert_eq!(page.said, "");
    let mut rules = Policy::default();
    rules.add("sandbox");
    let place = Place { address: "https://a.example/".into(), base: String::new(), language: "en" };
    assert!(Scripts::new(page.outside, place, rules, Around { media: MEDIA, scroll: (0, 0), ratio: 1.0 }, Rc::default(), Rc::default()).is_none());
}

#[test]
fn a_page_has_places_of_its_own() {
    let mut page = Try::new("<script>onpopstate = e => console.log('at', location.pathname + location.hash, JSON.stringify(e.state), history.state === e.state, history.length); onhashchange = e => console.log(new URL(e.newURL).hash);
        history.replaceState(0, ''); history.pushState({a: 1}, '', '/one'); history.pushState({a: 2}, '', 'two')</script>");
    assert_eq!(page.wishes, [Wish::Rename("https://a.example/dir/page?q=1".into(), false), Wish::Rename("https://a.example/one".into(), true), Wish::Rename("https://a.example/two".into(), true)]);
    page.said.clear();
    let mut travel = |by: i32| { let to = page.scripts.travel(&mut page.shown, by); page.go_on(); to };
    assert_eq!(travel(1), None);
    assert_eq!(travel(-1).as_deref(), Some("https://a.example/one"));
    assert_eq!(travel(-1).as_deref(), Some("https://a.example/dir/page?q=1"));
    // What is before it is not the page's.
    assert_eq!(travel(-1), None);
    assert_eq!(travel(1).as_deref(), Some("https://a.example/one"));
    page.scripts.renamed(&mut page.shown, "https://a.example/one#x");
    assert_eq!(page.scripts.travel(&mut page.shown, 1), None);
    assert!(page.scripts.travel(&mut page.shown, -1).is_some());
    page.go_on();
    assert_eq!(page.said, "log: at /one {\"a\":1} true 3\nlog: at /dir/page 0 true 3\nlog: at /one {\"a\":1} true 3\nlog: #x\nlog: at /one {\"a\":1} true 3\nlog: \n");
}

#[test]
fn what_the_person_does() {
    let mut page = Try::new("<body><p id=p onclick=\"console.log('p', event.type, event.clientX)\"><b id=b>x</b></p><a id=l href=/to>go</a><a id=no href=/no>no</a>
        <form id=f action=/s><input id=t required><input type=checkbox id=c><input type=radio name=r id=r1 checked><input type=radio name=r id=r2><button id=go>go</button></form><label for=c id=lab>c</label>
        <script>const on = (id, type) => document.getElementById(id).addEventListener(type, e => console.log(type, e.target.id, e.eventPhase)); on('p', 'click'); on('c', 'change'); on('f', 'submit'); on('t', 'input'); on('t', 'focus'); on('t', 'keydown');
        document.getElementById('no').addEventListener('click', e => e.preventDefault()); document.getElementById('r2').onclick = e => false</script>");
    let id = |page: &Try, name: &str| page.id(name);
    let click = |page: &mut Try, name: &str| {
        let id = page.id(name);
        let goes_on = page.scripts.click(&mut page.shown, id, (7, 8), false, false);
        page.go_on();
        goes_on
    };
    assert!(click(&mut page, "b"));
    assert_eq!(core::mem::take(&mut page.said), "log: p click 7\nlog: click b 3\n");
    assert!(!click(&mut page, "l") && !click(&mut page, "no"));
    assert_eq!(core::mem::take(&mut page.wishes), [Wish::Press(id(&page, "l"))]);
    click(&mut page, "c");
    click(&mut page, "lab");
    click(&mut page, "r2");
    let (c, r1, r2, t, f, go) = (id(&page, "c"), id(&page, "r1"), id(&page, "r2"), id(&page, "t"), id(&page, "f"), id(&page, "go"));
    assert_eq!(core::mem::take(&mut page.said), "log: change c 2\nlog: change c 2\n");
    let on = |page: &Try, id| page.shown.filled.on(&page.shown.document, id);
    assert!(!on(&page, c) && on(&page, r1) && !on(&page, r2));
    page.wishes.clear();
    // Not without what is asked for.
    click(&mut page, "go");
    assert_eq!(page.wishes, []);
    page.scripts.focus(&mut page.shown, Some(t));
    page.shown.filled.write(t, "x".into());
    page.scripts.key(&mut page.shown, Some(t), &Key::new(4, "a", true, (false, false, false)).unwrap());
    page.scripts.event(&mut page.shown, "input", t);
    page.scripts.submit(&mut page.shown, t);
    click(&mut page, "go");
    assert_eq!(page.said, "log: focus t 2\nlog: keydown t 2\nlog: input t 2\nlog: submit f 2\nlog: submit f 2\n");
    assert_eq!(page.wishes, [Wish::Send { form: f, by: None }, Wish::Send { form: f, by: Some(go) }]);
}

#[test]
fn time_and_servers() {
    let mut page = Try::new("<body><script>setTimeout(() => console.log('late'), 50); const i = setInterval(() => { console.log('i'); if (++n == 2) clearInterval(i) }, 10); let n = 0; requestAnimationFrame(t => console.log(typeof t));
        fetch('data?x=1', {method: 'post', body: JSON.stringify({a: 1}), headers: {'Content-Type': 'application/json', Cookie: 'no'}}).then(r => r.json()).then(j => console.log(j.b[1], 'json'));
        fetch('http://b.example/').catch(e => console.log(e.message)); fetch('https://c.example/').catch(e => console.log(e.name)); const x = new XMLHttpRequest(); x.open('GET', '/x'); x.onload = () => console.log(x.status, x.responseText, x.getResponseHeader('A')); x.send()</script>");
    assert_eq!(core::mem::take(&mut page.said), "log: this address cannot be asked\n");
    assert!(page.scripts.due().is_some_and(|due| due <= page.outside.now.get() + 11.0));
    page.wait(12.0);
    page.wait(12.0);
    page.wait(60.0);
    assert_eq!(core::mem::take(&mut page.said), "log: i\nlog: number\nlog: i\nlog: late\n");
    assert_eq!(page.scripts.due(), None);
    let Wish::Ask(first) = &page.wishes[0] else { panic!() };
    assert_eq!(*first, Request { number: 1, to: "https://a.example/dir/data?x=1".into(), method: "POST".into(), headers: [("content-type".into(), "application/json".into())].into(), body: Some("{\"a\":1}".into()), cookies: true });
    let at = |to: &str| page.wishes.iter().find_map(|wish| if let Wish::Ask(one) = wish { (one.to == to).then_some(one.number) } else { None }).unwrap();
    let (other, x) = (at("https://c.example/"), at("https://a.example/x"));
    page.scripts.answer(&mut page.shown, 1, Ok((200, "https://a.example/dir/data?x=1".into(), Vec::new(), "{\"b\": [1, 2]}".into())));
    page.scripts.answer(&mut page.shown, other, Err("the other site does not allow it"));
    page.scripts.answer(&mut page.shown, x, Ok((201, "https://a.example/x".into(), [("a".into(), "b".into())].into(), "text".into())));
    page.go_on();
    assert_eq!(page.said, "log: 2 json\nlog: TypeError\nlog: 201 text b\n");
}

#[test]
fn what_never_ends_is_ended() {
    let mut page = Try::new("<body><p id=p>x<script>for (;;);</script><script>console.log('no')</script>");
    assert_eq!((page.scripts.ended(), &*page.said), (Some("the script took too long"), ""));
    assert!(!page.scripts.is_young());
    let p = page.id("p");
    // The page is as it was, and a click goes on as without scripts.
    assert!(page.scripts.click(&mut page.shown, p, (0, 0), false, false) && page.body().starts_with("<p id=\"p\">x"));
    let page = Try::new("<body><script>const all = []; for (;;) all.push(new Array(1000).fill({}))</script>");
    assert_eq!(page.scripts.ended(), Some("the script wants too much memory"));
}

#[test]
fn what_nobody_has_goes() {
    let mut page = Try::new("<body><div id=d></div><script>const d = document.getElementById('d'); let kept = document.createElement('i'); kept.innerHTML = '<b>1</b>'; const inner = kept.firstChild; kept = null; inner.own = 5;
        for (let i = 0; i < 30000; i++) { d.innerHTML = '<p>' + i + '<input value=1>'; d.firstChild.x = i } console.log(inner.parentNode.outerHTML, inner.parentNode.firstChild.own, d.textContent)</script>");
    assert_eq!((page.scripts.ended(), &*page.said), (None, "log: <i><b>1</b></i> 5 29999\n"));
    assert!(page.shown.document.len() < 15_000, "{}", page.shown.document.len());
    assert!(!page.scripts.gone().is_empty() && !page.body().is_empty());
}
