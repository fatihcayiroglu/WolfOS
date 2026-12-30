#!/usr/bin/env python3
"""WolfBrowser runs the scripts of sites the person allows them (ADR-0559).

This host's OpenSSL serves pages made here, and what it was asked for decides,
with the pixels of QEMU's screen:

- without a word of the person nothing of a page's scripts is asked for or run;
- once they are allowed, for that site alone, its script changes the page, asks
  its server and answers the keyboard, the mouse and the time;
- it does not see the cookie that is hidden from scripts; another site gets no
  cookies, only says what it allows, and nothing goes in the open;
- a script that never ends is ended with Escape, and the browser goes on;
- the site is still allowed after the browser was closed, until it is no more.

It proves nothing about sites on the Internet.
"""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from browser_desktop_smoke import DISK_BYTES, Seen, Site, own_address
from https_desktop_smoke import certificates
from protected_desktop_smoke import NETWORK, UNIT_DEVICE, nvme
from qemu_desktop_questions_smoke import key
from wolffs_image import Volume

#: Colours nothing else on the desktop has: without scripts, with them, clicked.
PLAIN, RUNS, CLICKED = (0x57, 0x31, 0x13), (0x13, 0x57, 0x31), (0xE1, 0x2D, 0xC4)

APP = """
const tell = (what, how) => fetch('/told?' + what, {method: 'POST', body: JSON.stringify(how), headers: {'Content-Type': 'application/json'}});
class Counter { #n = 0; up() { return ++this.#n } }
const counter = new Counter();
document.body.style.background = '#135731';
const box = document.createElement('div');
box.className = 'box';
box.innerHTML = '<b>press</b> <i>here</i>';
document.getElementById('app').append(box);
box.addEventListener('click', event => { box.style.background = '#e12dc4'; tell('clicked', {n: counter.up(), on: event.target.tagName, left: event.clientX > 0}); history.pushState('deep', '', '/deep') });
document.querySelector('form').addEventListener('submit', event => {
  event.preventDefault();
  tell('typed', {value: new FormData(event.target).get('q'), keys, inputs});
});
let keys = '', inputs = 0;
addEventListener('popstate', event => tell('back', {path: location.pathname, state: event.state, list: history.length}));
document.addEventListener('keydown', event => { keys += event.key });
document.querySelector('input').oninput = () => inputs++;
addEventListener('load', async () => {
  const answer = await fetch('data.json');
  const {list} = await answer.json();
  const other = async (path, how) => { try { const a = await fetch(OTHER + path, how); return a.status + (await a.text()) } catch (e) { return e.name } };
  const began = Date.now();
  await new Promise(done => setTimeout(done, 300));
  const waited = Date.now() - began;
  await tell('ready', {
    sum: list.reduce((a, b) => a + b, 0), title: document.title, cookie: document.cookie, state: document.readyState, noscript: getComputedStyle(document.querySelector('noscript')).display,
    waited: waited >= 300 && waited < 3000, wide: box.getBoundingClientRect().width, open: await other('/open', {}), closed: await other('/closed', {}),
    put: await other('/put', {method: 'PUT', body: 'x'}), refused: await other('/refused', {method: 'PUT', body: 'x'}),
    plain: await fetch(IN_THE_OPEN).then(() => 'came', e => e.name),
  });
});
"""

SPEED = """
const now = () => performance.now();
const time = (f) => { const began = now(); f(); return Math.round(now() - began) };
const results = {
  calls: time(() => { const fib = n => n < 2 ? n : fib(n - 1) + fib(n - 2); fib(17) }),
  loop: time(() => { let s = 0; for (let i = 0; i < 60000; i++) s = (s + i * 3) | 0 }),
  lists: time(() => { const a = Array.from({length: 2000}, (_, i) => (i * 7919) % 50021); a.sort((x, y) => x - y); a.map(x => x * 2).filter(x => x % 3).reduce((x, y) => x + y) }),
  texts: time(() => { const o = {}; for (let i = 0; i < 2000; i++) o['k' + i] = 'v' + i; Object.keys(o).map(k => o[k]).join('').replace(/v1/g, 'x') }),
  parts: time(() => { for (let i = 0; i < 200; i++) { const p = document.createElement('p'); p.textContent = 'line ' + i; p.className = 'a b'; document.body.append(p) } }),
  deep: (() => { let n = 0; const f = () => { n++; f() }; try { f() } catch (e) { return e.name + (n > 1000) } })(),
};
fetch('/told?speed', {method: 'POST', body: JSON.stringify(results)});
"""


def pages(site: Site, plain: Site, elsewhere: Site, others: str) -> None:
    html = "text/html; charset=utf-8"
    names = f"const OTHER = 'https://{others}:{elsewhere.port}', IN_THE_OPEN = 'http://10.0.2.2:{plain.port}/';\n"
    site.pages = {
        "/app": (html, b"""<!DOCTYPE html><title>An app</title><style>body{background:#573113;color:#fff}.box{height:120px;background:#223344}</style>
<noscript>none</noscript><form action=/sent><input name=q></form><div id=app></div><script src=app.js></script>"""),
        "/app.js": ("text/javascript", (names + APP).encode()),
        "/data.json": ("application/json", b'{"list": [1, 2, 39]}'),
        "/told": ("application/json", b"{}"),
        "/loop": (html, b"<title>Loop</title><p>text<script>for (;;);</script><script>fetch('/told?after')</script>"),
        "/speed": (html, f"<title>Speed</title><p>speed<script>{SPEED}</script>".encode()),
    }
    site.cookies = {"/app": ["secret=1; Path=/; HttpOnly", "seen=2; Path=/"]}
    elsewhere.pages = {name: (html, b"other") for name in ("/open", "/closed", "/put", "/refused")}
    elsewhere.pages["/else"] = (html, b"<title>Else</title><p>else<script src=/else.js></script>")
    own = f"https://10.0.2.2:{site.port}"
    elsewhere.headers = {
        "/open": [("Access-Control-Allow-Origin", "*")],
        "/put": [("Access-Control-Allow-Origin", own), ("Access-Control-Allow-Methods", "GET, PUT")],
        "/refused": [("Access-Control-Allow-Origin", own)],
    }


def told(site: Site, what: str, begun: int, seconds: float = 60) -> dict:
    return json.loads(site.wait(f"POST /told?{what}", begun, seconds))


def expect(name: str, got, wanted) -> None:
    if got != wanted:
        raise ValueError(f"{name}: {got}, not {wanted}")


def begin(desktop: Seen, site: Site) -> int:
    begun = len(desktop.output)
    desktop.enter(f"run browse --ca ca.pem 10.0.2.2:{site.port}/app &", "WOLFOS_APP_SPAWN name=browse pid=")
    # The number may come a moment later.
    desktop.wait("\r\n", desktop.output.index(b"WOLFOS_APP_SPAWN name=browse pid=", begun))
    pid = int(desktop.text()[begun:].split("WOLFOS_APP_SPAWN name=browse pid=")[1].split()[0])
    # Asked for with each start.
    desktop.wait(f"WOLFOS_ASK pid={pid} program=browse kind=Network name=-\r\n", begun)
    key(desktop, "meta_l", "y")
    key(desktop, "left")
    key(desktop, "ret")
    return pid


def browsing(desktop: Seen, root: Path, site: Site, elsewhere: Site, others: str) -> None:
    desktop.wait("WOLFOS_NET_ONLINE ")
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    pid = begin(desktop, site)
    site.wait("GET /app", 0)
    time.sleep(3)
    if desktop.screen(root, "without").get(PLAIN, 0) < 60_000:
        raise ValueError("the page is not as it is without scripts")
    expect("asked for without being allowed", site.paths(), ["GET /app"])
    print("PASS: nothing of a page's scripts runs or is asked for before the person says so", flush=True)

    begun = len(desktop.output)
    key(desktop, "ctrl", "j")
    desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/browse/scripts bytes=", begun)
    ready = told(site, "ready", 1, 90)
    wide = ready.pop("wide")
    expect("what the script saw", ready, {
        "sum": 42, "title": "An app", "cookie": "who=you; seen=2", "state": "complete", "noscript": "none", "waited": True, "open": "200other", "closed": "TypeError", "put": "200other", "refused": "TypeError", "plain": "TypeError"})
    if not 300 < wide < 640:
        raise ValueError(f"the script measured {wide} pixels")
    for _, path, headers, _ in elsewhere.seen:
        if "cookie" in headers or headers.get("origin") != f"https://10.0.2.2:{site.port}":
            raise ValueError(f"{path} was asked for with {headers}")
    expect("asked of the other site", elsewhere.paths(), ["GET /open", "GET /closed", "OPTIONS /put", "PUT /put", "OPTIONS /refused"])
    time.sleep(1)
    if desktop.screen(root, "with").get(RUNS, 0) < 60_000:
        raise ValueError("the script did not change the page")
    print("PASS: allowed, a script changes its page and asks servers no more than they let it", flush=True)

    begun = len(site.seen)
    key(desktop, "home")
    key(desktop, "tab")
    desktop.write("gri")
    key(desktop, "ret")
    expect("typed", told(site, "typed", begun), {"value": "gri", "keys": "HomeTabgriEnter", "inputs": 3})
    desktop.go(300, 260)
    desktop.button(True, False)
    clicked = told(site, "clicked", begun)
    expect("clicked", {"n": clicked["n"], "left": clicked["left"]}, {"n": 1, "left": True})
    time.sleep(2)
    if desktop.screen(root, "clicked").get(CLICKED, 0) < 20_000:
        raise ValueError("the click did not change the page")
    key(desktop, "alt", "left")
    expect("gone back", told(site, "back", begun), {"path": "/app", "state": None, "list": 2})
    if any(path in ("/sent", "/deep") for _, path, *_ in site.seen):
        raise ValueError("a form or a place of the page was asked for that the script kept")
    expect("asked for since", site.paths()[begun:], ["POST /told?typed", "POST /told?clicked", "POST /told?back"])
    print("PASS: scripts hear the keyboard, the mouse and the way back, and a form before it is sent", flush=True)

    def visit(address: str) -> None:
        key(desktop, "ctrl", "l")
        desktop.write(address)
        key(desktop, "ret")

    visit(f"10.0.2.2:{site.port}/loop")
    site.wait("GET /loop", 0)
    time.sleep(1)
    # By itself it would end after ten seconds.
    key(desktop, "esc")
    seen = len(site.seen)
    visit(f"10.0.2.2:{site.port}/speed")
    site.wait("GET /speed", seen, 6)
    speed = told(site, "speed", seen, 240)
    if any(path == "/told?after" for _, path, *_ in site.seen):
        raise ValueError("scripts went on after they were ended")
    expect("the end of a call without one", speed.pop("deep"), "RangeErrortrue")
    print(f"PASS: a script that never ends is ended, and the browser goes on; milliseconds here: {speed}", flush=True)

    begun = len(desktop.output)
    visit(f"{others}:{elsewhere.port}/else")
    elsewhere.wait("GET /else", 0)
    time.sleep(3)
    if any(path == "/else.js" for _, path, *_ in elsewhere.seen):
        raise ValueError("another site's scripts were asked for")
    key(desktop, "ctrl", "q")
    desktop.wait(f"WOLFOS_APP_EXIT name=browse pid={pid} exit=0 ")
    begun = len(site.seen)
    pid = begin(desktop, site)
    told(site, "ready", begun, 90)
    begun, seen = len(desktop.output), len(site.seen)
    key(desktop, "ctrl", "j")
    desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/browse/scripts bytes=0\r\n", begun)
    site.wait("GET /app", seen)
    time.sleep(3)
    expect("asked for when no more allowed", site.paths()[seen:], ["GET /app"])
    print("PASS: a site alone is allowed, still so in the next window, and no more when the person says so", flush=True)
    key(desktop, "ctrl", "q")
    desktop.wait(f"WOLFOS_APP_EXIT name=browse pid={pid} exit=0 ")
    desktop.halt()


def proof(iso: Path, kept: Path | None) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-scripts-") as folder:
        root = Path(folder)
        here = own_address()
        certificates(root, here)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()
        volume.put("ca.pem", (root / "ca.pem").read_bytes())
        with Site(root, "good") as site, Site(root, None) as plain, Site(root, "else", here) as elsewhere:
            pages(site, plain, elsewhere, here)
            desktop = Seen(iso, root, [*UNIT_DEVICE, *nvme(disk), *NETWORK])
            desktop.pictures = kept
            try:
                browsing(desktop, root, site, elsewhere, here)
                if "WOLFOS_DESKTOP_ERROR" in desktop.text() or "WOLFOS_APP_FAULT" in desktop.text():
                    raise ValueError("the desktop or a program reported an error")
            except BaseException:
                print(desktop.text()[-6000:], site.paths(), elsewhere.paths(), file=sys.stderr)
                raise
            finally:
                desktop.stop()
            if plain.seen:
                raise ValueError(f"something was asked for that can be read on the way: {plain.paths()}")


def main() -> int:
    if len(sys.argv) not in (2, 3) or not Path(sys.argv[1]).is_file():
        print("usage: browser_scripts_smoke.py ISO [FOLDER FOR PICTURES]")
        return 2
    try:
        proof(Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv) == 3 else None)
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
