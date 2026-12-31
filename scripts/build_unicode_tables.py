#!/usr/bin/env python3
"""Make model/src/unicode_tables.rs from the Unicode Character Database.

    python3 scripts/build_unicode_tables.py UCD_DIR OUT [ALIKE]

UCD_DIR holds the files of Unicode 15.1.0, as Ubuntu's `unicode-data`
15.1.0-1 has them. Each property is a sorted array of runs: the first
character of a run in the high 24 bits, its value in the low 8. ALIKE
(user/cocoa/src/alike.txt) gets a line for each character that is there only
for compatibility: itself, and what stands for the same."""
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
           "Georgian", "Han", "Hiragana", "Katakana", "Hangul", "Bopomofo", "Sinhala", "Khmer", "Myanmar", "Tibetan",
           "Syriac", "Mongolian"]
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

# What a character is in a syllable of the scripts below, as
# `model/src/syllables.rs` numbers it: the classes of the Universal Shaping
# Engine, then those of Khmer and Myanmar.
CLASSES = ["O", "B", "N", "GB", "CGJ", "ZWNJ", "WJ", "R", "CS", "SUB", "H", "HN", "IS", "HVM", "FAbv", "FBlw", "FPst",
           "MAbv", "MBlw", "MPst", "MPre", "CMAbv", "CMBlw", "VAbv", "VBlw", "VPst", "VPre", "VMAbv", "VMBlw", "VMPst",
           "VMPre", "FMAbv", "FMBlw", "FMPst",
           "X", "C", "V", "PLACEHOLDER", "Ra", "Robatic", "Xgroup", "Ygroup", "A", "As", "DB", "MH", "ML", "MR", "MW", "MY",
           "PT", "SM", "SMPst"]
SYLLABIC_BLOCKS = [range(0x0, 0x100), range(0x300, 0x370), range(0xd80, 0xe00), range(0xf00, 0x1000), range(0x1000, 0x10a0),
                   range(0x1780, 0x1800), range(0x1800, 0x18b0), range(0x19e0, 0x1a00), range(0x2000, 0x2070),
                   range(0x25c0, 0x2600), range(0xa9e0, 0xaa00), range(0xaa60, 0xaa80), range(0xfe00, 0xfe10),
                   range(0x11660, 0x11680), range(0x116d0, 0x11700)]
# Where shaping engines differ from the Unicode Character Database: what
# Microsoft's description of the Universal Shaping Engine and HarfBuzz have.
SYLLABIC_AS = {
    **dict.fromkeys([0xf00, 0xf01, 0xf04, 0xf05, 0xf06, 0x1800, 0x1807, 0x180a, *range(0x1820, 0x1879)], "Consonant"),
    **dict.fromkeys(range(0x1880, 0x1885), "Consonant_Placeholder"),
    **dict.fromkeys([0xf71, 0xf39, 0x1885, 0x1886, 0x18a9], "Nukta"),
    **dict.fromkeys([0xf86, 0xf87], "Tone_Mark"), 0xf7f: "Consonant_Dead",
    **dict.fromkeys([0xf18, 0xf19, 0xf3e, 0xf3f], "Vowel_Dependent")}
POSITIONAL_AS = {**dict.fromkeys([0xf72, 0xf7a, 0xf7b, 0xf7c, 0xf7d, 0xf80, 0x18a9], "Bottom"),
                 **dict.fromkeys([0xf74, 0x1885, 0x1886], "Top"), 0x103c: "Left"}
KHMER = {0x179a: "Ra", 0x17d9: "PLACEHOLDER", **dict.fromkeys([0x17c9, 0x17ca, 0x17cc], "Robatic"),
         **dict.fromkeys([0x17c6, 0x17cb, 0x17cd, 0x17ce, 0x17cf, 0x17d0, 0x17d1], "Xgroup"),
         **dict.fromkeys([0x17c7, 0x17c8, 0x17d3, 0x17dd], "Ygroup")}
MYANMAR = {0x104e: "C", 0x103a: "As", 0x103e: "MH", 0x1060: "ML", 0x103c: "MR", 0x104a: "PLACEHOLDER",
           **dict.fromkeys([0x1004, 0x101b, 0x105a], "Ra"), **dict.fromkeys([0x1032, 0x1036], "A"),
           **dict.fromkeys([0x103d, 0x1082], "MW"), **dict.fromkeys([0x103b, 0x105e, 0x105f], "MY"),
           **dict.fromkeys([0x1063, 0x1064, *range(0x1069, 0x106e), 0xaa7b], "PT"),
           **dict.fromkeys([0x1038, *range(0x1087, 0x108e), 0x108f, 0x109a, 0x109b, 0x109c], "SM")}
# Their other characters, by syllabic category.
BY_CATEGORY = {"Consonant": "C", "Consonant_Dead": "C", "Consonant_Head_Letter": "C", "Vowel": "V", "Vowel_Independent": "V",
               "Consonant_Placeholder": "PLACEHOLDER", "Number": "PLACEHOLDER", "Tone_Mark": "DB", "Nukta": "DB",
               "Invisible_Stacker": "H", "Virama": "H", "Bindu": "SM", "Visarga": "SM", "Syllable_Modifier": "SM"}


def universal(c, syllabic, positional, general, ignorable, joins):
    """A character's class in the Universal Shaping Engine."""
    def at(kind, **places):
        for name, those in places.items():
            if positional in those:
                return kind + name
        return "O"
    letter, mark = general == "Lo", general in ("Mn", "Mc", "Me")
    if c == 0xdca:
        return "HVM"
    if syllabic in ("Number", "Consonant", "Consonant_Head_Letter", "Tone_Letter", "Vowel_Independent") or joins and syllabic != "Joiner" \
            or letter and syllabic in ("Avagraha", "Bindu", "Consonant_Final", "Consonant_Medial", "Consonant_Subjoined", "Vowel", "Vowel_Dependent"):
        return "B"
    if syllabic == "Consonant_Placeholder" or c in (0x2015, 0x2022, 0x25fb, 0x25fc, 0x25fd, 0x25fe):
        return "GB"
    if syllabic == "Joiner" or ignorable and mark:
        return "CGJ"
    simple = {"Brahmi_Joining_Number": "N", "Consonant_Subjoined": "SUB", "Consonant_With_Stacker": "CS", "Virama": "H",
              "Number_Joiner": "HN", "Invisible_Stacker": "IS", "Non_Joiner": "ZWNJ", "Consonant_Preceding_Repha": "R",
              "Consonant_Prefixed": "R"}
    if syllabic in simple:
        return simple[syllabic]
    if syllabic in ("Consonant_Final", "Consonant_Succeeding_Repha"):
        return at("F", Abv=["Top"], Blw=["Bottom"], Pst=["Right"])
    if syllabic in ("Consonant_Medial", "Consonant_Initial_Postfixed"):
        return at("M", Abv=["Top"], Blw=["Bottom", "Bottom_And_Left", "Bottom_And_Right"], Pst=["Right"], Pre=["Left", "Top_And_Bottom_And_Left"])
    if syllabic in ("Nukta", "Gemination_Mark", "Consonant_Killer"):
        return at("CM", Abv=["Top"], Blw=["Bottom", "Overstruck"])
    if syllabic in ("Pure_Killer", "Vowel", "Vowel_Dependent"):
        return at("V", Abv=["Top", "Top_And_Bottom", "Top_And_Bottom_And_Right", "Top_And_Right"],
                  Blw=["Bottom", "Overstruck", "Bottom_And_Right"], Pst=["Right"],
                  Pre=["Left", "Top_And_Left", "Top_And_Left_And_Right", "Left_And_Right"])
    if syllabic in ("Tone_Mark", "Cantillation_Mark", "Register_Shifter", "Visarga", "Bindu"):
        return at("VM", Abv=["Top"], Blw=["Bottom", "Overstruck"], Pst=["Right"], Pre=["Left"])
    if syllabic == "Syllable_Modifier":
        return at("FM", Abv=["Top"], Blw=["Bottom"], Pst=["NA"])
    return "WJ" if general == "Cn" or ignorable and syllabic == "Other" else "O"


def of_syllables(syllabic, positional, general, ignorable, joining, scripts):
    table = bytearray(0x110000)
    for c in (c for block in SYLLABIC_BLOCKS for c in block):
        kind = SYLLABIC_AS.get(c) or SYLLABIC[syllabic[c]]
        place = POSITIONAL_AS.get(c) or POSITIONAL[positional[c]]
        script = SCRIPTS[scripts[c]]
        if script in ("Khmer", "Myanmar"):
            name = (KHMER if script == "Khmer" else MYANMAR).get(c) or BY_CATEGORY.get(kind, "X")
            if kind in ("Pure_Killer", "Vowel_Dependent", "Consonant_Killer") and name == "X":
                name = {"Left": "VPre", "Top": "VAbv", "Top_And_Left": "VAbv", "Bottom": "VBlw", "Top_And_Bottom": "VBlw",
                        "Top_And_Bottom_And_Left": "VBlw"}.get(place, "VPst")
            if name == "SM" and place == "NA":
                name = "SMPst"
        else:
            name = universal(c, kind, place, general.get(c, "Cn"), ignorable[c], JOINING[joining[c]] in "RDCL")
        table[c] = CLASSES.index(name)
    return table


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
    parser.add_argument("alike", type=Path, nargs="?")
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
    joining = prop(ucd / "extracted/DerivedJoiningType.txt", JOINING)
    emit(out, "JOINING", "Arabic joining types.", joining)
    scripts = prop(ucd / "Scripts.txt", SCRIPTS, SCRIPTS.index("Unknown"))
    emit(out, "SCRIPT", "Scripts, of those the desktop has a font for.", scripts)
    combining = bytearray(0x110000)
    decomposed, general, alike = {}, {}, []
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
        elif row[5]:
            alike.append("".join(chr(int(c, 16)) for c in [row[0], *row[5].split()[1:]]) + "\n")
    emit(out, "COMBINING", "Canonical combining classes.", combining)

    syllabic = prop(ucd / "IndicSyllabicCategory.txt", SYLLABIC)
    positional = prop(ucd / "IndicPositionalCategory.txt", POSITIONAL)
    ignorable = prop(ucd / "DerivedCoreProperties.txt", ["", "Default_Ignorable_Code_Point"])
    emit(out, "SYLLABLE", "What characters are in a syllable: see `crate::syllables`.",
         of_syllables(syllabic, positional, general, ignorable, joining, scripts))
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
    if args.alike:
        args.alike.write_text("".join(alike), encoding="utf-8")


if __name__ == "__main__":
    main()
