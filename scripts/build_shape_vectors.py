#!/usr/bin/env python3
"""Make model/tests/shaping.txt: what HarfBuzz makes of words of each script
with the fonts in boot/wolf-fonts.ttc (ADR-0448).

    python3 scripts/build_shape_vectors.py boot/wolf-fonts.ttc OUT [COUNT [SEED]]

The one checked in is of 150 and 7. Needs uharfbuzz. COUNT made-up words of each script join the real ones."""
import random
import sys

import uharfbuzz as hb

# Script: the character its font is found by, real words, and what made-up
# words are of: starts (letters) and what may follow, by weight.
VIRAMAS = {"Devanagari": 0x94d, "Bengali": 0x9cd, "Gurmukhi": 0xa4d, "Gujarati": 0xacd, "Tamil": 0xbcd, "Oriya": 0xb4d,
           "Telugu": 0xc4d, "Kannada": 0xccd, "Malayalam": 0xd4d}
WORDS = {
    "Latin": "WolfOS fi\u0301 office e\u0323\u0301 a\u0308 AVATAR Türkçe İstanbul ğüşöçı naïve q\u0303 o\u0302\u0301",
    "Hebrew": "שלום עולם בְּרֵאשִׁית בָּרָא אֱלֹהִים אֵת הַשָּׁמַיִם וְאֵת הָאָרֶץ שׂ שּׁ לֹא יְרוּשָׁלַ͏ִם צ׳ארלס כּ",
    "Arabic": "السلام عليكم ورحمة الله وبركاته بِسْمِ ٱللَّهِ ٱلرَّحْمَٰنِ ٱلرَّحِيمِ مرحبا بالعالم لا إله إلا آلأإ فارسی گچپژ اردو ہے ٹڈڑ ں "
              "۱۲۳ ١٢٣ كتاب المملكة شيء مسؤول رئيس نظّم مُحَمَّدٌ لله اللّٰه می‌خواهم ب‍ ‍ب",
    "Devanagari": "नमस्ते दुनिया हिन्दी क्षत्रिय ज्ञान श्री कर्म र्कि प्रार्थना राष्ट्र विद्यार्थी द्ध द्व ट्ट ह्म कृष्ण संस्कृत ऑफ़िस ड़ ढ़ क्‍ष क्‌ष र्‍य शक्ति "
                  "स्त्री ऊँ र्द्वि मूर्त्ति क़लम ग़ज़ल ट्रेन अँधेरा दुःख १२३ आर्त्त अा आॅ उु एे र्इ ा ॐा क\ufe00ि",
    "Bengali": "বাংলা নমস্কার কৃষ্ণ ক্ষমা জ্ঞান র্কে প্রার্থনা রাষ্ট্র বিদ্যুৎ কো কৌ স্ত্রী ড় ঢ় য় ব্যাঙ্ক সর্ব র্যা র‍্যা চাঁদ দুঃখ ১২৩ উজ্জ্বল অা ঋৃ ঌৢ",
    "Gurmukhi": "ਪੰਜਾਬੀ ਸਤਿ ਸ੍ਰੀ ਅਕਾਲ ਪ੍ਰੇਮ ਗੁਰੂ ਖ਼ਾਲਸਾ ਸ੍ਵੈ ਪੱਕਾ ਸਿੰਘ ਦ੍ਵਾਰ ਪੜ੍ਹ ਉਹਨਾਂ ਜ਼ਿੰਦਗੀ ੧੨੩ ਅਾ ੲੀ ੳੁ ਖਁੀ ਆਃੀ",
    "Gujarati": "ગુજરાતી નમસ્તે ક્ષમા જ્ઞાન શ્રી કર્મ પ્રાર્થના રાષ્ટ્ર વિદ્યાર્થી દ્ધ કૃષ્ણ ઑફિસ હ્મ ત્ત્વ ર્કિ ૧૨૩ અા અો કઃૻ હ્ૻ શેૻ",
    "Oriya": "ଓଡ଼ିଆ ନମସ୍କାର ବିଶ୍ୱ କ୍ଷମା ଜ୍ଞାନ ଶ୍ରୀ କର୍ମ ପ୍ରାର୍ଥନା ରାଷ୍ଟ୍ର ବିଦ୍ୟାର୍ଥୀ କୃଷ୍ଣ ସ୍ତ୍ରୀ କୋ କୌ କୈ ଙ୍କ ଞ୍ଚ ଣ୍ଡ ୧୨୩ ଅା ଏୗ ଓୗ",
    "Tamil": "தமிழ் வணக்கம் உலகம் ஸ்ரீ க்ஷ கொ கோ கௌ பூ ணை நீர் யாழ்ப்பாணம் ஃபேஸ்புக் ௧௨௩ அூ",
    "Telugu": "తెలుగు నమస్కారం ప్రపంచం క్ష జ్ఞానం శ్రీ కృష్ణ రాష్ట్రం స్త్రీ కై విద్యార్థి ర్‍క ట్ట ప్రార్థన ౧౨౩ ఒౌ ఒౕ ఊ్ౕ రై రై\ufe01 కిౕ",
    "Kannada": "ಕನ್ನಡ ನಮಸ್ಕಾರ ಪ್ರಪಂಚ ಕ್ಷ ಜ್ಞಾನ ಶ್ರೀ ಕೃಷ್ಣ ರಾಷ್ಟ್ರ ಸ್ತ್ರೀ ಕೋ ಕರ್ಮ ವಿದ್ಯಾರ್ಥಿ ಕೊಡು ಅರ್ಥ ೧೨೩ ಉಾ ಋಾ ಒೌ",
    "Malayalam": "മലയാളം നമസ്കാരം ലോകം ക്ഷ ജ്ഞാനം ശ്രീ കൃഷ്ണ രാഷ്ട്രം സ്ത്രീ കൊ കോ കൗ പ്രാർത്ഥന വിദ്യാർത്ഥി ന്റെ ൎക അവൻ ക്ര ക്വ ഇൗ ഉൗ എെ ഒാ ഒൗ",
    "Thai": "สวัสดี ชาวโลก น้ำ ภาษาไทย ที่นี่ ปู่ ญี่ปุ่น ฐานะ กำลัง ทำ ซ้ำ ผู้ใหญ่ เก่ง ๑๒๓",
    "Lao": "ສະບາຍດີ ຊາວໂລກ ນ້ຳ ພາສາລາວ ຂ້ອຍ ຢູ່ ທີ່ ກຳ ໑໒໓",
    "Hangul": "안녕하세요 세계 한국어 \u1112\u1161\u11ab\u1100\u116e\u11a8 \u1100\u1161 값",
}
RANGES = {"Devanagari": 0x900, "Bengali": 0x980, "Gurmukhi": 0xa00, "Gujarati": 0xa80, "Tamil": 0xb80, "Oriya": 0xb00,
          "Telugu": 0xc00, "Kannada": 0xc80, "Malayalam": 0xd00}


def made_up(script, rng, has):
    def pick(*spans):
        while True:
            c = rng.choice([c for span in spans for c in span])
            if has(c):
                return c
    word = []
    if script in RANGES:
        b = RANGES[script]
        for _ in range(rng.randint(1, 3)):
            if rng.random() < .1:
                word.append(pick(range(b + 5, b + 0x15)))
                # Some of these look like another letter.
                if rng.random() < .5:
                    word.append(pick(range(b + 0x3e, b + 0x4d), range(b + 0x55, b + 0x58)) if script != "Gurmukhi" else pick(range(b + 0x3e, b + 0x4d)))
            else:
                word.append(pick(range(b + 0x15, b + 0x3a)) if rng.random() < .8 else b + 0x30)
                for _ in range(rng.choice([0, 0, 1, 1, 2, 3])):
                    word.append(VIRAMAS[script])
                    if rng.random() < .07:
                        word.append(rng.choice([0x200c, 0x200d]))
                    word.append(pick(range(b + 0x15, b + 0x3a)) if rng.random() < .75 else b + 0x30)
                    if rng.random() < .05 and has(b + 0x3c):
                        word.append(b + 0x3c)
            if rng.random() < .65 and word[-1] >= b + 0x15:
                word.append(pick(range(b + 0x3e, b + 0x4d)))
            elif rng.random() < .12:
                word.append(VIRAMAS[script])
            if rng.random() < .15:
                word.append(pick(range(b + 1, b + 4)))
            # A sign with nothing to stand on, and one chosen to look
            # otherwise by a selector.
            if rng.random() < .05:
                word.append(pick(range(b, b + 0x80)))
            if rng.random() < .03:
                word.append(rng.randrange(0xfe00, 0xfe10))
    elif script == "Arabic":
        for _ in range(rng.randint(1, 7)):
            word.append(pick(range(0x621, 0x64b), range(0x671, 0x6d4)) if rng.random() < .9 else rng.choice([0x644, 0x627, 0x640, 0x200d, 0x200c]))
            for _ in range(rng.choice([0, 0, 0, 1, 1, 2])):
                word.append(pick(range(0x64b, 0x656), [0x670, 0x6e1]))
    elif script == "Hebrew":
        for _ in range(rng.randint(1, 5)):
            word.append(pick(range(0x5d0, 0x5eb)))
            for _ in range(rng.choice([0, 1, 1, 2, 3])):
                word.append(pick(range(0x5b0, 0x5bd), [0x5c1, 0x5c2]))
    elif script in ("Thai", "Lao"):
        b = 0xe00 if script == "Thai" else 0xe80
        for _ in range(rng.randint(1, 4)):
            word.append(pick(range(b + 1, b + 0x2f)))
            if rng.random() < .6:
                word.append(pick(range(b + 0x31, b + 0x3a)))
            if rng.random() < .5:
                word.append(pick(range(b + 0x48, b + 0x4d)))
            if rng.random() < .2:
                word.append(b + 0x33)
    elif script == "Latin":
        for _ in range(rng.randint(1, 6)):
            word.append(pick(range(0x41, 0x7b), range(0xc0, 0x180)))
            for _ in range(rng.choice([0, 0, 1, 2])):
                word.append(pick(range(0x300, 0x30d), range(0x323, 0x329)))
            if rng.random() < .05:
                word.append(rng.randrange(0xfe00, 0xfe10))
    else:
        for _ in range(rng.randint(1, 4)):
            word.append(rng.randrange(0xac00, 0xd7a4))
    return "".join(map(chr, word))


def main():
    path, out = sys.argv[1:3]
    count = int(sys.argv[3]) if len(sys.argv) > 3 else 60
    rng = random.Random(int(sys.argv[4]) if len(sys.argv) > 4 else 1)
    blob = hb.Blob.from_file_path(path)
    faces = [hb.Face(blob, n) for n in range(hb.Face(blob, 0).count if hasattr(hb.Face, "count") else 19)]
    lines = [f"# Made by scripts/build_shape_vectors.py with HarfBuzz {hb.version_string()}: script; font; text; glyph, advance, dx, dy."]
    for script, words in WORDS.items():
        probe = {"Latin": 0x41, "Hebrew": 0x5d0, "Arabic": 0x628, "Thai": 0xe01, "Lao": 0xe81, "Hangul": 0xac00}.get(script) or RANGES[script] + 0x15
        index = next(n for n, face in enumerate(faces) if hb.Font(face).get_nominal_glyph(probe))
        font = hb.Font(faces[index])
        has = lambda c: bool(font.get_nominal_glyph(c))
        texts = words.split(" ") + [made_up(script, rng, has) for _ in range(count)]
        for text in dict.fromkeys(texts):
            buffer = hb.Buffer()
            buffer.add_str(text)
            buffer.direction = "rtl" if script in ("Hebrew", "Arabic") else "ltr"
            buffer.script = {"Hebrew": "Hebr", "Arabic": "Arab", "Devanagari": "Deva", "Bengali": "Beng", "Gurmukhi": "Guru",
                             "Gujarati": "Gujr", "Tamil": "Taml", "Oriya": "Orya", "Telugu": "Telu", "Kannada": "Knda", "Malayalam": "Mlym",
                             "Thai": "Thai", "Lao": "Laoo", "Hangul": "Hang", "Latin": "Latn"}[script]
            hb.shape(font, buffer)
            glyphs = " ".join(f"{i.codepoint},{p.x_advance},{p.x_offset},{p.y_offset}" for i, p in zip(buffer.glyph_infos, buffer.glyph_positions)
                              # What shows nothing became a blank without width.
                              if (i.codepoint, p.x_advance) != (font.get_nominal_glyph(0x20), 0))
            lines.append(f"{script};{index};{' '.join(f'{ord(c):x}' for c in text)};{glyphs}")
    with open(out, "w", encoding="utf-8") as file:
        file.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
