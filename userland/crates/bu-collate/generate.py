"""Make ../../data/collation/orders, the order of text in each language, from the
data that the Unicode Consortium publishes: the default table of UTS 10
(allkeys.txt) and the rules of CLDR for each language (cldr/*.xml, which UTS 35
describes). `src/own.rs` says what the file has in it.

    python3 generate.py [--sizes]
"""
from bisect import bisect_left
from pathlib import Path
import re
import struct
import sys

here = Path(__file__).resolve().parent
data = here.parents[1] / "data"
collation = data / "collation"

# Weights at the second and third level of a letter without an accent, and of a
# small letter.
COMMON2, COMMON3 = 0x20, 0x02
# The weight of the third level that UTS 10 gives to plain capital letters, and one
# that it does not use, for sequences like `Ch`.
CAPITAL, MIXED = 0x08, 0x07


def rows(path):
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.partition("#")[0]
        if line.strip():
            yield [field.strip() for field in line.split(";")]


def spans(name, value):
    for points, kind in rows(data / "unicode" / name):
        if kind == value:
            first, _, last = points.partition("..")
            yield int(first, 16), int(last or first, 16)


# Canonical decompositions, and the classes of the marks.
parts, classes, capitals, smalls = {}, {}, set(), set()
for line in (data / "unicode/UnicodeData.txt").read_text(encoding="utf-8").splitlines():
    code, _, category, joined, _, decomposed, *_ = line.split(";")
    c = chr(int(code, 16))
    if int(joined):
        classes[c] = int(joined)
    if decomposed and decomposed[0] != "<":
        parts[c] = "".join(chr(int(part, 16)) for part in decomposed.split())
    if category in ("Lu", "Lt"):
        capitals.add(c)
    elif category == "Ll":
        smalls.add(c)
IDEOGRAPHS = list(spans("PropList.txt", "Unified_Ideograph"))


def decompose(text):
    """Normalization form D of UAX 15."""

    def one(c):
        if "\uac00" <= c <= "\ud7a3":
            index = ord(c) - 0xAC00
            jamo = [0x1100 + index // 588, 0x1161 + index % 588 // 28]
            return "".join(map(chr, jamo + [0x11A7 + index % 28] * (index % 28 != 0)))
        return "".join(map(one, parts[c])) if c in parts else c

    out = []
    for c in "".join(map(one, text)):
        at = len(out)
        while classes.get(c) and at and classes.get(out[at - 1], 0) > classes[c]:
            at -= 1
        out.insert(at, c)
    return "".join(out)


# The whole characters whose decomposition is a text, for the other spellings of a
# sequence.
whole = {}
for c in parts:
    if len(decompose(c)) > 1:
        whole.setdefault(decompose(c), []).append(c)


def spellings(text):
    """The ways to write a decomposed text with whole characters."""
    out = {text}
    for start in range(len(text)):
        for end in range(start + 2, len(text) + 1):
            for c in whole.get(text[start:end], []):
                out.update(text[:start] + c + rest for rest in spellings(text[end:]))
    return out


class Node:
    """A weight that the rules of a language put between two of the default table."""

    def __init__(self, siblings):
        self.siblings = siblings


# The default table: for each text its elements, and each of those the weights at
# three levels. A weight is a number, or a node of a language. A character that is
# not in the table gets one number for the two primary weights that UTS 10 gives it.
default, variable, implicit = {}, set(), []
for fields in rows(collation / "allkeys.txt"):
    if fields[0].startswith("@"):
        match = re.fullmatch(r"@implicitweights ([0-9A-F]+)\.\.([0-9A-F]+)", fields[0])
        if match:
            implicit.append((int(match[1], 16), int(match[2], 16), int(fields[1], 16)))
        continue
    elements = []
    for mark, weights in re.findall(r"\[([.*])([0-9A-F.]+)\]", fields[1]):
        first, second, third = (int(weight, 16) for weight in weights.split("."))
        if first and not second:
            # The rest of the weight that an ideograph gets by its number.
            whole_first, *others = elements.pop()
            base = whole_first >> 32
            block = 0xFB80 if base >= 0xFB80 else 0xFB40
            elements.append((block << 32 | base - block << 15 | first & 0x7FFF, *others))
            continue
        elements.append((first << 32, second, third))
        if mark == "*":
            variable.add(first << 32)
    default["".join(chr(int(code, 16)) for code in fields[0].split())] = elements
for first, last in IDEOGRAPHS:
    is_core = 0x4E00 <= first <= 0x9FFF or 0xF900 <= first <= 0xFAFF
    implicit.append((first, last, 0xFB40 if is_core else 0xFB80))
UNASSIGNED = 0xFBC0
# What the rules put after the digits, after the Latin letters, and before the
# ideographs has a first byte of its own.
DIGITS = [default[c][0][0] for c in "0123456789"]
AFTER_DIGITS, AFTER_LATIN = DIGITS[-1] + 1, default["\u03b1"][0][0] - 1
LAST_REGULAR = 0xFA00 << 32
OWN_BYTE = [AFTER_DIGITS, AFTER_LATIN, LAST_REGULAR]
used = {first for elements in default.values() for first, _, _ in elements if first}
used -= {first for first in used if 0xFB00 <= first >> 32 < 0xFFFD}
used = sorted(used | {LAST_REGULAR})
root_of = lambda weight: weight.siblings.root if isinstance(weight, Node) else weight
is_variable = lambda weight: root_of(weight) in variable


def group(code):
    return next((base for first, last, base in implicit if first <= code <= last), UNASSIGNED)


class Siblings(list):
    """The nodes after a weight of the default table, in order."""

    def __init__(self, root):
        super().__init__()
        self.root = root


class Language:
    """The default table with the rules of a language."""

    def __init__(self, rules, moved=None, has_capitals_first=False):
        self.has_capitals_first = has_capitals_first
        self.own = {}
        self.nodes = {}
        self.longest = {}
        for text in default:
            self.know(text)
        self.elements = [(0, 0, 0)]
        for rule in rules:
            self.apply(*rule)
        if moved:
            self.move(*moved)

    def know(self, text):
        self.longest[text[0]] = max(self.longest.get(text[0], 1), len(text))

    def get(self, text):
        return self.own.get(text) or default.get(text)

    def of(self, text):
        """The elements of a text, by the steps of UTS 10."""
        text, out = list(decompose(text)), []
        while text:
            size = self.longest.get(text[0], 1)
            size = next((n for n in range(size, 0, -1) if self.get("".join(text[:n]))), 0)
            if not size:
                code = ord(text.pop(0))
                out.append((group(code) << 32 | code, COMMON2, COMMON3))
                continue
            found, last, at = "".join(text[:size]), 0, size
            while at < len(text) and classes.get(text[at], 0):
                now = classes[text[at]]
                if last < now and self.get(found + text[at]):
                    found += text.pop(at)
                else:
                    last = now
                    at += 1
            out += self.get(found)
            del text[:size]
        return out

    def after(self, context, weight):
        """A new weight right after this one."""
        if isinstance(weight, Node):
            siblings = weight.siblings
            at = siblings.index(weight) + 1
        else:
            siblings = self.nodes.setdefault((context, weight), Siblings(weight))
            at = 0
        node = Node(siblings)
        siblings.insert(at, node)
        return node

    def before(self, context, weight):
        """The weight right before this one."""
        if isinstance(weight, Node):
            siblings = weight.siblings
            at = siblings.index(weight)
            return siblings[at - 1] if at else siblings.root
        weight = used[bisect_left(used, weight) - 1] if context is None else weight - 1
        siblings = self.nodes.get((context, weight))
        return siblings[-1] if siblings else weight

    def reset(self, text, level):
        places = {
            "[last regular]": [(LAST_REGULAR, COMMON2, COMMON3)],
            "[after digits]": [(AFTER_DIGITS, COMMON2, COMMON3)],
            "[last tertiary ignorable]": [(0, 0, 0)],
            "[last secondary ignorable]": [(0, 0, 0)],
            "[last primary ignorable]": [(0, 0x1FF, COMMON3)],
        }
        elements = list(places.get(text) or self.of(text))
        if level:
            at = max(n for n, element in enumerate(elements) if element[level - 1])
            first, second, third = elements[at]
            if level == 1:
                first = self.before(None, first)
            elif level == 2:
                second = self.before(first, second)
            else:
                third = self.before((first, second), third)
            elements[at:] = [(first, second, third)]
        self.elements = elements

    def apply(self, level, text, prefix="", more=""):
        if level is None:
            return self.reset(text, prefix)
        if level < 4:
            elements = self.elements
            has = [n for n, element in enumerate(elements) if element[level - 1]]
            at = has[-1] if has else 0
            first, second, third = elements[at]
            if level == 1:
                first, second, third = self.after(None, first), COMMON2, COMMON3
            elif level == 2:
                second, third = self.after(first, second), COMMON3
            else:
                if self.has_capitals_first:
                    # The weights of the capital letters move together, so a new one
                    # has to be after one of its own kind.
                    cases = {c in capitals for c in text if c in capitals or c in smalls}
                    weights = {(True,): CAPITAL, (False, True): MIXED}
                    place = weights.get(tuple(sorted(cases)), COMMON3)
                    if place != root_of(third):
                        siblings = self.nodes.get(((first, second), place))
                        third = siblings[-1] if siblings else place
                third = self.after((first, second), third)
            self.elements = elements[:at] + [(first, second, third)]
        key = decompose(prefix + text)
        before = self.of(prefix) if prefix else []
        self.own[key] = before + self.elements + (self.of(more) if more else [])
        self.know(key)

    def move(self, roots, place):
        """Put the letters with these weights in one of the places above."""
        siblings = self.nodes.setdefault((None, place), Siblings(place))
        moved = {}
        for root in roots:
            moved[root] = Node(siblings)
            own = self.nodes.pop((None, root), [])
            for node in own:
                node.siblings = siblings
            siblings += [moved[root], *own]
        for text, elements in {**default, **self.own}.items():
            if any(type(first) is int and first in moved for first, _, _ in elements):
                self.own[text] = [
                    (moved.get(first, first) if type(first) is int else first, second, third)
                    for first, second, third in elements
                ]

    def changes(self):
        """The texts that sort in another way than in the default table."""
        for siblings in self.nodes.values():
            for place, node in enumerate(siblings):
                node.place = place
        out = {}
        for text in self.own:
            for spelling in spellings(text):
                out[spelling] = self.own[text]
        # A character with an accent follows the letter that has a rule.
        for c in parts:
            elements = self.of(c)
            if elements != default_of[c]:
                out[c] = elements
        return {text: elements for text, elements in out.items() if elements != default.get(text)}


default_of = dict(zip(parts, map(Language([]).of, parts)))

# The rules of CLDR, by UTS 35, part 5.
SYMBOLS = re.compile(r"<<<<|<<<|<<|<|=")


def tokens(rules):
    """Each symbol with a flag, and each text without one."""
    at, text = 0, None
    while at < len(rules):
        c = rules[at]
        if c in "'\\" or not (c.isspace() or c in "\u200e\u200f&<=#[|/*-"):
            text = text or ""
            if rules.startswith("\\u", at):
                text += chr(int(rules[at + 2 : at + 6], 16))
                at += 6
            elif c == "\\":
                text += rules[at + 1]
                at += 2
            elif c == "'":
                end = rules.index("'", at + 1)
                quoted = rules[at + 1 : end] or "'"
                text += re.sub(r"\\u([0-9A-Fa-f]{4})", lambda m: chr(int(m[1], 16)), quoted)
                at = end + 1
            else:
                text += c
                at += 1
            continue
        if text is not None:
            yield False, text
            text = None
        if c == "#":
            at = rules.find("\n", at) % (len(rules) + 1)
        elif c == "[":
            depth, end = 1, at + 1
            while depth:
                depth += {"[": 1, "]": -1}.get(rules[end], 0)
                end += 1
            yield True, rules[at:end]
            at = end
        else:
            match = SYMBOLS.match(rules, at)
            if match or c in "&|/*-":
                yield True, match[0] if match else c
            at = match.end() if match else at + 1
    if text is not None:
        yield False, text


def read_rules(rules, settings):
    """The steps of the rules: a level or None for a new place, a text, the text
    before it or the level to go back at, and the text that it goes on with."""
    out, level, is_list, before = [], None, False, 0
    words = list(tokens(rules))
    at = 0
    while at < len(words):
        is_symbol, word = words[at]
        at += 1
        if is_symbol and word[0] == "[":
            name = word[1:-1].split()
            if name[0] == "import":
                language, _, kind = name[1].partition("-u-co-")
                out += rules_of(language.replace("-", "_"), kind or None, {})
            elif name[0] == "before":
                before = int(name[1])
            elif name[0] in ("last", "first"):
                out.append((None, word, before))
            elif name[0] == "backwards":
                settings["backward"] = True
            continue
        if is_symbol:
            if word == "&":
                level, is_list, before = None, False, 0
            elif word == "*":
                is_list = True
            else:
                level, is_list = {"=": 4}.get(word, len(word)), False
            continue
        if level is None:
            out.append((None, word, before))
        elif is_list:
            points = list(word)
            while words[at : at + 1] == [(True, "-")]:
                last, *rest = words[at + 1][1]
                points += map(chr, range(ord(points[-1]) + 1, ord(last) + 1))
                points += rest
                at += 2
            out += [(level, c) for c in points]
        else:
            prefix = more = ""
            if words[at : at + 1] == [(True, "|")]:
                prefix, word = word, words[at + 1][1]
                at += 2
            if words[at : at + 1] == [(True, "/")]:
                more = words[at + 1][1]
                at += 2
            # The marks for the index of a book are no text.
            if word[0] != "\ufdd0":
                out.append((level, word, prefix, more))
    return out


def rules_of(name, kind=None, settings=None):
    """The rules of a language, of its usual kind or of the kind that is asked."""
    if name == "und":
        name = "root"
    source = (collation / "cldr" / f"{name}.xml").read_text(encoding="utf-8")
    # A list of the most used characters, and a proposal, stand beside some rules.
    source = re.sub(r"<!--.*?-->", "", source, flags=re.S)
    source = re.sub(r"<collation[^>]*\balt=.*?</collation *>", "", source, flags=re.S)
    if not kind:
        match = re.search(r"<defaultCollation>(.*?)<", source)
        kind = match[1] if match else "standard"
    if name == "zh_Hant":
        return rules_of("zh", kind, settings)
    pattern = rf"<collation\s[^>]*type=[\"']{kind}[\"'].*?<!\[CDATA\[(.*?)\]\]>"
    match = re.search(pattern, source, flags=re.S)
    return read_rules(match[1], {} if settings is None else settings) if match else []


# What the file has. In the bytes of a weight, NODE goes before the number of a
# node after it, and no other byte is as large.
NODE = 0xFF
# The last level: a variable element has a weight there by its number in Unicode,
# as Debian's `sort` was seen to do, and each other one the largest weight.
LAST = 0xFE


def numbered(place, count):
    """The number of a node among so many."""
    if count < 250:
        return bytes([NODE, place + 1])
    return bytes([NODE, place // 250 + 1, place % 250 + 1])


class Places:
    """The bytes of the primary weights: one for a digit or a letter of ASCII, and
    two for each other one. No weight starts with another one, but for that of a
    node. The ideographs have three, and a table has the first of them, like that
    of the characters without a weight."""

    def __init__(self):
        self.of, self.variable, self.computed = {0: b""}, {}, []
        # Each variable weight, too, for the characters with another part.
        alone = (c for c in sorted(default) if len(c) == 1 and is_alone(default[c]))
        for number, c in enumerate(alone):
            self.variable[c] = bytes([number // 253 + 1, number % 253 + 1])
            self.variable.setdefault(default[c][0][0], self.variable[c])
        assert number <= 253 * 253
        single = {default[c][0][0] for c in "0123456789abcdefghijklmnopqrstuvwxyz"}
        lead, second = 1, 0
        most = used[-1]
        for first in sorted({*used[:-1], *OWN_BYTE} - variable):
            is_single = first in single or first in OWN_BYTE
            if second == 253 or is_single and second:
                lead, second = lead + 1, 0
            if is_single:
                self.of[first] = bytes([lead])
                lead += 1
            else:
                second += 1
                self.of[first] = bytes([lead, second])
        # The first byte says the group and the 14 bits before the last ones.
        leads = {}
        for first, last, base in sorted(implicit, key=lambda one: (one[2], one[0])):
            for high in range(first >> 14, (last >> 14) + 1):
                if (base, high) not in leads:
                    leads[base, high] = lead
                    lead += 1
                ends = max(first, high << 14), min(last, (high << 14) + 0x3FFF)
                self.computed.append((*ends, leads[base, high]))
        self.computed.append((0, 0x10FFFF, lead))
        # The character that stands for a broken one comes after all others.
        lead += 1
        self.of[most] = bytes([lead])
        assert lead < SMALLEST_KIND
        self.own = {self.of[place][0] for place in OWN_BYTE}

    def bytes(self, first):
        if isinstance(first, Node):
            root, count = first.siblings.root, len(first.siblings)
            if root in OWN_BYTE:
                return self.of[root] + bytes([first.place // 253 + 1, first.place % 253 + 1])
            return self.bytes(root) + numbered(first.place, count)
        if first in self.of:
            return self.of[first]
        code = first & 0xFFFFFFFF
        lead = next(lead for start, end, lead in self.computed if start <= code <= end)
        high = [code >> 14 | 0x80] if lead == self.computed[-1][2] else []
        return bytes([lead, *high, code >> 7 & 0x7F | 0x80, code & 0x7F | 0x80])


def second_bytes(second):
    if isinstance(second, Node):
        siblings = second.siblings
        return second_bytes(siblings.root) + numbered(second.place, len(siblings))
    number = second - COMMON2 + 2 if second else 0
    if number < 0xE0:
        return bytes([number] * (number > 0))
    return bytes([0xE0 + (number - 0xE0 >> 7), (number - 0xE0 & 0x7F) + 1])


def third_bytes(third):
    if isinstance(third, Node):
        siblings = third.siblings
        return third_bytes(siblings.root) + numbered(third.place, len(siblings))
    return bytes([third] * (third > 0))


def is_alone(elements):
    """Whether a variable element is all that a character has, but for marks."""
    firsts = [first for first, _, _ in elements if first]
    return bool(firsts) and elements[0][0] and all(map(is_variable, firsts))


def weigh(elements, text):
    """The bytes of the four levels, and whether the last element is variable."""
    if is_alone(elements):
        own = places.variable.get(text) or places.variable[root_of(elements[0][0])]
        return [b"", b"", b"", own], True
    levels = [b""] * 4
    is_after = False
    for first, second, third in elements:
        if first and is_variable(first):
            levels[3] += places.variable[root_of(first)]
            is_after = True
        # What follows a variable element goes with it.
        elif first or (second or third) and not is_after:
            own = places.bytes(first), second_bytes(second), third_bytes(third), bytes([LAST])
            levels = [level + some for level, some in zip(levels, own)]
            is_after = False
    return levels, is_after


# A character has a slot of three bytes: a kind, and two bytes that go with it. The
# other kinds are the numbers of the pairs that the weights at the second and the
# third level are, and the first bytes of primary weights with three.
MISSING, POOLED, LISTED, MARK, VARIABLE, IGNORED = 0, 245, 249, 253, 254, 255
SMALLEST_KIND = POOLED
BLOCK = 64


class Slots:
    """The slots of characters, and what is too long for one."""

    def __init__(self, start=0):
        self.start = start
        self.pool, self.known = bytearray(), {}
        self.lists = []

    def store(self, record, kind):
        if record not in self.known:
            self.known[record] = self.start + len(self.pool)
            self.pool += record
        at = self.known[record]
        assert at < 4 << 16, at
        return bytes([kind + (at >> 16), at >> 8 & 0xFF, at & 0xFF])

    def single(self, elements, text):
        weights, is_after = weigh(elements, text)
        first, second, third, last = weights
        if not any(weights):
            return bytes([IGNORED, 0, 0])
        if is_after and not first and len(last) == 2:
            return bytes([VARIABLE]) + last
        if last == bytes([LAST]):
            if not first and len(second) in (1, 2) and third == bytes([COMMON3]):
                return bytes([MARK]) + second.ljust(2, b"\0")
            if len(first) == 3 and first[0] in places.own and second + third == COMMON:
                return first
            if len(first) in (1, 2) and second + third in pairs:
                return bytes([pairs[second + third]]) + first.ljust(2, b"\0")
        record = bytes([is_after])
        for level in weights:
            record += bytes([len(level)]) + level
        return self.store(record, POOLED)

    def all(self, table):
        """The slot of each character that is or starts a text of the table."""
        starts = {}
        for text in table:
            starts.setdefault(text[0], []).append(text)
        slots, sequences = {}, []
        for c, texts in sorted(starts.items()):
            slots[c] = self.single(table[c], c) if c in table else bytes([MISSING, 0, 0])
            texts = [text for text in texts if text != c]
            texts.sort(key=lambda text: (-len(text.encode()), text))
            if texts:
                rests = [(text[1:].encode(), self.single(table[text], text)) for text in texts]
                sequences.append((c, rests))
        # The lists come after all weights.
        self.weights = len(self.pool)
        for c, texts in sequences:
            record = b"".join(bytes([len(rest)]) + rest + slot for rest, slot in texts)
            slots[c] = self.store(record + b"\0" + slots[c], LISTED)
        return slots


# Where Debian's `sort` was seen to give an order that CLDR does not have: capital
# letters before small ones, the Cyrillic letters before the Latin ones, the digits
# after those, and ideographs right after the digits, or after all Korean syllables.
CAPITALS_FIRST = "da et fo fr_CA kl mt nb nn no tr uk".split()
cyrillic = [*range(0x400, 0x530), *range(0xA640, 0xA6A0)]
CYRILLIC = {elements[0][0] for elements in map(default.get, map(chr, cyrillic))} - variable - {0}
MOVED = {
    "bg": (sorted(CYRILLIC), AFTER_DIGITS),
    "cs": (DIGITS, AFTER_LATIN),
    "sk": (DIGITS, AFTER_LATIN),
    "uk": (sorted(CYRILLIC), AFTER_DIGITS),
}
IDEOGRAPHS_ALONE = {"ko": "[last regular]", "zh": "[after digits]"}
# The names that a language has in a locale and not in CLDR, and the variants.
ALIASES = {"iw": "he", "tl": "fil", "nb": "no", "nn": "no", "sr@latin": "sr_Latn"}
# Nobody has a locale for Church Slavonic, whose rules are among the longest.
UNUSED = {"root", "cu", "en_US_POSIX", "zh_Hant"}
# Debian has the ideographs in the order of their numbers there, not by strokes.
PLAIN = ["zh_HK", "zh_MO", "zh_TW"]
BACKWARD, CAPITALS = 1, 2

places = Places()
COMMON = second_bytes(COMMON2) + third_bytes(COMMON3)
counts = {}
for elements in default.values():
    if len(elements) == 1 and elements[0][0] and not is_variable(elements[0][0]):
        pair = second_bytes(elements[0][1]) + third_bytes(elements[0][2])
        counts[pair] = counts.get(pair, 0) + 1
common = [pair for pair in counts if len(pair) == 2]
common.sort(key=lambda pair: (-counts[pair], pair))
numbers = [number for number in range(1, SMALLEST_KIND) if number not in places.own]
pairs = dict(zip(common, numbers))

shared = Slots()
slots = shared.all(default)
blocks, index = {b"\0" * 3 * BLOCK: 0}, []
for start in range(0, ord(max(slots)) + 1, BLOCK):
    block = b"".join(slots.get(chr(code), b"\0" * 3) for code in range(start, start + BLOCK))
    index.append(blocks.setdefault(block, len(blocks)))

# The first language is the default table alone, and one without a name gets it.
default_order = (b"", 0, b"", 0)
names, languages, sizes = {}, [default_order], {}


def add(name, source):
    settings = {}
    rules = rules_of(source, settings=settings)
    if source in IDEOGRAPHS_ALONE:
        han = [c for level, c, *_ in rules if level and group(ord(c[0])) in (0xFB40, 0xFB80)]
        rules = [(None, IDEOGRAPHS_ALONE[source], 0), *((1, c) for c in han)]
    language = Language(rules, MOVED.get(source), name in CAPITALS_FIRST)
    changes = language.changes()
    # A list has all texts that its first character starts.
    firsts = {text[0] for text in changes if len(text) > 1}
    firsts |= {c for c in changes if slots.get(c, b"\0")[0] in range(LISTED, MARK)}
    table = {text: elements for text, elements in default.items() if text[0] in firsts} | changes
    own = Slots(len(shared.pool))
    changed = sorted(own.all(table).items())
    # Each run has its first character, how many slots there are, and those. A
    # short run without a change costs less as slots than as a new run.
    runs, run, start = bytearray(), [], None
    for c, slot in changed + [(None, None)]:
        gap = ord(c) - start - len(run) if c and run else 9
        if gap > 2:
            if run:
                runs += start.to_bytes(3, "little") + struct.pack("<H", len(run)) + b"".join(run)
            run, gap = [], 0
            start = ord(c or "\0")
        run += [slots.get(chr(start + len(run) + n), b"\0" * 3) for n in range(gap)]
        run.append(slot)
    flags = BACKWARD * settings.get("backward", False) | CAPITALS * (name in CAPITALS_FIRST)
    found = (bytes(own.pool), own.weights, bytes(runs), flags)
    if found not in languages:
        languages.append(found)
    names[name] = languages.index(found)
    sizes[name] = len(own.pool) + len(runs)


for path in sorted((collation / "cldr").glob("*.xml")):
    if path.stem not in UNUSED:
        add(path.stem, ALIASES.get(path.stem, path.stem))
for name, source in ALIASES.items():
    add(name, source)
names |= dict.fromkeys(PLAIN, 0)
# A name needs no line if it gets the same order without one.
kept = {}
for name, language in sorted(names.items()):
    general = re.split("[_@]", name)[0]
    if language != (names.get(general, 0) if general != name else 0):
        kept[name] = language

# The file: a magic number, where each part starts, and the parts. All of them but
# the last one belong to every language.
computed = b"".join(struct.pack("<III", *one) for one in places.computed)
pair_bytes = bytearray(2 * SMALLEST_KIND)
for pair, number in pairs.items():
    pair_bytes[2 * number : 2 * number + 2] = pair
name_bytes = b"".join(struct.pack("<16sI", name.encode(), n) for name, n in kept.items())
sections = [computed, bytes(pair_bytes), name_bytes, bytes(24 * len(languages))]
sections += [b"".join(struct.pack("<H", n) for n in index), b"".join(blocks), bytes(shared.pool)]
starts, at = [], 8 + 4 * (len(sections) + 2)
for n, section in enumerate(sections):
    sections[n] = section + bytes(-len(section) % 4)
    starts.append(at)
    at += len(sections[n])
end = starts[-1] + len(shared.pool)
sections[-1] = bytes(shared.pool)
at = end
directory = b""
for pool, weights, runs, flags in languages:
    directory += struct.pack("<IIIIII", at, len(pool), weights, len(runs), flags, 0)
    at += len(pool) + len(runs)
sections[3] = directory
starts += [starts[-1] + shared.weights, end]
out = b"Orders 1" + struct.pack(f"<{len(starts)}I", *starts) + b"".join(sections)
out += b"".join(pool + runs for pool, _, runs, _ in languages)
assert len(out) == at
(collation / "orders").write_bytes(out)
if "--sizes" in sys.argv:
    print(len(out), "bytes, of which", end, "belong to every language")
    print("parts", [len(section) for section in sections], "pairs", len(common), len(pairs))
    print(*(f"{name} {size}" for name, size in sorted(sizes.items(), key=lambda s: -s[1])), sep=", ")
