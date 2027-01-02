#!/usr/bin/env python3
"""Whether a translation changes anything but the words of a message.

    python3 scripts/compare-parts.py OURS [NAME...]

OURS is a folder with our programs for this system. A name of a file, the text of a makefile, and that of
a server go into messages. They have to come out of a translated message as they do of the English one, in
every character set, or somebody else's text could reach a terminal as control characters.

Each message gets a made-up translation: a mark of letters, the message, and the mark again. Every case
runs in English and with that catalog, and without the marks both have to be the same, byte for byte. The
parts are names with each byte from 1 to 255, and with every character that UTF-8 writes in four bytes.
It needs no locale and no catalog of the system. Run it in a container: it starts a server of its own.
"""
import http.server
import os
import pty
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import translations  # noqa: E402

# The character set of each language that is made up here, and a mark of its letters. No part has one.
SETS = {"qaa": ("UTF-8", "ÄÖÄ"), "qab": ("ISO-8859-1", "ÄÖÄ"), "qac": ("EUC-JP", "日本日"), "qad": ("KOI8-R", "ффф")}
CONTROLS = re.compile(rb"[\x00-\x08\x0b-\x1f\x7f]")


def chunks(items, size):
    return [items[at:at + size] for at in range(0, len(items), size)]


BYTES = [b"a%cz" % byte for byte in range(1, 256) if byte != ord("/")]
BYTES.append(bytes(byte for byte in range(1, 256) if byte != ord("/")))
FOUR = [chr(number).encode() for number in range(0x10000, 0x110000)]
# As many of them as a name can have.
FOUR = [b"".join(chunk) for chunk in chunks(FOUR, 60)]
NAMES = BYTES + FOUR


def catalog(path, mark, marks_too=None):
    """Write a catalog with the made-up translation of every message."""
    def marked(text):
        end = len(text) - len(text.rstrip("\n"))
        return f"{mark}{text[:len(text) - end]}{mark}" + "\n" * end
    entries = {b"": b"Content-Type: text/plain; charset=UTF-8\nPlural-Forms: nplurals=2; plural=n != 1;\n"}
    for message, many in translations.messages():
        # The marks of a quotation are escaped inside it, so another mark changes what is escaped.
        if message in ("`", "'"):
            continue
        source, text = [message], [marked(message)]
        if many is not None:
            source.append(many)
            text.append(marked(many))
        entries["\0".join(source).encode()] = "\0".join(text).encode()
    if marks_too:
        entries.update({b"`": (mark + marks_too[0]).encode(), b"'": (marks_too[1] + mark).encode()})
    rows, blob, offsets = sorted(entries.items()), b"", ([], [])
    start = 28 + 16 * len(rows)
    for side in (0, 1):
        for row in rows:
            offsets[side].append(struct.pack("<II", len(row[side]), start + len(blob)))
            blob += row[side] + b"\0"
    head = struct.pack("<7I", 0x950412DE, 0, len(rows), 28, 28 + 8 * len(rows), 0, start)
    path.write_bytes(head + b"".join(offsets[0]) + b"".join(offsets[1]) + blob)


class Site(http.server.BaseHTTPRequestHandler):
    """Every name as the reason of an error, as a field, and as the place of a redirection."""
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_GET(self):
        number = self.path.strip("/").split("/")
        part = NAMES[int(number[-1])].replace(b"\r", b"").replace(b"\n", b"")
        status, fields = b"404 " + part, b"X-Part: " + part + b"\r\n"
        if number[0] == "to":
            status, fields = b"302 " + part, b"Location: http://127.0.0.1:1/" + part + b"\r\n"
        self.wfile.write(b"HTTP/1.1 " + status + b"\r\n" + fields + b"Content-Length: 0\r\n\r\n")

    do_HEAD = do_GET


def run(program, name, words, environment, folder, terminal):
    """All that a program writes, to a pipe or a terminal."""
    if not terminal:
        done = subprocess.run([name, *words], executable=program, cwd=folder, env=environment,
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return done.returncode, done.stdout
    leader, follower = pty.openpty()
    child = subprocess.Popen([name, *words], executable=program, cwd=folder, env=environment,
                             stdin=subprocess.DEVNULL, stdout=follower, stderr=follower)
    os.close(follower)
    out = []
    while True:
        try:
            piece = os.read(leader, 1 << 16)
        except OSError:
            break
        if not piece:
            break
        out.append(piece)
    os.close(leader)
    return child.wait(), b"".join(out)


def furnish(folder, site):
    """The files of the cases, and the cases by command: words, and a file that the command writes too."""
    (folder / "empty").write_bytes(b"")
    (folder / "one").write_bytes(b"x\n")
    for name in ("full", "there"):
        (folder / name).mkdir()
    for number, name in enumerate([*BYTES, *FOUR[::64], FOUR[-1]]):
        # Binary, so that grep says something about it.
        Path(os.fsdecode(bytes(folder) + b"/full/" + name)).write_bytes(b"x\0" if number % 2 else b"x\n")
    plain = [name for name in NAMES if not re.search(rb"[$#\\\n\r\x0b\x0c%=:]", name)]
    (folder / "warns").write_bytes(b"".join(b"$(warning " + name + b")\n" for name in plain) + b"all:;@cat data\n")
    (folder / "data").write_bytes(b"\n".join(FOUR) + b"\n")
    few = [*range(len(BYTES)), *range(len(BYTES), len(NAMES), 64), len(NAMES) - 1]
    (folder / "urls").write_text("".join(f"{site}/no/{number}\n" for number in range(len(NAMES))))
    (folder / "few").write_text("".join(f"{site}/{kind}/{number}\n" for kind in ("no", "to") for number in few))
    (folder / "asks").write_text('#!/bin/sh\nprintf "%s\\n" "$1" >> asked\necho secret\n')
    (folder / "asks").chmod(0o755)
    some = chunks(NAMES, 3000)
    goals = chunks([name for name in NAMES if not re.search(rb"[=:%]", name)], 3000)
    return {
        "ls": [*([["-d", "--", *names], None] for names in some), [["-s", "full"], None], [["-lR", "--time-style=+", "full"], None],
               [["-s", "--quoting-style=locale", "full"], None]],
        "cp": [*([["--", *names, "there"], None] for names in some), [["-rv", "full", "nothing", "there"], None]],
        "grep": [*([["x", "--", *names], None] for names in some), [["-r", "x", "full"], None], [["-h", "-a", ".", "nothing", "data"], None]],
        "make": [*([["-k", "-f", "empty", "--", *names], None] for names in goals), [["-f", "warns"], None], [["-O", "-f", "warns"], None]],
        "wget": [[["-t1", "-nv", "-i", "urls"], None], [["-t1", "-o", "log", "-i", "few"], "log"], [["-t1", "-S", "-i", "few"], None],
                 [["-t1", "--use-askpass=./asks", site + "/no/1"], "asked"]],
    }


def main():
    if len(sys.argv) < 2 or sys.argv[1].startswith("-"):
        sys.exit(__doc__)
    ours = Path(sys.argv[1]).resolve()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    site = f"http://127.0.0.1:{server.server_address[1]}"
    failed = False
    with tempfile.TemporaryDirectory() as folder:
        folder = Path(folder).resolve()
        programs = folder / "programs"
        (programs / "languages").mkdir(parents=True)
        for path in (ours / "languages").glob("*.set"):
            shutil.copy(path, programs / "languages")
        for language, (_, mark) in SETS.items():
            catalog(programs / f"languages/{language}.mo", mark)
            quotes = "‘’" if language == "qaa" else "''"
            catalog(programs / f"languages/{language}_QQ.mo", mark, quotes)
        work = folder / "work"
        work.mkdir()
        cases = furnish(work, site)
        for name in sys.argv[2:] or list(cases):
            shutil.copy(ours / name, programs)
            count = 0
            for language, (charset, mark) in SETS.items():
                mark = mark.encode(charset)
                rows = [(words, file, terminal, language) for words, file in cases[name] for terminal in (False, True)]
                if name == "ls":
                    # With other marks of a quotation. No name has one.
                    names = [part for part in NAMES if b"'" not in part][:3000]
                    rows.append((["-d", "--", *names], None, False, language + "_QQ"))
                    rows.append((["-s", "--quoting-style=locale", "-I*'*", "full"], None, False, language + "_QQ"))
                for words, file, terminal, other in rows:
                    said = []
                    # A language without a catalog is English, in the same character set.
                    for chosen in ("qzz", other):
                        shutil.rmtree(work / "there")
                        (work / "there").mkdir()
                        if file:
                            (work / file).unlink(missing_ok=True)
                        environment = {"PATH": os.environ["PATH"], "HOME": str(folder), "TZ": "UTC",
                                       "LC_ALL": f"{chosen}.{charset}"}
                        status, out = run(programs / name, name, words, environment, work, terminal)
                        out += (work / file).read_bytes() if file else b""
                        # The time and the rate of a transfer.
                        out = re.sub(rb"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d|[0-9.]+ [KMG]?B/s|in [0-9.]+s|\d[\dms. ]*s$", b"0", out, flags=re.M)
                        said.append((status, out))
                    english, translated = said
                    bare = translated[1].replace(mark, b"")
                    count += 1
                    problem = None
                    if mark not in translated[1]:
                        problem = "no translation is used"
                    elif (english[0], english[1]) != (translated[0], bare):
                        at = next((i for i, (a, b) in enumerate(zip(english[1], bare)) if a != b), min(len(bare), len(english[1])))
                        problem = f"differs at {at}: {english[1][max(0, at - 30):at + 40]!r} and {bare[max(0, at - 30):at + 40]!r}"
                    elif len(CONTROLS.findall(translated[1])) != len(CONTROLS.findall(english[1])):
                        problem = "other control characters"
                    if problem:
                        failed = True
                        shown = [ascii(word)[:20] for word in words[:3]]
                        print(f"  {name} {shown} in {charset}"
                              f"{' on a terminal' if terminal else ''}: {problem}")
            print(f"{name}: {count} pairs of runs")
    server.shutdown()
    sys.exit(failed)


if __name__ == "__main__":
    main()
