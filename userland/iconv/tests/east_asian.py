"""Print the rows of east_asian.tsv from the iconv of Debian: python3 east_asian.py > east_asian.tsv

Each row has a character set, a direction, and the SHA-256 of what `iconv -c` makes of an
input. From UTF-8 the input is every character, one on each line. To UTF-8 it is every
byte, every pair of bytes that can be a character, and for some of the sets the longer
sequences too, one on each line. In EUC-JP-MS those are left out that Debian reads as the
replacement character. Run it in the image that tools/bcapture uses.
"""
import hashlib
import subprocess

SETS = [
    "SHIFT_JIS", "CP932", "EUC-JP", "ISO-2022-JP", "GB2312", "GBK", "GB18030",
    "BIG5", "BIG5-HKSCS", "EUC-KR", "CP949", "EUC-TW",
    "EUC-JP-MS", "ISO-2022-KR", "JOHAB",
]
HIGH = range(0xA0, 0x100)


def sequences(name):
    yield from (bytes([a]) for a in range(256))
    pairs = (bytes([a, b]) for a in range(0x80, 0x100) for b in range(0x20, 0x100))
    yield from (pair for pair in pairs if name != "EUC-JP-MS" or not b"\x8e\xe0" <= pair < b"\x8f")
    if name in ("EUC-JP", "EUC-JP-MS"):
        yield from (bytes([0x8F, a, b]) for a in HIGH for b in HIGH)
    if name == "EUC-TW":
        yield from (bytes([0x8E, p, a, b]) for p in range(0xA0, 0xB1) for a in HIGH for b in HIGH)
    if name == "GB18030":
        lead, digit = range(0x81, 0xFF), range(0x30, 0x3A)
        yield from (bytes([a, b, c, d]) for a in lead for b in digit for c in lead for d in digit)
    if name in ("ISO-2022-JP", "ISO-2022-KR"):
        yield b"\x1b$B" if name == "ISO-2022-JP" else b"\x0e"
        yield from (bytes([a, b]) for a in range(0x21, 0x7F) for b in range(0x21, 0x7F))


def digest(source, target, text):
    command = ["iconv", "-c", "-f", source, "-t", target]
    done = subprocess.run(command, input=text, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    return hashlib.sha256(done.stdout).hexdigest()


every = "".join(chr(c) + "\n" for c in range(0x110000) if not 0xD800 <= c < 0xE000).encode()
for name in SETS:
    lines = b"".join(line + b"\n" for line in sequences(name))
    print(name, "from", digest(name, "UTF-8", lines), sep="\t")
    print(name, "to", digest("UTF-8", name, every), sep="\t")
