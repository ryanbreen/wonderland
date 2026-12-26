"""Make data/history.tar.xz, the revisions that history.py compares, from Wonderland's history.

    python3 userland/crates/bu-diff/tests/make_history.py [FILE]

Each pair is a Rust file before and after one commit of this repository that changed it, from
FIRST, which brought the code from Breenix, to LAST. A pair is left out when

- FIRST already has a file at that path, or more than a tenth of the long lines of either
  version are in some Rust file of FIRST, because code of Breenix can be older than the rules
  in CLEAN-ROOM.md;
- either version names a private address or a home directory, or has no lines.

Of the others, newest first, it takes 600 at equal distances. It needs the whole history.
"""
import io
import re
import subprocess
import sys
import tarfile
from pathlib import Path

FIRST = "8beb6ef2804c6cc5a0704cba0ea91a762b583609"  # December 21, 2026
LAST = "2bad9ebbffa38852ef60b9be9bdbfa348a678071"
PAIRS = 600
# A shorter line, such as a brace or `Ok(())`, says nothing about where it comes from.
LONG = 30
PRIVATE = re.compile(
    rb"/(?:Users|home)/\w"
    rb"|\b(?:10(?:\.\d{1,3}){3}|192\.168(?:\.\d{1,3}){2}|172\.(?:1[6-9]|2\d|3[01])(?:\.\d{1,3}){2})\b"
)
ROOT = Path(__file__).resolve().parents[4]
ARCHIVE = Path(__file__).resolve().parent / "data" / "history.tar.xz"


def git(*arguments, given=None):
    return subprocess.run(["git", *arguments], cwd=ROOT, input=given, check=True, stdout=subprocess.PIPE).stdout


def contents(names):
    """The contents of blobs, by name."""
    names = sorted(set(names))
    data = io.BytesIO(git("cat-file", "--batch", given="".join(f"{name}\n" for name in names).encode()))
    found = {}
    for name in names:
        said, kind, size = data.readline().split()
        assert (said.decode(), kind) == (name, b"blob")
        found[name] = data.read(int(size))
        data.read(1)
    return found


def long_lines(data):
    lines = (line.strip() for line in data.split(b"\n"))
    return [line for line in lines if len(line) >= LONG]


def main():
    first = {}
    for entry in git("ls-tree", "-r", "-z", FIRST).decode().split("\0"):
        if entry.endswith(".rs"):
            about, path = entry.split("\t")
            first[path] = about.split()[2]
    older = {line for data in contents(first.values()).values() for line in long_lines(data)}

    # Each change is `:MODE MODE BLOB BLOB M`, and then the path.
    log = git("log", "--no-merges", "--format=", "--raw", "-z", "--no-abbrev", "--no-renames", "--diff-filter=M",
              f"{FIRST}..{LAST}", "--", "*.rs").decode().split("\0")
    changes = [(about.split()[2:4], path) for about, path in zip(log[::2], log[1::2])]
    changes = [blobs for blobs, path in changes if path not in first]
    data = contents(blob for blobs in changes for blob in blobs)

    def fits(blob):
        lines = long_lines(data[blob])
        known = sum(line in older for line in lines)
        return bool(lines) and known * 10 <= len(lines) and not PRIVATE.search(data[blob])

    usable = {blob for blob in data if fits(blob)}
    pairs = [blobs for blobs in changes if usable.issuperset(blobs) and blobs[0] != blobs[1]]
    chosen = pairs[::len(pairs) // PAIRS][:PAIRS]
    assert len(chosen) == PAIRS

    with tarfile.open(sys.argv[1] if len(sys.argv) > 1 else ARCHIVE, "w:xz", format=tarfile.USTAR_FORMAT,
                      preset=9) as archive:
        for number, blobs in enumerate(chosen):
            for name, blob in zip(("before", "after"), blobs):
                member = tarfile.TarInfo(f"{number:03d}/{name}")
                member.size = len(data[blob])
                archive.addfile(member, io.BytesIO(data[blob]))
    print(f"{len(changes)} changes of files that began here, {len(pairs)} usable, {PAIRS} taken")


if __name__ == "__main__":
    main()
