"""Print the rows of east_asian.tsv from the iconv of Debian: python3 east_asian.py > east_asian.tsv

Each row has a character set, a direction, and the SHA-256 of what `iconv -c` makes of an
input. From UTF-8 the input is every character, one on each line. To UTF-8 it is every
byte, every pair of bytes that can be a character, and for some of the sets the longer
sequences too, one on each line. In EUC-JP-MS those are left out that Debian reads as the
replacement character, in TSCII one pair that it reads in two ways, and in ISO-2022-CN the
byte for DEL. For the two of ISO-2022-CN the last row is of the characters after a way there
and back, as the escape sequences are not the same. Run it in the image that tools/bcapture uses.
"""
import hashlib
import subprocess

SETS = [
    "SHIFT_JIS", "CP932", "EUC-JP", "ISO-2022-JP", "GB2312", "GBK", "GB18030",
    "BIG5", "BIG5-HKSCS", "EUC-KR", "CP949", "EUC-TW",
    "EUC-JP-MS", "ISO-2022-KR", "JOHAB",
    "IBM930", "IBM933", "IBM935", "IBM937", "IBM939", "IBM1364", "IBM1371", "IBM1388", "IBM1390",
    "IBM1399", "IBM932", "IBM943", "EUC-JISX0213", "SHIFT_JISX0213", "TSCII", "ISO-2022-JP-2",
    "ISO-2022-JP-3", "ISO-2022-CN", "ISO-2022-CN-EXT",
]
# For the encodings with several sets, what goes to each, and what comes back.
CHINESE = [b"\x1b$)A\x0e", b"\x1b$)G\x0e", b"\x1b$*H\x1bN"]
ESCAPES = {
    "ISO-2022-JP-2": [b"\x1b$@", b"\x1b$A", b"\x1b$(C", b"\x1b$(D", b"\x1b(I", b"\x1b.A\x1bN", b"\x1b.F\x1bN"],
    "ISO-2022-JP-3": [b"\x1b$B", b"\x1b$(O", b"\x1b$(P", b"\x1b$(Q", b"\x1b(I", b"\x1b(J"],
    "ISO-2022-CN": CHINESE,
    "ISO-2022-CN-EXT": CHINESE + [b"\x1b$)E\x0e", *(b"\x1b$+%c\x1bO" % c for c in b"IJKLM")],
}
HIGH = range(0xA0, 0x100)


def is_host(name):
    return name.startswith("IBM") and name not in ("IBM932", "IBM943")


def sequences(name):
    if is_host(name):
        yield from (bytes([a, 0x0F]) for a in range(256))
        yield from (bytes([0x0E, a, b, 0x0F]) for a in range(256) for b in range(256))
        return
    yield from (bytes([a]) for a in range(256) if "-CN" not in name or a != 0x7F)
    if name in ESCAPES:
        end = b"\x0f" if "-CN" in name else b"\x1b(B"
        rows = range(0x21, 0x7F)
        yield from (e + bytes([a, b]) + end for e in ESCAPES[name] for a in rows for b in rows)
        return
    pairs = (bytes([a, b]) for a in range(0x80, 0x100) for b in range(0x20, 0x100))
    pairs = (pair for pair in pairs if name != "TSCII" or pair != b"\x99\x82")
    yield from (pair for pair in pairs if name != "EUC-JP-MS" or not b"\x8e\xe0" <= pair < b"\x8f")
    if name in ("EUC-JP", "EUC-JP-MS", "EUC-JISX0213"):
        yield from (bytes([0x8F, a, b]) for a in HIGH for b in HIGH)
    if name == "EUC-TW":
        yield from (bytes([0x8E, p, a, b]) for p in range(0xA0, 0xB1) for a in HIGH for b in HIGH)
    if name == "GB18030":
        lead, digit = range(0x81, 0xFF), range(0x30, 0x3A)
        yield from (bytes([a, b, c, d]) for a in lead for b in digit for c in lead for d in digit)
    if name in ("ISO-2022-JP", "ISO-2022-KR"):
        yield b"\x1b$B" if name == "ISO-2022-JP" else b"\x0e"
        yield from (bytes([a, b]) for a in range(0x21, 0x7F) for b in range(0x21, 0x7F))


def convert(source, target, text):
    command = ["iconv", "-c", "-f", source, "-t", target]
    done = subprocess.run(command, input=text, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    return done.stdout


def digest(source, target, text):
    return hashlib.sha256(convert(source, target, text)).hexdigest()


every = "".join(chr(c) + "\n" for c in range(0x110000) if not 0xD800 <= c < 0xE000).encode()
for name in SETS:
    end = b"\x25" if is_host(name) else b"\n"
    lines = b"".join(line + end for line in sequences(name))
    print(name, "from", digest(name, "UTF-8", lines), sep="\t")
    if "-CN" in name:
        # Without DEL, SO, SI, and ESC, which are none of the characters of a text here.
        some = every.translate(None, b"\x7f\x0e\x0f\x1b").splitlines(True)
        back = hashlib.sha256()
        for i in range(0, len(some), 500):
            piece = b"".join(some[i : i + 500])
            back.update(convert(name, "UTF-8", convert("UTF-8", name, piece)))
        print(name, "back", back.hexdigest(), sep="\t")
    else:
        print(name, "to", digest("UTF-8", name, every), sep="\t")
