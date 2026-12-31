#!/usr/bin/env python3
"""Make boot/wolf-fonts.ttc, the fonts WolfOS starts with (ADR-0447).

    python3 scripts/build_font_resource.py NOTO_CORE_DIR NOTO_CJK_DIR NOTO_EMOJI NOTO_MONO_DIR OUT

The directories hold the files of Ubuntu's fonts-noto-core 20201225-2,
fonts-noto-cjk 20230817+repack1-3 and fonts-noto-mono 20201225-2; NOTO_EMOJI is the file
files/noto-emoji-emoji-400-normal.woff2 of the npm package
@fontsource/noto-emoji 6.0.0. Needs fontTools, with cu2qu, and brotli. The result is a TrueType collection: outlines, `cmap`,
metrics and layout tables only, in 256 units to an em, without hints, names
apart from the licence's, or variations. It is checked in, so that building
WolfOS needs neither this script nor the network."""
import argparse
import hashlib
from pathlib import Path

from fontTools import subset
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.scaleUpem import scale_upem
from fontTools.ttLib.ttCollection import TTCollection

UNITS = 256
# File, and the characters taken from it. The first font with a character has
# it, so the order is the fallback order.
CORE = [
    ("NotoSans-Regular.ttf", [(0x20, 0x7e), (0xa0, 0x24f), (0x250, 0x2ff), (0x300, 0x36f), (0x370, 0x52f),
                              (0x1e00, 0x1fff), (0x2000, 0x206f), (0x2070, 0x209f), (0x20a0, 0x20cf),
                              (0x20d0, 0x20ff), (0x2100, 0x218f), (0x1ab0, 0x1aff), (0x1c80, 0x1c8f), (0x1d00, 0x1dff), (0x2c60, 0x2c7f),
                              (0x2de0, 0x2dff), (0x2e00, 0x2e7f), (0xa640, 0xa69f), (0xa700, 0xa7ff), (0xab30, 0xab6f),
                              (0xfb00, 0xfb06), (0xfe00, 0xfe0f), (0xfe20, 0xfe2f), (0xfffc, 0xfffd)]),
    ("NotoSansHebrew-Regular.ttf", [(0x590, 0x5ff), (0xfb1d, 0xfb4f)]),
    ("NotoSansArabic-Regular.ttf", [(0x600, 0x6ff), (0x750, 0x77f), (0x8a0, 0x8ff), (0xfb50, 0xfdff), (0xfe70, 0xfefc)]),
    ("NotoSansDevanagari-Regular.ttf", [(0x900, 0x97f), (0x1cd0, 0x1cff), (0x200c, 0x200d), (0x25cc, 0x25cc), (0xa8e0, 0xa8ff)]),
    ("NotoSansBengali-Regular.ttf", [(0x980, 0x9ff), (0x200c, 0x200d), (0x25cc, 0x25cc), (0x964, 0x965)]),
    ("NotoSansGurmukhi-Regular.ttf", [(0xa00, 0xa7f), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansGujarati-Regular.ttf", [(0xa80, 0xaff), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansOriya-Regular.ttf", [(0xb00, 0xb7f), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansTamil-Regular.ttf", [(0xb80, 0xbff), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansTelugu-Regular.ttf", [(0xc00, 0xc7f), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansKannada-Regular.ttf", [(0xc80, 0xcff), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansMalayalam-Regular.ttf", [(0xd00, 0xd7f), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansThai-Regular.ttf", [(0xe00, 0xe7f)]),
    ("NotoSansLao-Regular.ttf", [(0xe80, 0xeff)]),
    ("NotoSansArmenian-Regular.ttf", [(0x530, 0x58f)]),
    ("NotoSansGeorgian-Regular.ttf", [(0x10a0, 0x10ff), (0x1c90, 0x1cbf), (0x2d00, 0x2d2f)]),
    ("NotoSansEthiopic-Regular.ttf", [(0x1200, 0x139f), (0x2d80, 0x2ddf)]),
    ("NotoSansCherokee-Regular.ttf", [(0x13a0, 0x13ff), (0xab70, 0xabbf)]),
    ("NotoSansSinhala-Regular.ttf", [(0xd80, 0xdff), (0x200c, 0x200d), (0x25cc, 0x25cc), (0x111e0, 0x111ff)]),
    ("NotoSansKhmer-Regular.ttf", [(0x1780, 0x17ff), (0x19e0, 0x19ff), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansMyanmar-Regular.ttf", [(0x1000, 0x109f), (0xa9e0, 0xa9ff), (0xaa60, 0xaa7f), (0x200c, 0x200d), (0x25cc, 0x25cc), (0xfe00, 0xfe00)]),
    ("NotoSerifTibetan-Regular.ttf", [(0xf00, 0xfff), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansSyriac-Regular.ttf", [(0x700, 0x74f), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansMongolian-Regular.ttf", [(0x1800, 0x18af), (0x200c, 0x200d), (0x25cc, 0x25cc)]),
    ("NotoSansMath-Regular.ttf", [(0x20d0, 0x20ff), (0x1d400, 0x1d7ff), (0x2190, 0x23ff), (0x27c0, 0x27ff), (0x2900, 0x2bff)]),
    ("NotoSansSymbols-Regular.ttf", [(0x20d0, 0x20ff), (0x2150, 0x23ff), (0x2460, 0x24ff), (0x2600, 0x27bf), (0x1f100, 0x1f1ff), (0x1f540, 0x1f54f), (0x1f700, 0x1f77f)]),
    ("NotoSansSymbols2-Regular.ttf", [(0x2150, 0x23ff), (0x2400, 0x245f), (0x2500, 0x25ff), (0x2600, 0x27bf), (0x2800, 0x28ff), (0x2b00, 0x2bff), (0x1f000, 0x1fbff)]),
    ("NotoMusic-Regular.ttf", [(0x1d100, 0x1d1ff)]),
]
# These have older pictures of some emoji: theirs are left out.
SYMBOLS = {"NotoSansSymbols-Regular.ttf", "NotoSansSymbols2-Regular.ttf"}
CJK = ("NotoSansCJK-Regular.ttc", 2, [
    (0x1100, 0x11ff), (0x2e80, 0x2fff), (0x2460, 0x24ff), (0x3000, 0x30ff), (0x3100, 0x33ff),
    (0x4e00, 0x9fff), (0xac00, 0xd7a3), (0xf900, 0xfaff), (0xfe10, 0xfe1f), (0xfe30, 0xfe6f), (0xff00, 0xffef), (0x1f200, 0x1f2ff),
])
# WolfTerminal's letters, all as wide (ADR-0621). The last font of the file, so
# that no other text falls back to it.
MONO = ("NotoSansMono-Regular.ttf", [
    (0x20, 0x7e), (0xa0, 0x24f), (0x2b0, 0x2ff), (0x370, 0x3ff), (0x400, 0x52f), (0x1e00, 0x1eff), (0x2010, 0x2027), (0x2030, 0x203a),
    (0x20a0, 0x20bf), (0x2100, 0x214f), (0x2190, 0x21ff), (0x2200, 0x22ff), (0x2300, 0x23ff), (0x2500, 0x25ff), (0x2713, 0x2718), (0xfffd, 0xfffd),
])
TABLES = {"head", "hhea", "maxp", "hmtx", "cmap", "loca", "glyf", "GDEF", "GSUB", "GPOS", "name"}
# OS/2 and post are absent: nothing here reads them.


def characters(ranges):
    return [c for first, last in ranges for c in range(first, last + 1)]


def cut(font, ranges, layout, without=frozenset()):
    options = subset.Options()
    options.hinting = False
    options.notdef_outline = True
    options.glyph_names = False
    options.layout_features = ["*"] if layout else []
    options.name_IDs = [0, 13, 14]
    options.drop_tables += ["DSIG", "STAT", "fvar", "gvar", "avar", "HVAR", "MVAR", "vhea", "vmtx", "VORG", "BASE", "JSTF", "MATH"]
    maker = subset.Subsetter(options)
    maker.populate(unicodes=[c for c in characters(ranges) if c not in without])
    maker.subset(font)


def quadratic(font):
    """Replace CFF outlines by TrueType ones, off by at most one unit in
    UNITS."""
    glyphs, order = font.getGlyphSet(), font.getGlyphOrder()
    made = {}
    for name in order:
        pen = TTGlyphPen(None)
        glyphs[name].draw(Cu2QuPen(pen, font["head"].unitsPerEm / UNITS, reverse_direction=True))
        made[name] = pen.glyph()
    del font["CFF "]
    if "VORG" in font:
        del font["VORG"]
    font["loca"] = newTable("loca")
    glyf = font["glyf"] = newTable("glyf")
    glyf.glyphOrder, glyf.glyphs = order, made
    maxp = font["maxp"]
    maxp.tableVersion = 0x00010000
    for field in ("maxZones maxTwilightPoints maxStorage maxFunctionDefs maxInstructionDefs maxStackElements "
                  "maxSizeOfInstructions maxComponentElements").split():
        setattr(maxp, field, int(field == "maxZones"))
    font.sfntVersion = "\0\1\0\0"
    font["head"].glyphDataFormat = 0


def finish(font):
    scale_upem(font, UNITS)
    for tag in list(font.keys()):
        if tag not in TABLES and tag != "GlyphOrder":
            del font[tag]
    font["head"].modified = font["head"].created = 0
    font.recalcTimestamp = False
    return font


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("core", type=Path)
    parser.add_argument("cjk", type=Path)
    parser.add_argument("emoji", type=Path)
    parser.add_argument("mono", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    fonts = []
    emoji = TTFont(args.emoji)
    pictures = {c for c in emoji.getBestCmap() if c >= 0x1f000}
    for name, ranges in CORE:
        font = TTFont(args.core / name)
        cut(font, ranges, True, pictures if name in SYMBOLS else frozenset())
        fonts.append(finish(font))
        print(name, len(font.getGlyphOrder()))
    # Pictures made of several, such as families, flags and keys, are ligatures.
    cut(emoji, [(0x23, 0x23), (0x2a, 0x2a), (0x30, 0x39), (0x200d, 0x200d), (0x20e3, 0x20e3), (0x2100, 0x3300), (0xfe0f, 0xfe0f), (0x1f000, 0x1faff), (0xe0020, 0xe007f)], True)
    emoji.flavor = None
    fonts.append(finish(emoji))
    print("NotoEmoji", len(emoji.getGlyphOrder()))
    name, index, ranges = CJK
    font = TTFont(args.cjk / name, fontNumber=index)
    cut(font, ranges, False)
    quadratic(font)
    fonts.append(finish(font))
    print(name, len(font.getGlyphOrder()))
    name, ranges = MONO
    font = TTFont(args.mono / name)
    cut(font, ranges, False)
    fonts.append(finish(font))
    print(name, len(font.getGlyphOrder()))
    collection = TTCollection()
    collection.fonts = fonts
    collection.save(args.out, shareTables=False)
    data = args.out.read_bytes()
    print(f"{args.out}: {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}")


if __name__ == "__main__":
    main()
