#!/usr/bin/env python3
"""Make model/src/english_speech.bin: how English is said (ADR-0460).

    python3 scripts/build_english_speech.py CMUDICT EN_US_LM OUT

CMUDICT is cmudict/data/cmudict.dict of the Python package cmudict 1.1.3 (the
CMU Pronouncing Dictionary, Carnegie Mellon University, its licence is in
model/src/english_speech.LICENSE); EN_US_LM is model/en-us/en-us.lm.bin of
pocketsphinx 5.1.1, read only for which words are common. Needs numpy and
pocketsphinx. The result is checked in, so building WolfOS needs neither this
script nor the network.

For each letter there is a tree of questions on the four letters to each side
that ends in the sounds it stands for, learnt from the whole dictionary; and
the common words it says wrong are listed with the sounds they have.

Layout, little endian: "WSE1"; the number of classes (u16), nodes (u16 words,
u32), words (u16) and bytes of words (u32); 26 starts of trees (u32); the
classes, two bytes each, sounds in the order of PHONES from 1, bit 6 a vowel
with the main stress, bit 7 one with a lesser stress; the nodes; the words in
order, each its length, letters, number of sounds and sounds.
A node is 0x8000 + class, or a question: 27 * place + letter (0 for the end
of the word, places -4..-1, 1..4), then how many words after these two the
answer "no" is."""
import argparse
import collections
import hashlib
import math
from pathlib import Path
import struct

import numpy as np

CMUDICT_SHA256 = "81917843c7f44ce2b094ac63873c2c7a4cf802040792c455ba3ca406891c3d22"
PHONES = ("AA AE AH AO AW AY EH ER EY IH IY OW OY UH UW "
          "B CH D DH F G HH JH K L M N NG P R S SH T TH V W Y Z ZH").split()
PLACES = [-4, -3, -2, -1, 1, 2, 3, 4]
#: Common words looked through for ones to list.
COMMON = 12000


def code(phone):
    """A sound's byte."""
    stress = {"1": 0x40, "2": 0x80}.get(phone[-1], 0)
    return PHONES.index(phone.rstrip("012")) + 1 | stress


def read(path):
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != CMUDICT_SHA256:
        raise SystemExit("not the dictionary of cmudict 1.1.3")
    words = {}
    for line in data.decode("latin-1").splitlines():
        word, *phones = line.split("#")[0].split()
        if word.isascii() and word.isalpha():
            words.setdefault(word, [code(phone) for phone in phones])
    return words


def align(words):
    """The sounds of each letter, none to two: the likeliest split, learnt."""
    chance = collections.defaultdict(lambda: 1.0)
    result = {}
    for turn in range(8):
        counts = collections.Counter()
        for word, phones in words.items():
            sounds = [phone & 63 for phone in phones]
            n, m = len(word), len(sounds)
            if m > 2 * n:
                continue
            best = {0: (0.0, ())}
            for i, letter in enumerate(word):
                following = {}
                for at, (cost, path) in best.items():
                    for take in (0, 1, 2):
                        end = at + take
                        if end > m or m - end > 2 * (n - i - 1):
                            continue
                        piece = tuple(sounds[at:end])
                        price = chance[letter, piece] if turn else (0.6, 1.0, 0.1)[take]
                        total = cost - math.log(max(price, 1e-7))
                        if end not in following or total < following[end][0]:
                            following[end] = (total, path + (end,))
                best = following
            if m not in best:
                continue
            path = best[m][1]
            result[word] = path
            begin = 0
            for letter, end in zip(word, path):
                counts[letter, tuple(sounds[begin:end])] += 1
                begin = end
        totals = collections.Counter()
        for (letter, _), count in counts.items():
            totals[letter] += count
        chance = collections.defaultdict(float, {key: count / totals[key[0]] for key, count in counts.items()})
    return result


def tree(features, classes, count, least):
    """Nodes of the tree for these letters."""
    out = []

    def leaf(answers):
        out.append(0x8000 | int(np.argmax(np.bincount(answers, minlength=count))))

    def grow(rows):
        answers = classes[rows]
        kinds, local = np.unique(answers, return_inverse=True)
        if len(kinds) == 1 or len(rows) < 2 * least:
            return leaf(answers)
        total = np.bincount(local).astype(float)

        def bits(table):
            sums = table.sum(axis=-1, keepdims=True)
            with np.errstate(divide="ignore", invalid="ignore"):
                part = np.where(table > 0, table * np.log2(table / sums), 0.0)
            return -part.sum(axis=-1)

        best = (1e-9, None)
        for place in range(len(PLACES)):
            table = np.zeros((27, len(kinds)))
            np.add.at(table, (features[rows, place], local), 1.0)
            sizes = table.sum(axis=1)
            gain = bits(total[None, :])[0] - bits(table) - bits(total[None, :] - table)
            gain[(sizes < least) | (len(rows) - sizes < least)] = 0
            letter = int(np.argmax(gain))
            if gain[letter] > best[0]:
                best = (gain[letter], (place, letter))
        if best[1] is None or best[0] < 4.0:
            return leaf(answers)
        place, letter = best[1]
        yes = features[rows, place] == letter
        at = len(out)
        out.extend((27 * place + letter, 0))
        grow(rows[yes])
        # Both answers the same: no question.
        out[at + 1] = len(out) - at - 2
        if out[at + 1] > 0xffff:
            raise SystemExit("too large a tree")
        grow(rows[~yes])

    grow(np.arange(len(classes)))
    return out


def around(word):
    padded = "\0" * 4 + word + "\0" * 4
    return [[ord(padded[i + 4 + place]) - 96 if padded[i + 4 + place] != "\0" else 0 for place in PLACES] for i in range(len(word))]


def said(word, trees, pieces):
    sounds = []
    for letter, near in zip(word, around(word)):
        nodes = trees[ord(letter) - 97]
        at = 0
        while nodes[at] < 0x8000:
            place, wanted = divmod(nodes[at], 27)
            at += 2 if near[place] == wanted else 2 + nodes[at + 1]
        sounds += pieces[nodes[at] & 0x7fff]
    return sounds


def main():
    parser = argparse.ArgumentParser()
    for name in ("cmudict", "lm", "out"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--least", type=int, default=2)
    options = parser.parse_args()
    from pocketsphinx import Config, LogMath, NGramModel
    words = read(options.cmudict)
    split = align(words)
    seen = collections.Counter()
    rows = {letter: ([], []) for letter in range(26)}
    for word, path in split.items():
        begin = 0
        for letter, near, end in zip(word, around(word), path):
            piece = tuple(words[word][begin:end])
            seen[piece] += 1
            rows[ord(letter) - 97][0].append(near)
            rows[ord(letter) - 97][1].append(piece)
            begin = end
    pieces = [piece for piece, _ in seen.most_common()]
    number = {piece: n for n, piece in enumerate(pieces)}
    trees = [tree(np.array(near, dtype=np.int64), np.array([number[p] for p in answers]), len(pieces), options.least)
             for near, answers in rows.values()]
    lm = NGramModel(Config(), LogMath(), str(options.lm))
    common = sorted((w for w in words if len(w) < 32), key=lambda w: (-lm.prob([w]), w))[:COMMON]
    plain = lambda sounds: [sound & 63 for sound in sounds]
    right = sum(said(w, trees, pieces) == s for w, s in words.items())
    near = sum(plain(said(w, trees, pieces)) == plain(s) for w, s in words.items())
    listed = {w: words[w] for w in common if said(w, trees, pieces) != words[w]}
    nodes = [node for one in trees for node in one]
    starts, at = [], 0
    for one in trees:
        starts.append(at)
        at += len(one)
    entries = b"".join(bytes([len(w)]) + w.encode() + bytes([len(s)]) + bytes(s) for w, s in sorted(listed.items()))
    data = b"WSE1" + struct.pack("<HIHI", len(pieces), len(nodes), len(listed), len(entries))
    data += struct.pack("<26I", *starts)
    data += b"".join(bytes(piece) + bytes(2 - len(piece)) for piece in pieces)
    data += struct.pack(f"<{len(nodes)}H", *nodes) + entries
    options.out.write_bytes(data)
    print(f"{len(words)} words, {len(split)} split, {len(pieces)} classes, {len(nodes)} node words, "
          f"{right / len(words):.1%} right, {near / len(words):.1%} but for stress, {len(listed)} listed, {len(data)} bytes")


if __name__ == "__main__":
    main()
