#!/usr/bin/env python3
"""Write the word lists the input methods choose from (ADR-0452).

    build_word_resource.py FONTS JIEBA_DICT PHRASES_JSON PINYIN_JSON NAIST_CSV NAIST_MATRIX OUT

FONTS       boot/wolf-fonts.ttc: only words the fonts can show are kept
JIEBA_DICT  jieba's dict.txt (MIT): Chinese words and how often they occur
PHRASES_JSON, PINYIN_JSON  pypinyin's readings (MIT)
NAIST_CSV   naist-jdic.csv as UTF-8 (BSD): Japanese words, readings, costs
NAIST_MATRIX  its matrix.bin: the cost of one kind of word after another

The file: "WOLFWRD1"; then for each of the two lists (Chinese, Japanese)
four little-endian u32 — the offset of its index, the number of blocks,
the end of its records, the offset of its table of costs. An index is one
u32 a block: the offset of its first record; a block is BLOCK records, the
last one maybe fewer. A record is the key's length and bytes, the word's
length and UTF-8 bytes, its kind, a byte, and its cost as i16, lower for a
likelier word; records are in the order of their keys, and of their costs
under one key. A table of costs is the number of kinds as a u32, and for
each kind a row of i16: what a word of each kind costs after it; kind 0 is
the text's beginning and end. A Chinese key is pinyin
letters without tones, v for ü; a Japanese one is a byte a kana, from 1
for U+3041, with 0x57 for the long mark. The last 16 bytes are
"WOLFWRDS" and the file's length as a u64, so that the lists can be read
from behind the fonts in one file.
"""

import collections
import json
import math
import struct
import sys
import unicodedata

import numpy

BLOCK = 32
KINDS = 256
CHINESE, JAPANESE = 90_000, 130_000


def shown(path):
    from fontTools.ttLib import TTCollection
    codes = set()
    for font in TTCollection(path).fonts:
        codes |= set(font.getBestCmap())
    return codes


def letters(syllable):
    plain = unicodedata.normalize("NFD", syllable.replace("ü", "v").replace("ǖ", "v").replace("ǘ", "v").replace("ǚ", "v").replace("ǜ", "v").replace("ê", "e"))
    return "".join(c for c in plain if "a" <= c <= "z")


def chinese(codes, dictionary, phrases, characters):
    readings = {k: [r[0] for r in v] for k, v in json.load(open(phrases, encoding="utf-8")).items()}
    single = {chr(int(k)): v.split(",") for k, v in json.load(open(characters, encoding="utf-8")).items()}
    words = []
    for line in open(dictionary, encoding="utf-8"):
        word, count, *_ = line.split(" ")
        words.append((int(count), word))
    total = sum(count for count, _ in words)
    counted = {word: count for count, word in words}
    found = {}

    def add(key, word, count):
        # The 1000 is for being one more word: few long ones are likelier.
        cost = min(32767, 1000 + round(1000 * math.log(total / max(count, 0.02))))
        if key and len(key) <= 40 and found.get((key, word), 65536) > cost:
            found[key, word] = cost

    for word, sounds in single.items():
        if ord(word) not in codes or not ("一" <= word <= "鿿" or word == "〇"):
            continue
        # Readings are listed the commonest first; later ones are rarer.
        for i, sound in enumerate(sounds):
            add(letters(sound), word, counted.get(word, 0.2) / (64 if i else 1))
    for count, word in sorted(words, reverse=True):
        if len(found) >= CHINESE:
            break
        if len(word) < 2 or not all("一" <= c <= "鿿" and ord(c) in codes and c in single for c in word):
            continue
        sounds = readings.get(word) or [single[c][0] for c in word]
        add("".join(map(letters, sounds)), word, count)
    return [(key.encode(), word, cost, 1) for (key, word), cost in found.items()], numpy.zeros((2, 2), int)


def grouped(costs, weight):
    """The dictionary's kinds of words, over a thousand, as KINDS groups of
    kinds that cost much the same before and after others: the group of
    each kind, and what the groups cost after each other. By k-means, from
    the kinds furthest apart; the same every time."""
    places = numpy.concatenate([costs, costs.T], axis=1).astype(float)
    middles = [int(weight[1:].argmax()) + 1]
    far = ((places - places[middles[0]]) ** 2).sum(1)
    for _ in range(KINDS - 2):
        middles.append(int((far * numpy.sqrt(weight))[1:].argmax()) + 1)
        far = numpy.minimum(far, ((places - places[middles[-1]]) ** 2).sum(1))
    centre = places[middles]
    for _ in range(40):
        away = (places ** 2).sum(1)[:, None] - 2 * places @ centre.T + (centre ** 2).sum(1)
        group = away.argmin(1)
        for g in range(KINDS - 1):
            if (mine := group == g).any() and weight[mine].sum() > 0:
                centre[g] = (places[mine] * weight[mine, None]).sum(0) / weight[mine].sum()
    group += 1
    group[0] = 0  # the beginning and end are a kind by themselves
    member = numpy.zeros((KINDS, len(group)))
    member[group, numpy.arange(len(group))] = weight + 1e-9
    member /= member.sum(1, keepdims=True).clip(1e-30)
    return group, numpy.rint(member @ costs @ member.T).astype(int)


def japanese(codes, table, matrix):
    raw = open(matrix, "rb").read()
    lefts, rights = struct.unpack_from("<2H", raw)
    # after[r, l]: what a word of kind l costs after one of kind r.
    after = numpy.frombuffer(raw, "<i2", offset=4).reshape(rights, lefts).T
    rows, weight = [], numpy.zeros(lefts)
    for line in open(table, encoding="utf-8"):
        field = line.rstrip("\n").split(",")
        if field[0].startswith('"'):
            continue  # a comma, quoted
        word, kind_id, cost, kind, sub, reading = field[0], int(field[1]), int(field[3]), field[4], field[5], field[11]
        if field[1] != field[2]:
            raise SystemExit(f"{word}: two kinds in one word")
        weight[kind_id] += 1
        if kind in ("記号", "フィラー") or len(word) > 12 or len(reading) > 24:
            continue
        key = []
        for c in reading:
            if "ァ" <= c <= "ヶ":
                key.append(ord(c) - 0x30A0)
            elif c == "ー":
                key.append(0x57)
            else:
                break
        if not key or len(key) != len(reading):
            continue
        if not all(ord(c) in codes and (c in "々ー" or "ぁ" <= c <= "ヶ" or "一" <= c <= "鿿") for c in word):
            continue
        rows.append((bytes(key), word, cost, kind_id, (kind, field[10])))
    # Particles and endings are few and in every sentence, nouns are many.
    weight = numpy.sqrt(weight)
    weight[0] = weight.max()
    group, costs = grouped(after, weight)
    # A word its makers never met in their texts has the usual cost of its
    # kind; one they did costs less, and with it every form of the word.
    usual = collections.defaultdict(collections.Counter)
    for _, _, cost, k, _ in rows:
        usual[k][cost] += 1
    small = {k for k, seen in usual.items() if sum(seen.values()) < 40}
    usual = {k: seen.most_common(1)[0][0] for k, seen in usual.items()}
    met = {name for _, _, cost, k, name in rows if k in small or cost < usual[k]}
    # Any word can be written in katakana, for effect; a reading with a
    # common word in other letters rarely means that.
    katakana = lambda word: all("ァ" <= c <= "ヶ" or c == "ー" for c in word)
    other = {key for key, word, _, _, name in rows if name in met and not katakana(word) and name[0] != "固有名詞"}
    # What a word of a kind costs in a middling place, to order words by
    # themselves and to choose which to keep.
    share = weight / weight.sum()
    alone = (share @ after + after @ share) / 2
    found = {}
    for key, word, cost, kind_id, name in rows:
        rare = 2500 * (name not in met) + 3000 * (katakana(word) and key in other)
        at = (key, word, int(group[kind_id]))
        rank = cost + alone[kind_id]
        if at not in found or found[at][0] > rank:
            found[at] = (rank, cost, rare)
    order = sorted(found.items(), key=lambda e: (e[1][2], e[1][0]))[:JAPANESE]
    return [(key, word, min(32767, cost + rare), kind, rank + rare) for (key, word, kind), (rank, cost, rare) in order], costs


def main():
    fonts, dictionary, phrases, characters, table, matrix, out = sys.argv[1:]
    codes = shown(fonts)
    lists = [chinese(codes, dictionary, phrases, characters), japanese(codes, table, matrix)]
    body, heads = bytearray(8 + 16 * len(lists)), []
    for entries, costs in lists:
        entries.sort(key=lambda e: (e[0], e[-1] if len(e) > 4 else e[2], e[1]))
        blocks = []
        for i, (key, word, cost, kind, *_) in enumerate(entries):
            if i % BLOCK == 0:
                blocks.append(len(body))
            word = word.encode()
            body += bytes([len(key)]) + key + bytes([len(word)]) + word + struct.pack("<Bh", kind, cost)
        end = len(body)
        body += bytes(-len(body) % 4)
        index = len(body)
        body += struct.pack(f"<{len(blocks)}I", *blocks)
        heads.append((index, len(blocks), end, len(body)))
        body += struct.pack("<I", len(costs)) + costs.astype("<i2").tobytes()
        print(f"{len(entries)} words, {end - blocks[0]} bytes")
    body[:8] = b"WOLFWRD1"
    for i, head in enumerate(heads):
        struct.pack_into("<4I", body, 8 + 16 * i, *head)
    body += b"WOLFWRDS" + struct.pack("<Q", len(body) + 16)
    open(out, "wb").write(body)
    print(f"{len(body)} bytes")


if __name__ == "__main__":
    main()
