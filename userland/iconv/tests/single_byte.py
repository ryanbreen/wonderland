"""Print the rows of single_byte.tsv from the iconv of Debian:

    python3 single_byte.py ../../crates/bu-locale/src/single_byte/names.txt > single_byte.tsv

Each row has a character set, and two parts of a SHA-256: of what `iconv -c` makes of every
byte, and of what it writes in the set for every character that any of the sets has, both with
one on each line. Run it in the image that tools/bcapture uses.
"""
import hashlib
import subprocess
import sys


def convert(source, target, text):
    command = ["iconv", "-c", "-f", source, "-t", target]
    done = subprocess.run(command, input=text, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    return done.stdout


def digest(data):
    return hashlib.sha256(data).hexdigest()[:16]


with open(sys.argv[1]) as file:
    packed = file.read().partition("\n\n")[0].splitlines()
names = [row.lstrip("!").split(" ")[0] for row in packed]
# Every byte is on a line of its own, whatever the byte of a new line is in the set.
lines = bytes(byte for byte in range(256) for byte in (byte, 10))
read = [convert(name, "UTF-8", lines) for name in names]
every = sorted({char for text in read for char in text.decode()})
every = "\n".join(every).encode()
for name, text in zip(names, read):
    print(name, digest(text), digest(convert("UTF-8", name, every)), sep="\t")
