#!/usr/bin/env python3
"""Make model/src/unicode_tables.rs from the Unicode Character Database.

    python3 scripts/build_unicode_tables.py UCD_DIR OUT

UCD_DIR holds the files of Unicode 15.1.0, as Ubuntu's `unicode-data`
15.1.0-1 has them. Each property is a sorted array of runs: the first
character of a run in the high 24 bits, its value in the low 8."""
import argparse
from pathlib import Path

GRAPHEME = ["Other", "CR", "LF", "Control", "Extend", "ZWJ", "Regional_Indicator", "Prepend", "SpacingMark",
            "L", "V", "T", "LV", "LVT", "Extended_Pictographic"]
# Added to a grapheme class: the character's part in a conjunct (GB9c).
CONJUNCT = {"Linker": 0x20, "Consonant": 0x40, "Extend": 0x60}
BIDI = ["L", "R", "AL", "EN", "ES", "ET", "AN", "CS", "NSM", "BN", "B", "S", "WS", "ON",
        "LRE", "LRO", "RLE", "RLO", "PDF", "LRI", "RLI", "FSI", "PDI"]
JOINING = ["U", "R", "D", "C", "L", "T"]
SCRIPTS = ["Common", "Inherited", "Unknown", "Latin", "Greek", "Cyrillic", "Hebrew", "Arabic", "Devanagari", "Bengali",
           "Gurmukhi", "Gujarati", "Oriya", "Tamil", "Telugu", "Kannada", "Malayalam", "Thai", "Lao", "Armenian",
           "Georgian", "Han", "Hiragana", "Katakana", "Hangul", "Bopomofo"]
SYLLABIC = ["Other", "Bindu", "Visarga", "Avagraha", "Nukta", "Virama", "Vowel_Independent", "Vowel_Dependent",
            "Consonant", "Consonant_Dead", "Consonant_With_Stacker", "Consonant_Prefixed", "Consonant_Placeholder",
            "Cantillation_Mark", "Syllable_Modifier", "Gemination_Mark", "Number", "Vowel", "Pure_Killer",
            "Joiner", "Non_Joiner", "Consonant_Medial", "Consonant_Final", "Consonant_Subjoined", "Tone_Mark",
            "Invisible_Stacker", "Number_Joiner", "Brahmi_Joining_Number", "Register_Shifter", "Consonant_Killer",
            "Consonant_Preceding_Repha", "Consonant_Succeeding_Repha", "Consonant_Head_Letter", "Tone_Letter",
            "Modifying_Letter", "Consonant_Initial_Postfixed"]
POSITIONAL = ["NA", "Right", "Left", "Visual_Order_Left", "Left_And_Right", "Top", "Bottom", "Top_And_Bottom",
              "Top_And_Right", "Top_And_Left", "Top_And_Left_And_Right", "Bottom_And_Right", "Bottom_And_Left",
              "Top_And_Bottom_And_Right", "Top_And_Bottom_And_Left", "Overstruck"]
# The Indic scripts shaped here (ADR-0448), whose categories are kept.
INDIC = range(0x900, 0xd80)


def rows(path):
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.split("#")[0].strip()
        if line:
            yield [field.strip() for field in line.split(";")]


def span(text):
    first, _, last = text.partition("..")
    return range(int(first, 16), int(last or first, 16) + 1)


def prop(path, names, default=0, value=1):
    table = bytearray([default]) * 0x110000
    for row in rows(path):
        if len(row) > value and row[value] in names:
            for c in span(row[0]):
                table[c] = names.index(row[value])
    return table


def runs(table):
    out = []
    for c, v in enumerate(table):
        if not out or out[-1][1] != v:
            out.append((c, v))
    return out


def emit(out, name, doc, table):
    packed = [c << 8 | v for c, v in runs(table)]
    out.append(f"/// {doc}\npub static {name}: [u32; {len(packed)}] = [")
    for i in range(0, len(packed), 12):
        out.append("    " + ", ".join(f"{p:#x}" for p in packed[i:i + 12]) + ",")
    out.append("];\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ucd", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    ucd = args.ucd
    out = ["//! Properties of Unicode 15.1.0, made by scripts/build_unicode_tables.py from",
           "//! the Unicode Character Database. Don't edit.\n//!",
           "//! Copyright © 1991-2023 Unicode, Inc., used under the Unicode License",
           "//! (https://www.unicode.org/license.txt).\n"]

    grapheme = prop(ucd / "auxiliary/GraphemeBreakProperty.txt", GRAPHEME)
    for row in rows(ucd / "emoji/emoji-data.txt"):
        if row[1] == "Extended_Pictographic":
            for c in span(row[0]):
                grapheme[c] = grapheme[c] or GRAPHEME.index("Extended_Pictographic")
    for row in rows(ucd / "DerivedCoreProperties.txt"):
        if row[1] == "InCB":
            for c in span(row[0]):
                grapheme[c] |= CONJUNCT[row[2]]
    emit(out, "GRAPHEME", "Grapheme cluster break classes, with the part in a conjunct in bits 5 and 6.", grapheme)

    bidi = prop(ucd / "extracted/DerivedBidiClass.txt", BIDI)
    # What unassigned characters are, from the file's own header.
    assigned = bytearray(0x110000)
    for row in rows(ucd / "extracted/DerivedGeneralCategory.txt"):
        if row[1] != "Cn":
            for c in span(row[0]):
                assigned[c] = 1
    names = {"Left_To_Right": "L", "Right_To_Left": "R", "Arabic_Letter": "AL", "European_Terminator": "ET"}
    for line in (ucd / "extracted/DerivedBidiClass.txt").read_text().splitlines():
        if line.startswith("# @missing:"):
            where, name = [part.strip() for part in line[len("# @missing:"):].split(";")]
            for c in span(where):
                if not assigned[c] and bidi[c] != BIDI.index("BN"):
                    bidi[c] = BIDI.index(names[name])
    emit(out, "BIDI", "Bidirectional classes.", bidi)
    emit(out, "JOINING", "Arabic joining types.", prop(ucd / "extracted/DerivedJoiningType.txt", JOINING))
    emit(out, "SCRIPT", "Scripts, of those the desktop has a font for.",
         prop(ucd / "Scripts.txt", SCRIPTS, SCRIPTS.index("Unknown")))
    combining = bytearray(0x110000)
    decomposed, general = {}, {}
    first = None
    for row in rows(ucd / "UnicodeData.txt"):
        # A large block has a row for its first character and its last.
        if row[1].endswith(", First>"):
            first = int(row[0], 16)
        elif row[1].endswith(", Last>"):
            general.update((c, row[2]) for c in range(first, int(row[0], 16)))
        combining[int(row[0], 16)] = int(row[3])
        general[int(row[0], 16)] = row[2]
        if row[5] and not row[5].startswith("<"):
            decomposed[int(row[0], 16)] = [int(c, 16) for c in row[5].split()]
    emit(out, "COMBINING", "Canonical combining classes.", combining)

    syllabic = prop(ucd / "IndicSyllabicCategory.txt", SYLLABIC)
    positional = prop(ucd / "IndicPositionalCategory.txt", POSITIONAL)
    pairs = [syllabic[c] << 8 | positional[c] for c in INDIC]
    out.append("/// Indic syllabic category, high byte, and positional category of U+0900 to")
    out.append(f"/// U+0D7F.\npub static INDIC: [u16; {len(pairs)}] = [")
    for i in range(0, len(pairs), 16):
        out.append("    " + ", ".join(f"{p:#x}" for p in pairs[i:i + 16]) + ",")
    out.append("];\n")

    mirror = [(int(r[0], 16), int(r[1], 16)) for r in rows(ucd / "BidiMirroring.txt")]
    out.append(f"/// Characters and what they look like from the other side.\npub static MIRROR: [(u16, u16); {len(mirror)}] = [")
    for i in range(0, len(mirror), 8):
        out.append("    " + ", ".join(f"({a:#x}, {b:#x})" for a, b in mirror[i:i + 8]) + ",")
    out.append("];\n")
    brackets = [(int(r[0], 16), int(r[1], 16), r[2] == "o") for r in rows(ucd / "BidiBrackets.txt")]
    out.append(f"/// Brackets, the other of their pair, and whether they open one.\npub static BRACKETS: [(u16, u16, bool); {len(brackets)}] = [")
    for i in range(0, len(brackets), 6):
        out.append("    " + ", ".join(f"({a:#x}, {b:#x}, {str(o).lower()})" for a, b, o in brackets[i:i + 6]) + ",")
    out.append("];\n")

    excluded = {int(r[0], 16) for r in rows(ucd / "CompositionExclusions.txt")}
    composed = sorted((d[0], d[1], c) for c, d in decomposed.items()
                      if len(d) == 2 and c not in excluded and max(c, *d) < 0x10000
                      and not combining[c] and not combining[d[0]])
    out.append(f"/// First, second and what the two compose to, sorted.\npub static COMPOSE: [(u16, u16, u16); {len(composed)}] = [")
    for i in range(0, len(composed), 6):
        out.append("    " + ", ".join(f"({a:#x}, {b:#x}, {c:#x})" for a, b, c in composed[i:i + 6]) + ",")
    out.append("];\n")
    parts = sorted((c, d[0], d[1] if len(d) == 2 else 0) for c, d in decomposed.items() if max(c, *d) < 0x10000)
    out.append(f"/// What characters canonically are: one other, or two.\npub static DECOMPOSE: [(u16, u16, u16); {len(parts)}] = [")
    for i in range(0, len(parts), 6):
        out.append("    " + ", ".join(f"({a:#x}, {b:#x}, {c:#x})" for a, b, c in parts[i:i + 6]) + ",")
    out.append("];\n")
    # The few beyond U+FFFF apart, so the others stay small.
    high = sorted((d[0], d[1], c) for c, d in decomposed.items()
                  if len(d) == 2 and c not in excluded and max(c, *d) >= 0x10000
                  and not combining[c] and not combining[d[0]])
    parts = sorted((c, d[0], d[1] if len(d) == 2 else 0) for c, d in decomposed.items() if max(c, *d) >= 0x10000)
    for name, doc, table in [("COMPOSE_HIGH", "`COMPOSE` for characters beyond U+FFFF.", high),
                             ("DECOMPOSE_HIGH", "`DECOMPOSE` for characters beyond U+FFFF.", parts)]:
        out.append(f"/// {doc}\npub static {name}: [(u32, u32, u32); {len(table)}] = [")
        for i in range(0, len(table), 6):
            out.append("    " + ", ".join(f"({a:#x}, {b:#x}, {c:#x})" for a, b, c in table[i:i + 6]) + ",")
        out.append("];\n")
    emit(out, "ASSIGNED", "Characters that are assigned, and not for private use.",
         bytearray(general.get(c, "Cn") not in ("Cn", "Co", "Cs") for c in range(0x110000)))
    marks = bytearray(general.get(c, "") in ("Mn", "Me", "Mc") for c in range(0x110000))
    emit(out, "MARK", "Whether a character is a mark.", marks)
    wide = prop(ucd / "EastAsianWidth.txt", ["N", "W", "F"])
    emit(out, "WIDE", "Whether a character is as wide as an ideograph.", bytearray(map(bool, wide)))
    args.out.write_text("\n".join(out), encoding="utf-8")


if __name__ == "__main__":
    main()
