#!/usr/bin/env python3
"""Write model/src/key_sheets.rs, the keyboard layouts WolfOS doesn't draw up
by hand, from the X keyboard configuration database (ADR-0451).

    build_key_layouts.py SYMBOLS_DIR KEYSYMDEF_H OUT

SYMBOLS_DIR is xkeyboard-config's `symbols` directory and KEYSYMDEF_H is
xorgproto's `keysymdef.h`; both are free software under MIT-style licences,
whose notice the written file carries. Nothing is guessed: a key whose
symbol has no character is left out, and an unknown symbol is an error.
"""

import re
import sys
import unicodedata
from pathlib import Path

# (code, name, file, section, input method)
SHEETS = [
    ("tr-f", "Turkish F", "tr", "f", None),
    ("gb", "English (UK)", "gb", "basic", None),
    ("us-intl", "US international", "us", "intl", None),
    ("fr", "French", "fr", "basic", None),
    ("es", "Spanish", "es", "basic", None),
    ("latam", "Spanish (Latin America)", "latam", "basic", None),
    ("it", "Italian", "it", "basic", None),
    ("pt", "Portuguese", "pt", "basic", None),
    ("br", "Portuguese (Brazil)", "br", "abnt2", None),
    ("nl", "Dutch", "nl", "basic", None),
    ("se", "Swedish", "se", "basic", None),
    ("no", "Norwegian", "no", "basic", None),
    ("dk", "Danish", "dk", "basic", None),
    ("fi", "Finnish", "fi", "classic", None),
    ("is", "Icelandic", "is", "basic", None),
    ("pl", "Polish", "pl", "basic", None),
    ("cz", "Czech", "cz", "basic", None),
    ("sk", "Slovak", "sk", "basic", None),
    ("hu", "Hungarian", "hu", "standard", None),
    ("ro", "Romanian", "ro", "basic", None),
    ("hr", "Croatian", "hr", "basic", None),
    ("lt", "Lithuanian", "lt", "basic", None),
    ("lv", "Latvian", "lv", "basic", None),
    ("ee", "Estonian", "ee", "basic", None),
    ("az", "Azerbaijani", "az", "latin", None),
    ("vn", "Vietnamese", "vn", "basic", None),
    ("gr", "Greek", "gr", "basic", None),
    ("ru", "Russian", "ru", "winkeys", None),
    ("ua", "Ukrainian", "ua", "winkeys", None),
    ("by", "Belarusian", "by", "basic", None),
    ("bg", "Bulgarian", "bg", "bas_phonetic", None),
    ("rs", "Serbian", "rs", "basic", None),
    ("mk", "Macedonian", "mk", "basic", None),
    ("kz", "Kazakh", "kz", "basic", None),
    ("il", "Hebrew", "il", "basic", None),
    ("ar", "Arabic", "ara", "basic", None),
    ("ir", "Persian", "ir", "pes", None),
    ("pk", "Urdu", "pk", "urd-phonetic", None),
    ("in", "Devanagari", "in", "deva", None),
    ("bd", "Bangla", "bd", "basic", None),
    ("pa", "Gurmukhi", "in", "guru", None),
    ("gu", "Gujarati", "in", "guj", None),
    ("ta", "Tamil", "in", "tam", None),
    ("te", "Telugu", "in", "tel", None),
    ("kn", "Kannada", "in", "kan", None),
    ("ml", "Malayalam", "in", "mal", None),
    ("th", "Thai", "th", "basic", None),
    ("la", "Lao", "la", "basic", None),
    ("ko", "Korean", "us", "basic", "Hangul"),
    ("ja", "Japanese", "jp", "106", "Kana"),
    ("zh", "Chinese (pinyin)", "us", "basic", "Pinyin"),
]

# The combining mark a dead key adds.
DEAD = {
    "grave": 0x300, "acute": 0x301, "circumflex": 0x302, "tilde": 0x303,
    "perispomeni": 0x342, "macron": 0x304, "breve": 0x306, "abovedot": 0x307,
    "diaeresis": 0x308, "abovering": 0x30A, "doubleacute": 0x30B,
    "caron": 0x30C, "cedilla": 0x327, "ogonek": 0x328, "iota": 0x345,
    "belowdot": 0x323, "hook": 0x309, "horn": 0x31B, "stroke": 0x338,
    "abovecomma": 0x313, "psili": 0x313, "abovereversedcomma": 0x314,
    "dasia": 0x314, "belowcomma": 0x326, "belowmacron": 0x331,
    "invertedbreve": 0x311, "doublegrave": 0x30F, "belowbreve": 0x32E,
    "belowtilde": 0x330, "belowcircumflex": 0x32D, "belowring": 0x325,
    "belowdiaeresis": 0x324,
}
# Dead keys that change the letter by other rules than a mark: no key.
NO_MARK = {"currency", "greek", "voiced_sound", "semivoiced_sound", "hamza"}
DEAD_BASE = 0xE000  # of a dead key: the private use area, mark - 0x300 above it
NOTHING = {"any", "none", "nosymbol", "voidsymbol"}
# Several characters from one key; a sheet has one, so these keys are empty.
EMPTY = re.compile(r"ISO_|Multi_key|Mode_switch|Shift_|Hangul|Henkan|Muhenkan|Eisu|Hiragana|Katakana|Zenkaku|KP_|Return|BackSpace|Delete|Super|Escape|Tab")

KEYS = {}
for i in range(1, 11):
    KEYS[f"AE{i:02}"] = 0x1D + i
KEYS.update({"AE11": 0x2D, "AE12": 0x2E, "AE13": 0x89})
for row, letters in (("AD", "qwertyuiop"), ("AC", "asdfghjkl"), ("AB", "zxcvbnm")):
    for i, c in enumerate(letters, 1):
        KEYS[f"{row}{i:02}"] = 4 + ord(c) - ord("a")
KEYS.update({"AD11": 0x2F, "AD12": 0x30, "AC10": 0x33, "AC11": 0x34, "AC12": 0x31, "BKSL": 0x31, "TLDE": 0x35, "AB08": 0x36, "AB09": 0x37, "AB10": 0x38, "AB11": 0x87, "LSGT": 0x64})
PLACES = [*range(0x04, 0x28), *range(0x2D, 0x39), 0x64, 0x87, 0x89]


def keysyms(path):
    """The character of every symbol; a symbol whose own line names none
    takes that of another with the same value (the older spellings)."""
    found, values = {}, {}
    for line in Path(path).read_text().splitlines():
        m = re.match(r"#define XK_(\w+)\s+(0x\w+)\s*(?:/\*[\s(<]*U\+([0-9A-Fa-f]+))?", line)
        if m:
            found[m[1]] = (int(m[2], 16), int(m[3], 16) if m[3] else None)
            if m[3]:
                values.setdefault(int(m[2], 16), int(m[3], 16))
    return {name: code or values[value] for name, (value, code) in found.items() if code or value in values}


class Database:
    def __init__(self, root, names):
        self.root, self.names, self.files = Path(root), names, {}

    def sections(self, name):
        if name not in self.files:
            text = re.sub(r"//[^\n]*|/\*.*?\*/", "", (self.root / name).read_text(errors="replace"), flags=re.S)
            found = {}
            for m in re.finditer(r'((?:\w+\s+)*)xkb_symbols\s+"([^"]+)"\s*\{', text):
                depth, at = 1, m.end()
                while depth:
                    depth += {"{": 1, "}": -1}.get(text[at], 0)
                    at += 1
                found[m[2]] = text[m.end():at - 1]
                if "default" in m[1].split():
                    found[None] = found[m[2]]
            found.setdefault(None, next(iter(found.values())))
            self.files[name] = found
        return self.files[name]

    def symbol(self, name):
        """The code a symbol types; None leaves the level as it was."""
        if name.lower() in NOTHING:
            return 0 if name.lower() != "any" else None
        if name.startswith("dead_"):
            kind = name[5:]
            if kind in DEAD:
                return DEAD_BASE + DEAD[kind] - 0x300
            if kind in NO_MARK or len(kind) == 1:
                return 0
            raise SystemExit(f"unknown dead key: {name}")
        if EMPTY.match(name):
            return 0
        if name in self.names:
            return self.names[name]
        m = re.fullmatch(r"U([0-9A-Fa-f]{3,6})", name) or re.fullmatch(r"0x0?100([0-9A-Fa-f]{4,5})", name)
        if m:
            return int(m[1], 16)
        if re.fullmatch(r"\d", name):
            return ord(name)
        raise SystemExit(f"unknown symbol: {name}")

    def keys(self, name, section):
        table = {}
        body = self.sections(name)[section]
        for m in re.finditer(r'(?:include\s+"([^"]+)")|key\s+<(\w+)>\s*\{([^}]*)\}', body):
            if m[1]:
                for part in m[1].split("+"):
                    part = part.split(":")[0]
                    inner = re.fullmatch(r"([\w/]+)(?:\(([^)]+)\))?", part)
                    if inner[1] in ("level3", "level5", "kpdl", "keypad", "eurosign", "rupeesign", "nbsp", "capslock", "shift"):
                        continue
                    for key, levels in self.keys(inner[1], inner[2]).items():
                        table[key] = merge(table.get(key), levels)
                continue
            if m[2] not in KEYS:
                continue
            rest = re.sub(r"(type|actions|repeat|virtualMods|overlay\d)\s*(\[[^\]]*\])?\s*=\s*(\[[^\]]*\]|\"[^\"]*\"|\w+)", "", m[3])
            lists = re.findall(r"(?:symbols\s*\[\w+\]\s*=\s*)?\[([^\[\]]*)\]", rest)
            if not lists:
                continue
            levels = [self.symbol(s.strip()) for s in lists[0].split(",") if s.strip()]
            table[m[2]] = merge(table.get(m[2]), levels[:4])
        return table


def merge(old, new):
    out = list(old or [0, 0, 0, 0])
    for i, code in enumerate(new):
        if code is not None:
            out[i] = code
    # A letter with only its small form still has a capital under Shift.
    if len(new) == 1 and new[0] and len(chr(new[0]).upper()) == 1:
        out[1] = ord(chr(new[0]).upper())
    return out


def main():
    root, header, out = sys.argv[1:]
    data = Database(root, keysyms(header))
    lines = []
    for code, title, file, section, method in SHEETS:
        table = data.keys(file, section)
        rows = {}
        for key, levels in table.items():
            rows.setdefault(KEYS[key], levels)
        for levels in rows.values():
            for i, v in enumerate(levels):
                if v > 0xFFFF:  # the table holds 16 bits
                    print(f"{code}: left out U+{v:X}", file=sys.stderr)
                    levels[i] = 0
                elif v and not DEAD_BASE <= v < DEAD_BASE + 0x100 and unicodedata.category(chr(v)) == "Cn":
                    print(f"{code}: left out U+{v:04X}, no character", file=sys.stderr)
                    levels[i] = 0
        letters = sum(any(levels) for levels in rows.values())
        print(f"{code}: {letters} keys, without", *(k for k in KEYS if k not in table and k not in ("AE13", "AB11", "AC12", "LSGT")), file=sys.stderr)
        if letters < 40:
            raise SystemExit(f"{code}: only {letters} keys")
        lines.append(f'    Sheet {{\n        code: "{code}",\n        name: "{title}",\n        method: {f"Some(Method::{method})" if method else "None"},\n        keys: [')
        for start in range(0, len(PLACES), 4):
            row = [rows.get(p, [0] * 4) for p in PLACES[start:start + 4]]
            lines.append("            " + " ".join("[" + ", ".join(f"0x{v:x}" if v else "0" for v in levels) + "]," for levels in row))
        lines.append("        ],\n    },")
    Path(out).write_text(HEAD.format(places=len(PLACES), sheets=len(SHEETS)) + "\n".join(lines) + "\n];\n")


HEAD = """//! Keyboard layouts, written by `scripts/build_key_layouts.py` from the X
//! keyboard configuration database: don't edit by hand (ADR-0451).
//!
//! Copyright 1996 by Joseph Moss
//! Copyright (C) 2002-2007 Free Software Foundation, Inc.
//! Copyright (C) Dmitry Golubev <lastguru@mail.ru>, 2003-2004
//! Copyright (C) 2004, Gregory Mokhin <mokhin@bog.msu.ru>
//! Copyright (C) 2006 Erdal Ronahî
//!
//! Permission to use, copy, modify, distribute, and sell this software and
//! its documentation for any purpose is hereby granted without fee, provided
//! that the above copyright notice appear in all copies and that both that
//! copyright notice and this permission notice appear in supporting
//! documentation, and that the name of the copyright holder(s) not be used
//! in advertising or publicity pertaining to distribution of the software
//! without specific, written prior permission. The copyright holder(s) makes
//! no representations about the suitability of this software for any
//! purpose. It is provided "as is" without express or implied warranty.
//!
//! THE COPYRIGHT HOLDER(S) DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS
//! SOFTWARE, INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS,
//! IN NO EVENT SHALL THE COPYRIGHT HOLDER(S) BE LIABLE FOR ANY SPECIAL,
//! INDIRECT OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM
//! LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE
//! OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
//! PERFORMANCE OF THIS SOFTWARE.

use crate::key_layouts::{{Method, Sheet}};

/// The keys of a sheet, in its order.
pub const KEYS: usize = {places};

#[rustfmt::skip]
pub static SHEETS: [Sheet; {sheets}] = [
"""

if __name__ == "__main__":
    main()
