#!/usr/bin/env python3
"""Whether our commands say the same as Debian's in other languages, without showing what Debian's say.

    python3 scripts/compare-languages.py OURS [NAME...]

OURS is a folder with our programs. It runs as root in a container of Debian that has the originals,
their translations, and the locales below (docs/translations.md says how to make one).

Each case runs the original and ours in C first. A case whose English is not the same says nothing about
languages, and is named. Then both run in each locale. The translations of the originals are under those
programs' licenses, so the outputs stay in memory, nothing of them is printed, and the answer is only
`equal` or `differs`, with the numbers of the lines that differ. `marks` after one says that only its
punctuation does, `English` that the original's line is as in C, and `ours is English` the opposite.
Numbers and speeds in an output count as equal, because they change. Of a case whose English is not the
same, such as the database of make, it says how many of our lines in another language the original has too.
"""
import http.server
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

LOCALES = ["de_DE.UTF-8", "ja_JP.UTF-8", "ru_RU.UTF-8", "de_DE.ISO-8859-1", "ja_JP.EUC-JP", "ru_RU.KOI8-R"]

# The arguments of each case, as the shell would take them. SITE is the address of a server of ours.
CASES = {
    "ls": ["nothing", "--color=purple .", "-w x", "--sort=x", "--time-style=x -l", "-l", "--nothing", "-j", "-la folder",
           "--block-size=x", "--t"],
    "cp": ["", "one", "one one", "folder there", "nothing there", "one two three", "-v one there", "--backup=x one two",
           "-t one two", "--nothing", "-j", "-s folder/a there/b", "one folder/a/b", "-r folder folder/inside", "-T one",
           "--sparse=x one there", "--update=none-fail one two"],
    "mv": ["", "one", "one one", "nothing there", "folder folder/inside", "-v one there", "one two three", "folder one"],
    "install": ["", "one", "-m x one there", "-o nobody1 one there", "folder there", "-d -s folder", "-v one there"],
    "grep": ["", "-E '(' one", "'\\(' one", "-m x a one", "-A x a one", "a nothing", "a folder", "root binary", "--nothing",
             "-P '(' one", "--binary-files=x a one", "-E '[[:x:]]' one", "'[:space:]' one", "-E 'a{1' one", "-E 'a{2,1}' one",
             "-d x a one", "-EF a one"],
    "make": ["-f nothing", "", "-f rules", "-f rules absent", "-f rules fails", "-k -f rules fails other", "-f rules circle",
             "-f rules old", "-f tabs", "-C folder", "-C nothing", "-w -f rules other", "-f rules -j x", "-q -f rules other",
             "-t -f rules other", "-f open", "-f endless", "-i -f rules fails", "-f twice", "-pq -f rules other"],
    "wget": ["", "SITE/one", "-nv SITE/one", "SITE/absent", "-S SITE/one", "--spider SITE/one", "-c SITE/one -O one",
             "-i nothing", "-t x SITE", "--nothing", "-N SITE/one", "-nc SITE/one", "ftp:", "http://localhost:1/", "-r -q SITE",
             "--progress=x SITE/one", "-b -c", "--post-data=a --post-file=b SITE/one", "-O folder SITE/one", "-o log SITE/one", "-o log SITE/absent"],
    "useradd": ["Root:", "root", "-g nothing someone", "-u x someone", "-u 0 someone", "-e x someone", "-s relative someone",
                "-G nothing someone", "-d relative someone", "-f x someone", "-Z x someone", "-f 1 -p a:b someone"],
}

RULES = """all: other
other: one
\tcat one
fails:
\tfalse
circle: round
round: circle
\ttrue
old: absent
"""


class Site(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


def furnish(folder):
    """The files that the cases name."""
    (folder / "folder/a").mkdir(parents=True)
    (folder / "folder/file").write_text("a\n")
    (folder / "one").write_text("a line\n")
    (folder / "two").write_text("another\n")
    (folder / "binary").write_bytes(b"root\0\n")
    (folder / "rules").write_text(RULES)
    (folder / "tabs").write_text("all:\n        true\n")
    (folder / "open").write_text("ifdef A\nall:\n")
    (folder / "endless").write_text("A = $(A)\nall: $(A)\n")
    (folder / "twice").write_text("all:\n\ttrue\nall:\n\tfalse\n")
    for path in [folder / "one", folder / "two"]:
        os.utime(path, (1_700_000_000, 1_700_000_000))


def said(program, name, case, locale, site):
    """What a program says in a folder of its own, and its exit status, without its numbers."""
    with tempfile.TemporaryDirectory() as folder:
        furnish(Path(folder))
        words = subprocess.run(["sh", "-c", 'eval "set -- $1"; printf "%s\\0" "$@"', "sh", case],
                               capture_output=True, check=True).stdout.split(b"\0")[:-1]
        words = [word.replace(b"SITE", site.encode()) for word in words if case]
        done = subprocess.run([name.encode(), *words], executable=program, cwd=folder, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60,
                              env={"PATH": os.environ["PATH"], "LC_ALL": locale, "HOME": folder, "TZ": "UTC"})
        log = Path(folder, "log")
        out = done.stdout + (log.read_bytes() if log.exists() else b"")
        out = out.replace(folder.encode(), b"HERE").replace(str(program).encode(), name.encode())
        out = re.sub(rb" *[0-9][0-9.,]* ?[KMG]?(?=B/s|=)", b" 0", out)
        return done.returncode, re.sub(rb"[0-9]+", b"0", out)


def difference(original, ours, english):
    """Which lines differ, and how."""
    if original[0] != ours[0]:
        return "the status"
    lines = [out[1].splitlines() for out in (original, ours, english)]
    if len(lines[0]) != len(lines[1]):
        return f"{len(lines[1])} lines, not {len(lines[0])}"
    found = []
    for at, (theirs, own) in enumerate(zip(*lines[:2])):
        if theirs != own:
            letters = [re.sub(rb"[\x00-/:-@\[-`{-~]|\xc2[\xa0-\xbf]|\xe2\x80.|\xe3\x80.|[\xa0-\xbf]", b"", line)
                       for line in (theirs, own)]
            how = " marks" if letters[0] == letters[1] else ""
            how += " English" if theirs in lines[2] else ""
            how += " ours is English" if own in lines[2] else ""
            found.append(f"{at + 1}{how}")
    return "line " + ", ".join(found)


def shared(answers, plain):
    """How many of our lines in this language the original has too. Each is an output here and one in C."""
    theirs, own = (set(here[1].splitlines()) - set(english[1].splitlines()) for here, english in zip(answers, plain))
    return f"{len(own & theirs)} of our {len(own)} lines"


def main():
    if len(sys.argv) < 2 or sys.argv[1].startswith("-"):
        sys.exit(__doc__)
    ours, names = Path(sys.argv[1]), sys.argv[2:] or list(CASES)
    with tempfile.TemporaryDirectory() as folder:
        (Path(folder) / "one").write_text("a line\n")
        (Path(folder) / "index.html").write_text('<a href="one">one</a>\n')
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), lambda *a: Site(*a, directory=folder))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        site = f"http://127.0.0.1:{server.server_address[1]}"
        for name in names:
            original = shutil.which(name)
            counts, differing, english = dict.fromkeys(LOCALES, 0), {}, []
            for case in CASES[name]:
                plain, own = (said(program, name, case, "C", site) for program in (original, ours / name))
                if plain != own:
                    found = [shared([said(program, name, case, locale, site) for program in (original, ours / name)],
                                    (plain, own)) for locale in LOCALES]
                    english.append(f"{case}: " + ", ".join(f"{how} in {locale}" for how, locale in zip(found, LOCALES)))
                    continue
                for locale in LOCALES:
                    answers = [said(program, name, case, locale, site) for program in (original, ours / name)]
                    if answers[0] == answers[1]:
                        counts[locale] += 1
                    else:
                        how = difference(*answers, plain)
                        differing.setdefault((case, how), []).append(locale)
            whole = len(CASES[name]) - len(english)
            print(f"{name}: of {whole} cases, equal " + ", ".join(f"{n} in {locale}" for locale, n in counts.items()))
            for case in english:
                print(f"  English differs: {name} {case}")
            for (case, how), locales in differing.items():
                print(f"  differs: {name} {case}: {how} in {', '.join(locales)}")
        server.shutdown()


if __name__ == "__main__":
    main()
