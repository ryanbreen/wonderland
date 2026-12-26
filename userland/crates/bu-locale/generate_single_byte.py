"""Pack the character sets of one byte from the tables that are published for them.

single_byte.tsv has a line for each set, with its names in Debian 13's `iconv -l`, the
table that it comes from, and the cells in which Debian's iconv was seen to differ from
that table: `b5=2022` for one character, `b5=` for none, `80-bf=` for none in a range of
cells, and `80:abc` for characters in order. For a set that is published nowhere, it is the
table that is nearest, and every cell comes from runs over each byte. The last column has the
characters that are written as a byte that reads as another one, or not as the first byte that
reads as them, from runs over every character: `bc=203e`.

The tables are those of the Unicode Consortium, RFC 1345, RFC 1456, IANA, and the registry
of IBM, which names each character by an identifier. What one stands for is taken from the
code pages that Unicode has too. NOTICE gives the terms. RFC 1345 leaves the controls of
EBCDIC where ASCII has them, and IBM's registry leaves them out, so all of those are the
controls of code page 37.

The cells are packed as in generate_east_asian.py, each byte of all sets after the other,
with one added so that zero means none. A set follows the one that it is most like, so most
steps are zero. written.bin has the last column: the number of the set, the byte, and the
character, of two bytes. In names.txt the packed sets come first, in that order, and then the names of
those that are elsewhere. A set in which the bytes of ASCII are other characters has a `!`.

composed.bin has three numbers for each character that two others of CP1255, CP1258, or TCVN
stand for: the letter, the mark, and the character of both, from the decompositions of Unicode.
Give a folder to keep the downloads there.
"""
from collections import Counter, defaultdict
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import unicodedata

from generate_east_asian import pack

HERE = Path(__file__).resolve().parent
UNICODE = "https://www.unicode.org/Public/MAPPINGS/"
RFC = "https://www.rfc-editor.org/rfc/"
IANA = "https://www.iana.org/assignments/charset-reg/"
IBM = "https://public.dhe.ibm.com/software/globalization/gcoc/attachments/CP{:05}.txt"
EBCDIC = "VENDORS/MICSFT/EBCDIC/CP037"

# The code pages of IBM that Unicode has a table of.
BOTH = {
    f"VENDORS/MICSFT/{folder}/CP{page:03}": page
    for folder, listed in {
        "PC": [437, 737, 775, 850, 852, 855, 857, 860, 861, 862, 863, 864, 865, 866, 869],
        "EBCDIC": [37, 500, 875, 1026],
        "WINDOWS": [874, *range(1250, 1259)],
    }.items()
    for page in listed
}
BOTH.update({f"ISO8859/8859-{part}": page for part, page in {
    1: 819, 2: 912, 3: 913, 4: 914, 5: 915, 6: 1089, 7: 813, 8: 916, 9: 920,
}.items()})
BOTH.update({
    "VENDORS/MISC/CP424": 424, "VENDORS/MISC/CP856": 856, "VENDORS/MISC/KOI8-R": 878,
    "VENDORS/MISC/CP1006": 1006, "VENDORS/APPLE/ROMAN": 1275, "VENDORS/APPLE/CENTEURO": 1282,
    "VENDORS/APPLE/CYRILLIC": 1283, "VENDORS/APPLE/ICELAND": 1286,
})
# What RFC 1456 writes after a vowel.
MARKS = {"(": 0x306, "^": 0x302, "+": 0x31B, "'": 0x301, "`": 0x300, "?": 0x309, "~": 0x303, ".": 0x323}


class Tables:
    def __init__(self, folder):
        self.folder = folder
        self.identifiers = None
        self.rfc1345 = None

    def fetch(self, url):
        path = self.folder / re.sub(r"\W+", "_", url.partition("//")[2])
        if not path.exists():
            subprocess.run(["curl", "-fsS", "-o", path, url], check=True)
        return path.read_text(errors="replace")

    def rows(self, url):
        """The two columns of a table."""
        cells = {}
        for row in self.fetch(url).splitlines():
            fields = row.partition("#")[0].split()
            if len(fields) > 1 and re.fullmatch(r"0x\w\w", fields[0]):
                if re.fullmatch(r"0x\w+", fields[1]):
                    cells[int(fields[0], 16)] = int(fields[1], 16)
        return cells

    def unicode(self, name):
        cells = self.rows(f"{UNICODE}{name}.TXT")
        if "APPLE" in name:
            cells.update({control: control for control in [*range(32), 127]})
        return cells

    def iana(self, name):
        return self.rows(IANA + name)

    def rfc(self, name):
        if self.rfc1345 is None:
            self.rfc1345 = self.read_rfc1345()
        return self.rfc1345[name]

    def read_rfc1345(self):
        """The mnemonics of section 3 in the lists of section 5, which has the sets."""
        text = self.fetch(RFC + "rfc1345.txt").replace("\f", "\n").splitlines()
        text = [row for row in text if not re.match(r"Simonsen|RFC 1345", row)]
        start = next(i for i, row in enumerate(text) if row.startswith(" SP     0020"))
        first = next(i for i, row in enumerate(text) if i > start and "&charset" in row)
        meaning = {}
        for row in text[start:first]:
            if found := re.match(r" (\S+) +([0-9a-f]{4}) ", row):
                meaning[found[1]] = int(found[2], 16)
        meaning["??"] = None
        sets, cells, at = {}, {}, 0
        for row in text[first:]:
            words = row.split()
            if not words:
                continue
            if words[0] == "&charset":
                cells = sets[words[1]] = {}
                at = 0
            elif words[0] == "&code":
                at = int(words[1])
            elif row.startswith("ACKNOWLEDGEMENTS"):
                break
            elif not re.match(r"&[a-z]\w+$", words[0]):
                for word in words:
                    cells[at] = meaning.get(word)
                    at += 1
        return sets

    def viscii(self):
        cells = {i: i for i in range(128)}
        for row in self.fetch(RFC + "rfc1456.txt").splitlines():
            if found := re.match(r"\| x(\w) \| (.{31})\| (.{31,32})\|$", row):
                low, left, right = int(found[1], 16), found[2], found[3]
                columns = [left[i : i + 4] for i in range(0, 32, 4)]
                columns += [right[i : i + 4] for i in range(0, 32, 4)]
                for high, text in enumerate(map(str.strip, columns)):
                    if text in ("dd", "DD"):
                        cells[high << 4 | low] = {"dd": 0x111, "DD": 0x110}[text]
                    elif re.fullmatch(r"\w[(^+'`?~.]+", text):
                        letter = text[0] + "".join(chr(MARKS[mark]) for mark in text[1:])
                        cells[high << 4 | low] = ord(unicodedata.normalize("NFC", letter))
        return cells

    def page(self, number):
        """The identifiers of a code page of IBM."""
        text = self.fetch(IBM.format(number))
        return {int(b, 16): name for b, name in re.findall(r"(?m)^(\w\w) ([A-Z]{2}\w{6}) ", text)}

    def ibm(self, number):
        if self.identifiers is None:
            seen = defaultdict(Counter)
            for name, page in BOTH.items():
                known = self.unicode(name)
                for byte, identifier in self.page(page).items():
                    seen[identifier][known.get(byte)] += 1
            self.identifiers = {}
            for name, codes in seen.items():
                del codes[None]
                if codes:
                    self.identifiers[name] = codes.most_common(1)[0][0]
        page = self.page(number)
        cells = {byte: self.identifiers.get(name) for byte, name in page.items()}
        cells.update({i: i for i in [*range(32), 127] if i not in cells})
        if not any(0x80 <= byte < 0xA0 for byte in cells):
            cells.update({i: i for i in range(0x80, 0xA0)})
        return cells

    def get(self, source):
        kind, _, name = source.partition(":")
        if kind == "braille":
            return {i: 0x2800 + i for i in range(256)}
        read = {"unicode": self.unicode, "iana": self.iana, "rfc1345": self.rfc}
        if kind == "rfc1456":
            return self.viscii()
        cells = self.ibm(int(name)) if kind == "ibm" else dict(read[kind](name))
        if cells.get(0x40) == 0x20:
            controls = self.unicode(EBCDIC)
            cells.update({i: controls[i] for i in [*range(0x40), 0xFF]})
        return cells


def changed(cells, changes):
    for change in filter(None, changes.split(" ")):
        at = int(change[:2], 16)
        if change[2] == "-":
            cells.update({i: None for i in range(at, int(change[3:5], 16) + 1)})
        elif change[2] == "=":
            cells[at] = int(change[3:], 16) if change[3:] else None
        else:
            cells.update(enumerate(map(ord, change[3:]), at))
    return [0 if cells.get(i) is None else cells[i] + 1 for i in range(256)]


def composed(tables, tcvn):
    """The characters of a letter and a mark, those with one mark first."""
    others = [tables.unicode(f"VENDORS/MICSFT/WINDOWS/CP{page}") for page in (1255, 1258)]
    chars = {chr(c) for cells in others for c in cells.values()}
    chars.update(chr(cell - 1) for cell in tcvn if cell)
    whole = lambda text: unicodedata.normalize("NFD", text)
    every = [chr(c) for c in range(0x80, 0x10000) if not 0xD800 <= c < 0xE000]
    every = {whole(c): c for c in reversed(every) if len(whole(c)) > 1}
    marks = sorted(c for c in chars if unicodedata.combining(c))
    # Debian's iconv was seen to take these in the other order than Unicode.
    found = {(b, "\u0303"): c for b, c in zip("ÓóÖöÚú", "ṌṍṎṏṸṹ")}
    bases = sorted(chars)
    for _ in range(2):
        pairs = {(b, m): every.get(whole(b + m)) for b in bases for m in marks}
        found.update({pair: c for pair, c in pairs.items() if c})
        bases = [c for c in found.values() if "\u05d0" <= c and c not in chars]
    return b"".join(struct.pack("<3H", *map(ord, [*pair, c])) for pair, c in found.items())


def main(folder):
    tables = Tables(folder)
    sets, others = [], []
    for row in HERE.joinpath("single_byte.tsv").read_text(encoding="utf-8").splitlines():
        if row.startswith("#"):
            continue
        names, source, changes, written = (row + "\t\t\t").split("\t")[:4]
        if source:
            sets.append((names, changed(tables.get(source), changes), written))
        else:
            others.append(names)
    # A set comes after the one that it is most like.
    ordered = [sets.pop(0)]
    while sets:
        last = ordered[-1][1]
        unlike = lambda set: sum(a != b for a, b in zip(set[1], last))
        ordered.append(sets.pop(min(range(len(sets)), key=lambda i: unlike(sets[i]))))
    cells = {}
    for at in range(256 * len(ordered)):
        if cell := ordered[at % len(ordered)][1][at // len(ordered)]:
            cells[at] = cell
    data = pack(cells)
    target = HERE / "src/single_byte"
    target.mkdir(exist_ok=True)
    target.joinpath("sets.bin").write_bytes(data)
    written = b"".join(
        struct.pack("<BBH", at, int(cell[:2], 16), int(cell[3:], 16))
        for at, (_, _, cells) in enumerate(ordered)
        for cell in cells.split()
    )
    target.joinpath("written.bin").write_bytes(written)
    tcvn = next(cells for names, cells, _ in ordered if names.startswith("TCVN"))
    target.joinpath("composed.bin").write_bytes(composed(tables, tcvn))
    own = lambda cells: all(cells[byte] == byte + 1 for byte in range(32, 127))
    packed = [("" if own(cells) else "!") + names for names, cells, _ in ordered]
    names = "\n".join(packed + [""] + others) + "\n"
    target.joinpath("names.txt").write_text(names)
    print(f"{len(ordered)} sets in {len(data)} bytes, and {len(names)} bytes of names")


if __name__ == "__main__":
    if len(sys.argv) > 1:
        main(Path(sys.argv[1]))
    else:
        with tempfile.TemporaryDirectory() as temporary:
            main(Path(temporary))
