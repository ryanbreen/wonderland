#!/usr/bin/env python3
"""Ask the message catalogs that a system has installed which of our messages they know.

    python3 scripts/translations.py templates NAME | python3 scripts/installed-catalogs.py DOMAIN

The catalogs are those of the original programs, and their translations are under those programs'
licenses. So this answers with numbers and with OUR messages only, and never prints a text from a
catalog: see docs/translations.md. It needs nothing but Python, and runs where the originals are
installed, such as in a container of Debian.

Standard input has one JSON string for each message of ours. For each that no catalog knows, a line has
the message. Where another way to write it is known, with %s for %d, another quotation mark, or a newline
at the end, that way is there too, because ours can then be made to match.

    --catalogs   only say which domains there are, with the number of languages and of character sets
    --folder F   the catalogs are in F and not in /usr/share/locale
"""
import itertools
import json
import re
import struct
import sys
from pathlib import Path


def read(path):
    """The keys of a catalog, from "The Format of GNU MO Files" in the manual of gettext, and its character set."""
    data = path.read_bytes()
    order = "<" if data[:4] == b"\xde\x12\x04\x95" else ">"
    count, ids, texts = struct.unpack_from(order + "III", data, 8)

    def text(table, index):
        length, offset = struct.unpack_from(order + "II", data, table + 8 * index)
        return data[offset:offset + length]

    keys = {text(ids, index).split(b"\0")[0] for index in range(count)}
    header = text(texts, 0) if b"" in keys else b""
    charset = re.search(rb"charset=([-\w.]+)", header)
    return keys - {b""}, charset[1].decode().upper() if charset else "none"


def variants(message):
    """Other ways to write a message."""
    ways = [message]
    for old, new in (("‘%s’", "'%s'"), ("'%s'", "‘%s’"), ("'%s'", "`%s'"), ("‘%s’", "%s"), ("'%s'", "%s"), ("%s", "'%s'")):
        if old in message:
            ways.append(message.replace(old, new))
    for way in list(ways):
        places = [m.start() for m in re.finditer(r"%[sdu]", way)]
        if 0 < len(places) <= 3:
            kinds = ("%s", "%d", "%u", "%lu", "%ld", "%zu", "%i", "%c", "%lld", "%llu")
            pieces = re.split(r"%[sdu]", way)
            for chosen in itertools.product(kinds, repeat=len(places)):
                ways.append("".join(itertools.chain(*zip(pieces, chosen + ("",)))))
    ways += [way[:1].swapcase() + way[1:] for way in ways]
    ends = ("", "\n", ".", ".\n", ": ", ":", " ", "\n\n")
    return dict.fromkeys(way + end for way in ways for end in ends)


def main():
    words = sys.argv[1:]
    if "--help" in words or "-h" in words or not words:
        sys.exit(__doc__)
    folder = Path("/usr/share/locale")
    if "--folder" in words:
        at = words.index("--folder")
        folder = Path(words[at + 1])
        del words[at:at + 2]
    if "--catalogs" in words:
        sets = {}
        for path in sorted(folder.glob("*/LC_MESSAGES/*.mo")):
            keys, charset = read(path)
            entry = sets.setdefault(path.stem, [0, 0, {}])
            entry[0] += 1
            entry[1] = max(entry[1], len(keys))
            entry[2][charset] = entry[2].get(charset, 0) + 1
        for name, (languages, most, charsets) in sorted(sets.items()):
            print(name, languages, most, " ".join(f"{k}:{v}" for k, v in sorted(charsets.items())), sep="\t")
        return
    known = set()
    for domain in words:
        for path in folder.glob(f"*/LC_MESSAGES/{domain}.mo"):
            known |= read(path)[0]
    messages = [json.loads(line) for line in sys.stdin if line.strip()]
    found = [message for message in messages if message.encode() in known or message.encode() + b"\n" in known]
    print(f"{len(found)} of {len(messages)} are known")
    for message in messages:
        if message not in found:
            near = next((way for way in variants(message) if way.encode() in known), None)
            print(json.dumps(message, ensure_ascii=False), *([] if near is None else ["known as", json.dumps(near, ensure_ascii=False)]))


if __name__ == "__main__":
    main()
