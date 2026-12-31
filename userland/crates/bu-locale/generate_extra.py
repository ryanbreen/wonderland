"""Pack the character sets that only a converter needs: those of src/extra.rs.

The code pages are from the conversion tables that IBM publishes, and JIS X 0213 is from the
table of Project X0213. Of ISO-IR-165, the Han characters are those of the field kGB8 of the
Unihan database, and the rest is in this file. NOTICE gives the terms of the files. Give a
folder to keep the downloads there.

Where Debian 13's iconv differs from a published table, the change is made here, with a
comment, from what that program was seen to write.
"""
from pathlib import Path
import io
import re
import subprocess
import sys
import tempfile
import zipfile

from generate_east_asian import fetch, grids, pack, REMOVED

IBM = "https://public.dhe.ibm.com/software/dw/java/cdctables.zip"
X0213 = "https://x0213.org/codetable/jisx0213-2004-std.txt"

# For each code page, its tables: from its codes to Unicode, and from Unicode to its codes.
# The numbers in the names are those of the code page and of UTF-16, and the edition.
PAGES = {
    "930": ("03A234B0.TPMAP110", "34B003A2.RPMAP120"),
    "939": ("03AB34B0.TPMAP110", "34B003AB.RPMAP120"),
    "933": ("03A534B0.TPMAP100", "34B003A5.RPMAP110"),
    "1364": ("055434B0.TPMAP100", "34B00554.RPMAP100"),
    "935": ("03A734B0.TPMAP100", "34B003A7.RPMAP110"),
    "1388": ("056C44B0.TPMAP103", "44B0056C.RPMAP103"),
    "937": ("03A934B0.TPMAP100", "34B003A9.RPMAP110"),
    "1371": ("055B44B0.TPMAP100", "44B0055B.RPMAP100"),
    "1390": ("056E54B0.TPMAP110", "54B0056E.RPMAP110"),
    "1399": ("057744B0.TPMAP110", "44B00577.RPMAP110"),
    "932": ("03A434B0.TPMAP11A", "34B003A4.RPMAP120"),
    "943": ("03AF34B0.TPMAP13A", "34B003AF.RPMAP14A"),
}
# What Debian reads and writes in another way, or not at all.
READ = {
    "1364": {0x4995: 0x20AC, 0x4996: 0xAE},
    "932": {0x80: None, 0xA0: None, 0xFD: None, 0xFE: None, 0xFF: None},
}
WRITTEN = {
    "930": {0x5C: 0x5B, 0x7E: 0xA1, 0xFFE4: None},
    "939": {0x5C: 0xB2, 0x7E: 0xA0},
    "1364": {
        0xAD: 0x4148, 0xAE: 0x4996, 0xB7: 0x4143, 0x2015: 0x4149, 0x20AC: 0x4995,
        0x223C: 0x42A1, 0x2299: 0x496F, 0xFF5E: 0x4954,
    },
    "1371": {0x5C: 0x5B},
    "932": {0x5C: 0x5C, 0x7E: 0x7E},
}
# The page whose cells of two bytes a page starts from.
BASE = {"939": "930", "1364": "933", "1388": "935", "1371": "937", "1399": "1390", "943": "932"}

# The characters of two that one code stands for, in the order of JIS X 0213. In a grid
# each has a number from here on. No character has those.
PAIRS = [
    (c, 0x309A)
    for c in (
        0x304B, 0x304D, 0x304F, 0x3051, 0x3053, 0x30AB, 0x30AD, 0x30AF, 0x30B1, 0x30B3,
        0x30BB, 0x30C4, 0x30C8, 0x31F7,
    )
] + [
    (0xE6, 0x300), (0x254, 0x300), (0x254, 0x301), (0x28C, 0x300), (0x28C, 0x301),
    (0x259, 0x300), (0x259, 0x301), (0x25A, 0x300), (0x25A, 0x301), (0x2E9, 0x2E5),
    (0x2E5, 0x2E9),
]
PAIR = 0xD800
# What a character has that a page does not write, though it reads as one.
ABSENT = 0x10000


def characters(text):
    """One number for a character, or for two."""
    found = tuple(int(number, 16) for number in text.split("+"))
    return PAIR + PAIRS.index(found) if len(found) > 1 else found[0]


def tables(folder):
    """The two maps of each code page."""
    path = folder / "cdctables.zip"
    if not path.exists():
        subprocess.run(["curl", "-fsS", "-o", path, IBM], check=True)
    whole = zipfile.ZipFile(path)
    packages = [zipfile.ZipFile(io.BytesIO(whole.read(f"Package{n}.zip"))) for n in (1, 2)]
    files = {name.rpartition("/")[2]: (p, name) for p in packages for name in p.namelist()}
    row = re.compile(r"((?:[0-9A-F]{2}){1,2})\s+([0-9A-F]{4,8}(?:\+[0-9A-F]{8})?)\b")
    for page, names in PAGES.items():
        package, name = files[f"IBM-{page}.zip"]
        inner = zipfile.ZipFile(io.BytesIO(package.read(name)))
        found = [filter(None, map(row.match, inner.read(n).decode("latin-1").splitlines())) for n in names]
        read, written = ([(int(r[1], 16), characters(r[2]), len(r[1])) for r in rows] for rows in found)
        yield page, read, written


def shifted(lead, trail):
    lead -= 0x81 if lead < 0xA0 else 0xC1
    return lead * 188 + trail - 0x40 - (trail > 0x7F)


def pages(folder, jis0208, cp932):
    """For each page the grid over that of its base, and how it writes what does not follow."""
    done = {}
    for page, read, written in tables(folder):
        is_host = page not in ("932", "943")

        def cell(code):
            lead, trail = code >> 8, code & 0xFF
            if lead == 0:
                return trail
            return 256 + ((lead - 0x40) * 191 + trail - 0x40 if is_host else shifted(lead, trail))

        # What stands for any character that the page lacks is read as no character.
        cells = {
            cell(code): c for code, c, size in read
            if c != 0xFFFD and not (size == 2 and code < 256 and is_host and code in (14, 15))
        }
        for code, c in READ.get(page, {}).items():
            cells[cell(code)] = c
        cells = {at: c for at, c in cells.items() if c}
        # What each character is written as: the last of its cells, unless this says more.
        wanted = {c: cell(code) for code, c, _ in written}
        for c, code in WRITTEN.get(page, {}).items():
            wanted[c] = None if code is None else cell(code)
        last = {c: at for at, c in sorted(cells.items())}
        over = {}
        for c in set(last) | set(wanted):
            if c != 0 and last.get(c) != wanted.get(c):
                over[c] = ABSENT if wanted.get(c) is None else wanted[c] + 1
        base = done.get(BASE.get(page), {})
        if page == "932":
            base = {256 + at: c for at, c in {**jis0208, **cp932}.items()}
        layer = {at: c for at, c in cells.items() if base.get(at) != c}
        layer.update({at: REMOVED for at in base if at not in cells})
        done[page] = cells
        yield page, layer, over


def x0213(folder, jis0208):
    """Both planes, over JIS X 0208."""
    path = folder / X0213.rpartition("/")[2]
    if not path.exists():
        subprocess.run(["curl", "-fsSL", "-o", path, X0213], check=True)
    cells = {}
    row = re.compile(r"([34])-(\w{2})(\w{2})\tU\+(\w+(?:\+\w+)?)\t")
    for found in filter(None, map(row.match, path.read_text("latin-1").splitlines())):
        plane, line, column = (int(text, 16) for text in found.groups()[:3])
        c = characters(found[4])
        # Those of ASCII are elsewhere in every encoding, so these are the wide ones.
        if 0x20 < c < 0x7F:
            c += 0xFEE0
        c = {0xA5: 0xFFE5, 0x203E: 0xFFE3}.get(c, c)
        cells[(plane - 3) * 94 * 94 + (line - 33) * 94 + column - 33] = c
    layer = {at: c for at, c in cells.items() if jis0208.get(at) != c}
    layer.update({at: REMOVED for at in jis0208 if at not in cells})
    return layer


def iso_ir_165(files):
    """What ISO-IR-165 has over GB 2312, by its rows, and what it has instead."""
    at = lambda code: (code >> 8) * 94 + (code & 0xFF) - 33 * 95
    unihan = zipfile.ZipFile(io.BytesIO(files["Unihan-3.2.0.zip"])).read("Unihan-3.2.0.txt")
    cells = {}
    for char, line, column in re.findall(rb"^U\+(\w+)\tkGB8\t(\d\d)(\d\d)", unihan, re.M | re.A):
        if int(line) in (*range(12, 16), *range(90, 95)):
            cells[(int(line) - 1) * 94 + int(column) - 1] = int(char, 16)
    # The rest is as Debian reads it. Row 10 has ASCII, and row 15 signs of dates.
    cells.update({at(0x2A21) + i: 0x21 + i for i in range(94) if i != 0x46})
    for first, last, char in [
        (0x2F21, 0x2F2C, 0x32C0), (0x2F2D, 0x2F4B, 0x33E0), (0x2F4C, 0x2F64, 0x3358),
    ]:
        cells.update({at(code): char + code - first for code in range(first, last + 1)})
    cells.update({
        at(code): char for code, char in [
            (0x212B, 0x7E), (0x2167, 0x24), (0x2169, 0xA2), (0x216A, 0xA3), (0x2367, 0x261),
            (0x283B, 0x251), (0x283C, 0x1E3F), (0x283D, 0x144), (0x283E, 0x148),
            (0x2840, 0xFF47), (0x2A24, 0xA5), (0x2A7E, 0x203E),
            (0x2B40, 0x67), (0x2F65, 0x3037), (0x2F79, 0x9B25), (0x2F7A, 0x8980),
            (0x2F7B, 0x7CA6), (0x2F7C, 0x4E85), (0x2F7D, 0x5570), (0x2F7E, 0x91C6),
            (0x7C38, 0x527A), (0x7C5A, 0x6996),
        ]
    })
    return cells


def main(folder):
    files = fetch(folder)
    known = grids(files)
    out = Path(__file__).with_name("src") / "extra"
    total = 0

    def write(name, cells):
        nonlocal total
        data = pack(cells)
        total += len(data)
        (out / (name + ".bin")).write_bytes(data)
        print(f"{name}: {len(cells)} cells in {len(data)} bytes")

    for page, layer, over in pages(folder, known["jis0208"], known["cp932"]):
        write("ibm" + page, layer)
        write("ibm" + page + "-written", over)
    write("jisx0213", x0213(folder, known["jis0208"]))
    write("iso-ir-165", iso_ir_165(files))
    print(f"{total} bytes")


if __name__ == "__main__":
    if len(sys.argv) > 1:
        main(Path(sys.argv[1]))
    else:
        with tempfile.TemporaryDirectory() as temporary:
            main(Path(temporary))
