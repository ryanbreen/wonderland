"""Pack the East Asian character sets from the mappings that Unicode and WHATWG publish.

Each file in src/east_asian holds the characters of a grid of cells, in the
form that src/east_asian.rs unpacks. The files read are named in FILES, and
NOTICE gives their terms. Give a folder to keep the downloads there.

Where Debian 13's iconv differs from a published mapping, the change is made
here, with a comment, from what that program was seen to write.
"""
from collections import Counter
from pathlib import Path
import heapq
import io
import re
import subprocess
import sys
import tempfile
import zipfile

UNICODE = "https://www.unicode.org/Public/"
WINDOWS = UNICODE + "MAPPINGS/VENDORS/MICSFT/WINDOWS/"
OBSOLETE = UNICODE + "MAPPINGS/OBSOLETE/EASTASIA/"
FILES = [
    WINDOWS + "CP932.TXT",
    WINDOWS + "CP936.TXT",
    WINDOWS + "CP949.TXT",
    WINDOWS + "CP950.TXT",
    OBSOLETE + "JIS/JIS0208.TXT",
    OBSOLETE + "JIS/JIS0212.TXT",
    OBSOLETE + "OTHER/CNS11643.TXT",
    UNICODE + "3.2-Update/Unihan-3.2.0.zip",
    "https://encoding.spec.whatwg.org/index-gb18030.txt",
    "https://encoding.spec.whatwg.org/index-big5.txt",
]
REMOVED = 0xFFFF


def fetch(folder):
    files = {}
    for url in FILES:
        path = folder / url.rpartition("/")[2]
        if not path.exists():
            subprocess.run(["curl", "-fsS", "-o", path, url], check=True)
        files[path.name] = path.read_bytes()
    return files


def rows(data, code=0, char=1):
    """The columns of a mapping of the Unicode Consortium."""
    for row in data.splitlines():
        fields = row.partition(b"#")[0].split()
        if len(fields) > char and fields[code].startswith(b"0x"):
            yield int(fields[code], 16), int(fields[char].replace(b"U+", b"0x"), 16)


def index(data):
    """The pointers of an index of WHATWG."""
    for row in data.decode().splitlines():
        if row and not row.startswith("#"):
            pointer, char = row.split()[:2]
            yield int(pointer), int(char, 16)


def grids(files):
    jis = lambda code: (code >> 8) * 94 + (code & 0xFF) - 0x21 * 95
    jis0208 = {jis(c): u for c, u in rows(files["JIS0208.TXT"], 1, 2)}
    jis0212 = {jis(c): u for c, u in rows(files["JIS0212.TXT"])}
    # The backslash and the tilde of ASCII are elsewhere in every encoding, so
    # these two are the wide ones, as in Debian and in Microsoft's mapping.
    jis0208[jis(0x2140)] = 0xFF3C
    jis0212[jis(0x2237)] = 0xFF5E

    # Shift_JIS has two rows for each first byte, and code page 932 has rows
    # after the 94th. Rows 95 to 114 are Microsoft's private use area.
    def shifted(code):
        lead, trail = code >> 8, code & 0xFF
        lead -= 0x81 if lead < 0xA0 else 0xC1
        return lead * 188 + trail - 0x40 - (trail > 0x7F)

    windows = {shifted(c): u for c, u in rows(files["CP932.TXT"]) if c > 0xFF}
    windows.update({94 * 94 + i: 0xE000 + i for i in range(20 * 94)})
    cp932 = {at: u for at, u in windows.items() if jis0208.get(at) != u}

    wide = lambda code: ((code >> 8) - 0x81) * 190 + (code & 0xFF) - 0x40 - (code & 0xFF > 0x7F)
    gbk = {wide(c): u for c, u in rows(files["CP936.TXT"]) if c > 0xFF}
    gb18030 = dict(index(files["index-gb18030.txt"]))
    # WHATWG reads this as a space so that old pages show one.
    gb18030[wide(0xA3A0)] = 0xE5E5
    gb18030 = {at: u for at, u in gb18030.items() if gbk.get(at) != u}

    uhc = {
        ((c >> 8) - 0x81) * 190 + (c & 0xFF) - 0x41: u
        for c, u in rows(files["CP949.TXT"])
        if c > 0xFF
    }

    taiwan = lambda code: ((code >> 8) - 0x81) * 157 + (code & 0xFF) - (
        0x40 if code & 0xFF < 0x7F else 0x62
    )
    big5 = {taiwan(c): u for c, u in rows(files["CP950.TXT"]) if c > 0xFF}
    # The part of Microsoft's private use area that Debian's BIG5 has.
    private = range(taiwan(0xC6A1), taiwan(0xC8FE) + 1)
    cp950 = {at: 0xF6B1 + i for i, at in enumerate(private)}

    # WHATWG's index has every edition of the Hong Kong supplement and the
    # vendors' characters at once. The supplement of 2008 has each character in
    # one place, which is the standard Big5 one if there is one.
    published = dict(index(files["index-big5.txt"]))
    hkscs = {at: u for at, u in published.items() if at < taiwan(0xA140) or at >= taiwan(0xC6A1)}
    # These cells of Big5 differ in the supplement's own table.
    for code, char in [
        (0xA145, 0x2022), (0xA14E, 0xFF64), (0xA1C2, 0x203E), (0xA1E3, 0x223C),
        (0xA1F2, 0x2641), (0xA1F3, 0x2609), (0xA241, 0xFF0F), (0xA242, 0xFF3C),
        (0xA244, 0x00A5), (0xA246, 0x00A2), (0xA247, 0x00A3),
        (0xA15A, REMOVED), (0xA1C3, REMOVED), (0xA1C5, REMOVED), (0xA1FE, REMOVED),
        (0xA240, REMOVED), (0xA2CC, REMOVED), (0xA2CE, REMOVED), (0xA3E1, REMOVED),
    ]:
        hkscs[taiwan(code)] = char
    hkscs = {at: u for at, u in hkscs.items() if big5.get(at) != u}
    # Of two places outside Big5, eight characters have the later one.
    early = [0x8FCC, 0x92C8, 0x9644, 0x96ED, 0x9BEC, 0xC6CF, 0xC6D3, 0xC6D5]
    for code in early:
        del hkscs[taiwan(code)]
    taken = {u for at, u in big5.items() if at not in hkscs}
    for at, char in sorted(hkscs.items()):
        if char in taken:
            del hkscs[at]
        elif char != REMOVED:
            taken.add(char)

    # CNS 11643, planes 1 to 7 and 15. The Han characters are Unihan's, in the
    # edition that Debian's mapping follows; later ones moved about 60.
    plane = lambda n: (n - 1 if n < 15 else 7) * 94 * 94
    cns = {}
    for code, char in rows(files["CNS11643.TXT"]):
        if code >> 16 <= 2:
            cns[plane(code >> 16) + jis(code & 0xFFFF)] = char
    unihan = zipfile.ZipFile(io.BytesIO(files["Unihan-3.2.0.zip"]))
    for row in io.TextIOWrapper(unihan.open("Unihan-3.2.0.txt"), encoding="utf-8"):
        found = re.match(r"U\+(\w+)\tkIRG_TSource\t([1-7F])-(\w{4})$", row)
        if found:
            char, number, code = (int(text, 16) for text in found.groups())
            cns.setdefault(plane(number) + jis(code), char)
    # Unihan 3.2.0 has this one at 6-4627, which is another character's place.
    cns[plane(6) + jis(0x4267)] = 0x2F958
    return {
        "jis0208": jis0208, "jis0212": jis0212, "cp932": cp932, "gbk": gbk,
        "gb18030": gb18030, "uhc": uhc, "big5": big5, "cp950": cp950,
        "hkscs": hkscs, "cns": cns,
    }


# The kinds of step, each with a size in bits. A step is the kind and the size
# in one symbol, and then the digits of its number after the first one.
GAP, RUN, UP, DOWN = range(4)


def steps(cells):
    """From cell to cell: empty cells, characters in order, or a distance."""
    grid = [cells.get(at, 0) for at in range(max(cells) + 1)]
    at = last = 0
    while at < len(grid):
        kind, count = GAP, 0
        while at + count < len(grid) and grid[at + count] == 0:
            count += 1
        if not count:
            kind = RUN
            while at + count < len(grid) and grid[at + count] == last + 1 + count:
                count += 1
            last += count
        if count:
            at += count
        else:
            kind, count = (UP, grid[at] - last) if grid[at] >= last else (DOWN, last - grid[at])
            last = grid[at]
            at += 1
        yield kind, count


def lengths(counts):
    """The lengths of a Huffman code, at most 15 bits."""
    heap = [(count, symbol, [symbol]) for symbol, count in counts.items()]
    heapq.heapify(heap)
    sizes = Counter()
    while len(heap) > 1:
        (a, first, left), (b, _, right) = heapq.heappop(heap), heapq.heappop(heap)
        sizes.update(left + right)
        heapq.heappush(heap, (a + b, first, left + right))
    assert max(sizes.values()) <= 15
    return sizes


def pack(cells):
    """How many steps, the lengths of the code of 80 symbols, and the steps."""
    listed = [(kind * 20 + n.bit_length(), n) for kind, n in steps(cells)]
    sizes = lengths(Counter(symbol for symbol, _ in listed))
    codes, code, before = {}, 0, 0
    for size, symbol in sorted((size, symbol) for symbol, size in sizes.items()):
        code <<= size - before
        codes[symbol] = f"{code:0{size}b}"
        code, before = code + 1, size
    head = len(listed).to_bytes(3, "big")
    head += bytes(sizes[i] << 4 | sizes[i + 1] for i in range(0, 80, 2))
    bits = "".join(codes[symbol] + f"{n:b}"[1:] * (n > 0) for symbol, n in listed)
    bits += "0" * (-len(bits) % 8)
    return head + bytes(int(bits[i : i + 8], 2) for i in range(0, len(bits), 8))


def main(folder):
    total = 0
    for name, cells in grids(fetch(folder)).items():
        data = pack(cells)
        total += len(data)
        Path(__file__).with_name("src").joinpath("east_asian", name + ".bin").write_bytes(data)
        print(f"{name}: {len(cells)} characters in {len(data)} bytes")
    print(f"{total} bytes")


if __name__ == "__main__":
    if len(sys.argv) > 1:
        main(Path(sys.argv[1]))
    else:
        with tempfile.TemporaryDirectory() as temporary:
            main(Path(temporary))
