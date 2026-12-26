"""Generate src/tables.rs from the files of the Unicode Character Database.

usage: python3 generate.py FOLDER, where FOLDER has UnicodeData.txt and the others.
"""
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
unicode = Path(sys.argv[1])
LIMIT = 0x110000


def rows(name):
    for line in (unicode / name).read_text(encoding="utf-8").splitlines():
        fields = [field.strip() for field in line.split("#")[0].split(";")]
        if len(fields) > 1:
            yield fields


def span(text):
    ends = [int(end, 16) for end in text.split("..")]
    return range(ends[0], ends[-1] + 1)


# Characters and their categories.
category = ["Cn"] * LIMIT
upper, lower, classes, direct = {}, {}, {}, {}
mirrored = set()
start = None
for fields in rows("UnicodeData.txt"):
    code = int(fields[0], 16)
    if fields[1].endswith(", First>"):
        start = code
        continue
    for c in range(code if start is None else start, code + 1):
        category[c] = fields[2]
        if fields[9] == "Y":
            mirrored.add(c)
    start = None
    if fields[3] != "0":
        classes[code] = int(fields[3])
    if fields[5]:
        kind, *parts = fields[5].split() if fields[5][0] == "<" else ["", *fields[5].split()]
        direct[code] = (kind, [int(part, 16) for part in parts])
    if fields[12]:
        upper[code] = int(fields[12], 16)
    if fields[13]:
        lower[code] = int(fields[13], 16)

# Simple case folding (CaseFolding.txt, C and S). Simple upper and lower pairs connect each
# group except for these three pairs, which have no case mapping.
groups = {}


def link(a, b):
    group = groups.get(a, {a}) | groups.get(b, {b})
    for member in group:
        groups[member] = group


for a, b in (0x1FD3, 0x0390), (0x1FE3, 0x03B0), (0xFB05, 0xFB06):
    link(a, b)
for mapping in upper, lower:
    for a, b in mapping.items():
        # Folding leaves the dotted and dotless I of Turkish out.
        if a not in (0x130, 0x131):
            link(a, b)


def fold(c, group):
    # Cherokee folds to its capitals, which are older than its small letters.
    if 0x13A0 <= c <= 0x13F5:
        return c
    if 0x13F8 <= c <= 0x13FD or 0xAB70 <= c <= 0xABBF:
        return upper[c]
    if group in ({0x1FD3, 0x0390}, {0x1FE3, 0x03B0}, {0xFB05, 0xFB06}):
        return {0x1FD3: 0x390, 0x1FE3: 0x3B0, 0xFB05: 0xFB06}.get(c, c)
    # The small letter of the capital of the group.
    found = {lower.get(upper.get(m, m), m) for m in group if m not in (0x130, 0x131)} & group
    small = {m for m in found if m not in lower}
    assert small, hex(c)
    return min(small)


# Decompositions in full, and the pairs that compose again (UAX 15). Hangul has a formula.
def decompose(c, compatible):
    if c in direct and (compatible or not direct[c][0]):
        return [d for part in direct[c][1] for d in decompose(part, compatible)]
    return [c]


# What CompositionExclusions.txt lists: letters of some scripts, and later additions.
excluded = {0x9DF, 0xA33, 0xA36, 0xA5E, 0xF43, 0xF4D, 0xF52, 0xF57, 0xF5C, 0xF69, 0x2ADC}
excluded |= {0xF76, 0xF78, 0xF93, 0xF9D, 0xFA2, 0xFA7, 0xFAC, 0xFB9}
excluded |= {0xFB1D, 0xFB1F, 0xFB3E, 0xFB40, 0xFB41, 0xFB43, 0xFB44, 0x9DC, 0x9DD, 0xB5C, 0xB5D}
for first, last in (0x958, 0x95F), (0xA59, 0xA5B), (0xFB2A, 0xFB36), (0xFB38, 0xFB3C):
    excluded |= set(range(first, last + 1))
for first, last in (0xFB46, 0xFB4E), (0x1D15E, 0x1D164), (0x1D1BB, 0x1D1C0):
    excluded |= set(range(first, last + 1))
pairs = {}
for c, (kind, parts) in direct.items():
    starts = c not in classes and parts[0] not in classes
    if not kind and len(parts) == 2 and starts and c not in excluded:
        pairs[parts[0], parts[1]] = c
# The table for names of hosts maps a character that never composes to its parts.
for fields in rows("IdnaMappingTable.txt"):
    for c in span(fields[0]):
        if c in direct and not direct[c][0] and len(direct[c][1]) == 2 and c not in classes:
            whole = fields[1] == "valid" or fields[1] == "mapped" and len(fields[2].split()) == 1
            composes = (direct[c][1][0], direct[c][1][1]) in pairs
            plain = decompose(c, False) == decompose(c, True)
            folds_long = c == 0x130 or 0x345 in decompose(c, False)
            if fields[1] != "disallowed" and plain and not folds_long:
                assert whole == composes, hex(c)

# The sets of characters that \p names.
sets = {}
general = {}
for c, name in enumerate(category):
    for part in (name, name[0]):
        general.setdefault(part, set()).add(c)
general["LC"] = general["Lu"] | general["Ll"] | general["Lt"]
scripts, extended, short = {}, {}, {}
for fields in rows("PropertyValueAliases.txt"):
    if fields[0] == "gc":
        for name in fields[1:]:
            sets["gc=" + name] = general[fields[1]]
    elif fields[0] == "sc":
        scripts[fields[1]] = set()
        short.update((name, fields[1]) for name in fields[1:])
for fields in rows("Scripts.txt"):
    scripts[short[fields[1]]].update(span(fields[0]))
scripts["Zzzz"] = set(range(LIMIT)).difference(*scripts.values())
extended = {name: set(chars) for name, chars in scripts.items()}
for fields in rows("ScriptExtensions.txt"):
    names = {short[name] for name in fields[1].split()}
    for c in span(fields[0]):
        for name in ("Zyyy", "Zinh"):
            extended[name].discard(c)
        for name in names:
            extended[name].add(c)
for name, first in short.items():
    sets["sc=" + name] = scripts[first]
    sets["scx=" + name] = extended[first]

properties = {"Any": set(range(LIMIT)), "ASCII": set(range(128)), "Bidi_Mirrored": mirrored}
properties["Assigned"] = properties["Any"] - general["Cn"]
for file in "PropList.txt", "DerivedCoreProperties.txt", "emoji-data.txt":
    for fields in rows(file):
        if len(fields) == 2:
            properties.setdefault(fields[1], set()).update(span(fields[0]))


def composed(chars):
    out = []
    chars = list(chars)
    i = 0
    while i < len(chars):
        j = i
        while j < len(chars) and chars[j] in classes:
            j += 1
        chars[i:j] = sorted(chars[i:j], key=classes.get)
        i = max(j, i + 1)
    base, last = None, 0
    for c in chars:
        now = classes.get(c, 0)
        if base is not None and (last < now or last == 0 and base == len(out) - 1):
            one = pairs.get((out[base], c))
            if one:
                out[base] = one
                continue
        if now == 0:
            base = len(out)
        last = now
        out.append(c)
    return out


# What NFKC_Casefold changes: what can be ignored, what folds, and what is not in NFKC.
properties["Changes_When_NFKC_Casefolded"] = (
    properties["Default_Ignorable_Code_Point"]
    | properties["Changes_When_Casefolded"]
    | {c for c in direct if composed(decompose(c, True)) != [c]}
)
# Table 65 of ECMA-262.
TABLE = """ASCII ASCII_Hex_Digit Alphabetic Any Assigned Bidi_Control Bidi_Mirrored Case_Ignorable
Cased Changes_When_Casefolded Changes_When_Casemapped Changes_When_Lowercased
Changes_When_NFKC_Casefolded Changes_When_Titlecased Changes_When_Uppercased Dash
Default_Ignorable_Code_Point Deprecated Diacritic Emoji Emoji_Component Emoji_Modifier
Emoji_Modifier_Base Emoji_Presentation Extended_Pictographic Extender Grapheme_Base
Grapheme_Extend Hex_Digit IDS_Binary_Operator IDS_Trinary_Operator ID_Continue ID_Start
Ideographic Join_Control Logical_Order_Exception Lowercase Math Noncharacter_Code_Point
Pattern_Syntax Pattern_White_Space Quotation_Mark Radical Regional_Indicator
Sentence_Terminal Soft_Dotted Terminal_Punctuation Unified_Ideograph Uppercase
Variation_Selector White_Space XID_Continue XID_Start""".split()
aliases = {fields[1]: fields for fields in rows("PropertyAliases.txt")}
for name in TABLE:
    # The names that emoji-data.txt gives its properties, and those of PropertyAliases.txt.
    for alias in {name, *aliases.get(name, [name])}:
        sets[alias] = properties[name]


def number(n):
    out = [n & 127]
    while n > 127:
        n >>= 7
        out.insert(0, n & 127 | 128)
    return bytes(out)


def packed(chars):
    """The distances from the start of a range to its end, and to the next start."""
    out, at = b"", 0
    chars = sorted(chars)
    first = None
    for i, c in enumerate(chars):
        if first is None:
            first = c
        if i + 1 == len(chars) or chars[i + 1] != c + 1:
            out += number(first - at) + number(c + 1 - first)
            at, first = c + 1, None
    return out


def literal(data):
    plain = lambda b: chr(b) if 32 <= b < 127 and b not in b'"\\' else f"\\x{b:02x}"
    return 'b"' + "".join(map(plain, data)) + '"'


def table(out, about, head, items):
    print(f"/// {about}\n#[rustfmt::skip]\npub static {head} = &[", file=out)
    line = "   "
    for item in items:
        if len(line) + len(item) > 98 and line.strip():
            print(line, file=out)
            line = "   "
        line += f" {item},"
    print(f"{line}\n];", file=out)


with (here / "src/tables.rs").open("w") as out:
    print("//! Generated by generate.py from the Unicode Character Database.", file=out)
    order = {}
    memo = {}
    for name in sorted(sets):
        if id(sets[name]) not in memo:
            memo[id(sets[name])] = order.setdefault(packed(sets[name]), len(order))
    table(out, "Sets, as distances in 7 bits per byte.", "SETS: &[&[u8]]", map(literal, order))
    names = [f'("{name}", {memo[id(sets[name])]})' for name in sorted(sets)]
    table(out, "The set of each name.", "NAMES: &[(&str, u16)]", names)
    folds = []
    for c, group in sorted(groups.items()):
        members = sorted(group)
        after = members[(members.index(c) + 1) % len(members)]
        folds.append(f"(0x{c:x}, 0x{after:x}, 0x{fold(c, group):x})")
    about = "A character, the next one that differs by case, and the one all of them fold to."
    table(out, about, "FOLDS: &[(u32, u32, u32)]", folds)
    canonical, compatible = [], []
    for c in sorted(direct):
        plain, full = decompose(c, False), decompose(c, True)
        shown = lambda parts: ", ".join(f"0x{part:x}" for part in parts)
        if plain != [c]:
            canonical.append(f"(0x{c:x}, &[{shown(plain)}])")
        if full != plain:
            compatible.append(f"(0x{c:x}, &[{shown(full)}])")
    table(out, "Canonical decompositions.", "CANONICAL: &[(u32, &[u32])]", canonical)
    about = "Those of compatibility, where they differ."
    table(out, about, "COMPATIBLE: &[(u32, &[u32])]", compatible)
    composing = [f"(0x{a:x}, 0x{b:x}, 0x{c:x})" for (a, b), c in sorted(pairs.items())]
    table(out, "Two characters that become one.", "PAIRS: &[(u32, u32, u32)]", composing)
    marks = [f"(0x{c:x}, {kind})" for c, kind in sorted(classes.items())]
    table(out, "The combining classes that are not 0.", "CLASSES: &[(u32, u8)]", marks)
