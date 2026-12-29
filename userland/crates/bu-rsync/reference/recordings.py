#!/usr/bin/env python3
"""Make the recordings in tests/recordings: recordings.py FOLDER [NAME...]

Runs as root in a container with rsync, setfacl, and setfattr. NAME.rec is what the two programs said, and
NAME.batch is a batch file that rsync wrote.
contents.txt has a part for each recording: its name, how rsync was run, how it ended, and what was in the
source folder, a line "MODE SIZE SECONDS NAME" for each thing, or for those with the names 0 to N if they are alike. With names, only those are made, and take the place
of the ones in the folder.
"""
import hashlib
import os
import shutil
import sys
import threading

from lab import build, d, f, h, l, node, rsync, users

LAB = "/tmp/lab"
TEXT = b"".join(b"line %d of a small file\n" % i for i in range(120))
NEAR = TEXT[:1000] + b"??" + TEXT[1002:]
NOISE = bytes((i * i * 7 + i // 3) & 255 for i in range(3000))
CONFIG = """use chroot = no
motd file = motd
uid = 0
gid = 0
[open]
path = /tmp/lab
comment = a module for all
read only = no
timeout = 40
[locked]
path = /tmp/lab
auth users = second
secrets file = secrets
"""
MIXED = {
    "one": f(TEXT), "two": f("two\n", t=1_111_111_111), "empty": f(), "folder": d(), "folder/three": f(NOISE),
    "folder/deeper": d(mode=0o700), "folder/deeper/four": f("four\n", mode=0o600), "folder/link": l("../one"),
    "other": d(), "other/five": f("five\n"), "Z": f("last\n", mode=0o755),
}
CHANGED = {
    **{name: MIXED[name] for name in ("two", "empty", "folder", "folder/deeper", "other")}, "one": f(NEAR, t=5),
    "folder/three": f(NOISE[500:] + b"more", t=5), "extra": f("not in the source"), "gone": d(), "gone/x": f("x"),
}
OWNED = {
    "a": f("a", uid=1001, gid=1002), "b": f("b", uid=1001, gid=0), "c": f("c", uid=70000, gid=80000),
    "d": d(uid=1002, gid=1001), "d/e": f("e", uid=1002, gid=1001),
}
LINKED = {"a": f("linked\n"), "b": h("a"), "c": f("alone\n"), "d": d(), "d/e": h("a"), "d/f": f("pair\n"), "d/g": h("d/f")}
NODES = {"block": node("b", 7, 1), "char": node("c", 1, 300), "far": node("c", 300, 70000), "pipe": node("p"), "socket": node("s")}
NODES_LINKED = {
    "disk": node("b", 7, 1), "file": f("linked\n"), "tape": node("c", 9, 1), "file2": h("file"), "tape2": node("c", 9, 3),
    "disk2": h("disk"), "disk3": node("b", 7, 2), "zero": node("c", 0, 5),
}
DEEP = {"/".join(["d%d" % i for i in range(n)]): d() for n in range(1, 7)}
DEEP.update({"d0/x": f("x"), "d0/d1/y": f("y"), "d0/d1/d2/d3/z": f("z"), "e": d(), "e/a": f("a"), "e-": f("e"), "m": f("m")})
XATTRS = {
    "a": f("a", x={"user.short": b"1234", "user.long": b"v" * 100}), "b": f("b", x={"user.short": b"1234", "user.long": b"v" * 100}),
    "c": f("c", x={"user.other": b""}), "d": d(x={"user.short": b"x"}),
}
ACLS = {"a": f("a", acl="u:1001:rw,g:1002:r"), "b": f("b", acl="u:1001:rw,g:1002:r"), "c": f("c", acl="u:70000:x"), "d": d()}
TIMES = {
    "nanos": f("n", ns=123_456_789), "old": f("o", t=-5), "zero": f("z", t=0), "far": f("f", t=2**32 + 7), "d": d(ns=5),
}
# Behind the list of a come 998 entries, one more, and one more.
ASKED = {f"{name}/{i}": f() for name, count in (("a", 2), ("b", 900), ("c", 98), ("d", 1), ("e", 1), ("f", 1)) for i in range(count)}
ENDED = {**{f"a/{i}": f() for i in range(1000)}, "b/0": f()}
NAMES = {"a": f("1"), "ab": f("2"), "abc": f("3"), "x" * 200: f("4"), "x" * 200 + "y": f("5"), "a b": f("6"), "\u00e9": f("7")}


def plan():
    """Name, options, source, target, and way or paths."""
    for p in range(27, 33):
        yield f"first-{p}", f"-rlpt --protocol={p}", MIXED, {}, "push"
        yield f"changed-{p}", f"-rlpt --delete --protocol={p}", MIXED, CHANGED, "pull"
    for p in (27, 28, 30, 32):
        yield f"owners-{p}", f"-rog --protocol={p}", OWNED, {}, "push"
        yield f"hard-links-{p}", f"-rtH --protocol={p}", LINKED, {}, "push"
        yield f"devices-{p}", f"-rD --protocol={p}", NODES, {}, "pull"
        yield f"sums-in-list-{p}", f"-rc --protocol={p}" + (" --checksum-choice=md5" if p > 29 else ""), MIXED, CHANGED, "push"
        yield f"rules-{p}", ["-r", "--delete", "--exclude=on*", "--include=two", "-f- /other/", f"--protocol={p}"], MIXED, CHANGED, "pull"
    for p in (30, 32):
        yield f"linked-devices-{p}", f"-rDH --protocol={p}", NODES_LINKED, {}, [f"src/{name}" for name in NODES_LINKED] + ["lab:dst/"]
    yield "numeric", "-rog --numeric-ids", OWNED, {}, "pull"
    yield "deep", "-rt", DEEP, {}, "push"
    yield "not-in-parts", "-rt --no-inc-recursive", DEEP, {"d0": d(), "d0/x": f("x")}, "pull"
    yield "xattrs", "-rX", XATTRS, {"a": f("a", x={"user.short": b"1234", "user.long": b"w" * 100})}, "push"
    yield "acls", "-rA", ACLS, {}, "pull"
    yield "times", "-rtU", TIMES, {}, "push"
    yield "names", "-r", NAMES, {}, "push"
    for name in ("zlib", "zlibx", "lz4", "zstd"):
        yield f"packed-{name}", f"-rlt --compress-choice={name}", MIXED, CHANGED, "push"
    yield "packed-27", "-rltz --protocol=27", MIXED, CHANGED, "pull"
    for name in ("sha1", "md4", "xxh64", "none"):
        yield f"sum-{name}", f"-rlt --checksum-choice={name}", MIXED, CHANGED, "push"
    for p in (27, 32):
        yield f"append-{p}", f"-r --append --protocol={p}", {"a": f(TEXT)}, {"a": f(TEXT[:900], t=5)}, "push"
    yield "append-verify", "-r --append-verify --checksum-choice=md5", {"a": f(TEXT)}, {"a": f(NEAR[:1500], t=5)}, "push"
    yield "dry-run", "-rltni", MIXED, CHANGED, "push"
    yield "similar", "-rty", {"a": f(TEXT)}, {"b": f(NEAR, t=5)}, "push"
    yield "partial", "-rt --partial-dir=.part", {"a": f(TEXT)}, {".part": d(), ".part/a": f(NEAR, t=5)}, "pull"
    yield "in-place", "-rt --inplace --backup", {"a": f(TEXT)}, {"a": f(NEAR, t=5)}, "push"
    yield "moved", "-rt --remove-source-files", MIXED, {}, "push"
    yield "names-from-us", "-t --files-from=names", MIXED, {}, "pull"
    yield "names-from-us-30", "-t --files-from=names --protocol=30", MIXED, {}, "pull"
    yield "names-from-them-28", "-t --files-from=:names --protocol=28", MIXED, {}, "push"
    yield "relative", "-rR", MIXED, {}, ["src/./folder/deeper", "lab:dst/"]
    for p in (29, 32):
        yield f"relative-dot-{p}", f"-rR --protocol={p}", MIXED, {}, ["./folder/deeper", "other", "lab:../dst/"]
    yield "relative-bare", "-rR --no-implied-dirs", MIXED, {}, ["src/./folder/deeper", "lab:dst/"]
    yield "accessed-28", "-rtU --protocol=28", TIMES, {}, "push"
    yield "warned", "-rt --stderr=client --delete-before --max-delete=1", MIXED, CHANGED, "push"
    yield "secluded", "-rst", MIXED, {}, "pull"
    yield "converted", "-rt --iconv=utf8,latin1", {"\u00e9": f("e"), "\u00fc": d(), "\u00fc/o": f("o"), "p": f("p")}, {}, "push"
    yield "waiting", "-rc --timeout=2 --checksum-choice=sha1", {"a": f(4 * 10**9), "b": f("b")}, {"a": f(4 * 10**9, t=5)}, "push"
    yield "vanished", "-rc --checksum-choice=sha1", {"a": f(4 * 10**9), "b": f("b")}, {"a": f(4 * 10**9, t=5)}, "pull"
    yield "daemon-list", "", {}, {}, ["lab::"]
    yield "daemon-27", "-rt --protocol=27", MIXED, {}, ["lab::open/src/", "dst/"]
    yield "daemon-32", "-rt", MIXED, CHANGED, ["src/", "lab::open/dst/"]
    yield "daemon-password", "-rt --password-file=pw", MIXED, {}, ["second@lab::locked/src/", "dst/"]
    yield "daemon-password-29", "-rt --password-file=pw --protocol=29", MIXED, {}, ["second@lab::locked/src/", "dst/"]
    yield "daemon-early", "-rt --early-input=names", MIXED, {}, ["src/", "lab::open/dst/"]
    yield "daemon-unknown", "-rt", {}, {}, ["lab::none/src/", "dst/"]
    for p in (27, 29, 30, 32):
        yield f"batch-{p}", f"-rlpt --delete --write-batch=batch --protocol={p}", MIXED, CHANGED, "push"
    yield "batch-pulled", "-rlpt --delete --write-batch=batch", MIXED, CHANGED, "pull"
    yield "batch-packed", "-rltz --write-batch=batch", MIXED, CHANGED, "push"
    yield "batch-owned", "-rlptgoDHAX --write-batch=batch", {**OWNED, **LINKED, **ACLS, **XATTRS}, {}, "push"
    yield "batch-only", "-rlt --only-write-batch=batch", MIXED, CHANGED, "push"
    yield "parts-asked", "-rt", ASKED, {name: it for name, it in ASKED.items() if name[0] in "bcde" and name != "b/0"}, "pull"
    yield "parts-ended", "-rt", ENDED, ENDED, "pull"
    yield "daemon-refused", "-rt --password-file=wrong", {}, {}, ["second@lab::locked/src/", "dst/"]


def write(name, text, mode=0o644):
    with open(name, "w", encoding="utf-8") as out:
        out.write(text)
    os.chmod(name, mode)


def contents():
    """A line for the source folder and for each thing in it."""
    for folder, folders, files in os.walk("src"):
        infos = {os.lstat(os.path.join(folder, name)) for name in files}
        alike = {f"{info.st_mode:o} {info.st_size} {info.st_mtime_ns // 10**9}" for info in infos}
        if len(files) > 1 and len(alike) == 1 and set(files) == set(map(str, range(len(files)))):
            yield f"{alike.pop()} {os.path.relpath(folder, 'src')}/{{0..{len(files) - 1}}}\n"
            files = []
        for name in [folder, *(os.path.join(folder, name) for name in files + [n for n in folders if os.path.islink(n)])]:
            info = os.lstat(name)
            yield f"{info.st_mode:o} {info.st_size} {info.st_mtime_ns // 10**9} {os.path.relpath(name, 'src')}\n"


def run(name, options, way, env=None):
    paths = way if isinstance(way, list) else None
    env = {"RELAY_CONFIG": "daemon.conf", **(env or {})}
    if name not in ("first-32", "changed-32", "daemon-32"):  # MD5, which our decoder can make
        env["RSYNC_CHECKSUM_LIST"] = "md5 md4 sha1 xxh64 none"
    # What the server says when it has heard so much, and what the client says. All that waits goes to the server at once,
    # for in the middle of a message it sends lists without a limit.
    drip = {"parts-asked": ">:1000000", "parts-ended": "<:32"}.get(name)
    if drip:
        env["RELAY_DRIP"] = drip
    folder = "src" if name.startswith("relative-dot") else "."
    return rsync(f"{LAB}/{name}.rec", options, way, paths, env=env, cwd=folder)


def main():
    target = os.path.abspath(sys.argv[1])
    chosen = sys.argv[2:]
    old = []
    if chosen:
        with open(f"{target}/contents.txt", encoding="utf-8") as text:
            old = text.read().rstrip("\n").split("\n\n")
    else:
        shutil.rmtree(target, ignore_errors=True)
        os.makedirs(target)
    shutil.rmtree(LAB, ignore_errors=True)
    os.makedirs(LAB)
    os.chdir(LAB)
    users()
    write("daemon.conf", CONFIG)
    write("motd", "Good day.\n")
    write("secrets", "second:not a secret\n", 0o600)
    write("pw", "not a secret\n", 0o600)
    write("wrong", "a guess\n", 0o600)
    write("names", "folder/three\ntwo\nother\n")
    everything = list(plan())
    for p in (27, 32):  # a second round: a byte of the sum of the file is changed on the way
        everything.append((f"again-{p}", f"-rt --protocol={p} --checksum-choice=md5", {"a": f(TEXT), "b": f("b")},
                           {"a": f(NEAR, t=5)}, "push"))
    notes = []
    for name, options, src, dst, way in everything:
        if chosen and name not in chosen:
            notes += [part + "\n" for part in old if part.split("\n")[0] == name]
            continue
        options = (options.split() if isinstance(options, str) else options) + ["--checksum-seed=1234567"]
        if name.startswith("daemon"):
            options.append("--no-motd")
        build("src", src)
        build("dst", dst)
        listed = "".join(sorted(contents()))
        if name == "vanished":  # after the list, while the other side makes the sum of its a
            threading.Timer(2.4, os.unlink, ["src/b"]).start()
        done = run(name, options, way)
        if name.startswith("again"):
            spoiled = "%d:%02x" % find_sum(name + ".rec")
            build("dst", dst)
            done = run(name, options, way, {"RELAY_REPLACE": ">:" + spoiled})
        if name.startswith("batch-"):
            shutil.copy("batch", f"{target}/{name}.batch")
        if name == "batch-only" or not name.startswith("batch-"):
            shutil.copy(name + ".rec", target)
        paths = way if isinstance(way, list) else ["src/", "lab:dst/"] if way == "push" else ["lab:src/", "dst/"]
        notes.append(f"{name}\nrsync {' '.join([*options, *paths])}\nexit {done.returncode}\n{listed}")
        print(name, done.returncode, os.path.getsize(name + ".rec"), done.stdout.decode(errors="replace").replace("\n", "|")[:100])
    write(f"{target}/contents.txt", "\n".join(notes))


def find_sum(name):
    """Where the MD5 sum of the first file stands in what the client wrote, and its first byte with a bit changed."""
    with open(name, "rb") as recording:
        rest = recording.read().split(b"\n\n", 1)[1]
    said = b""
    while rest:
        size = int.from_bytes(rest[5:9], "little")
        said += rest[9:9 + size] if rest[:1] == b">" else b""
        rest = rest[9 + size:]
    whole = hashlib.md5(TEXT).digest()
    return said.index(whole), whole[0] ^ 1


main()
