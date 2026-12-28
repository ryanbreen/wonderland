#!/usr/bin/env python3
"""Record copies of random folders with random options: random_copies.py FOLDER FIRST COUNT [PROTOCOL]

Each number from FIRST on gives a conversation, FOLDER/NUMBER.rec, and FOLDER/NUMBER.txt says how
rsync was run and what it said. The same number gives the same folders and options.
"""
import os
import random
import subprocess
import sys
import tempfile

from lab import build, d, f, h, l, node, rsync, users, WHEN

WORDS = ["a", "b", "ab", "a.b", "a-b", "a b", "abc", "z", "Z", "_x", ".hid", "\u00e9", "0", "long" * 9, "x" * 150]
SIZES = [0, 0, 1, 2, 5, 40, 127, 128, 255, 256, 699, 700, 701, 1400, 5000, 16383, 16384, 32767, 32768, 40000, 70000]
TIMES = [WHEN, WHEN, WHEN, 0, 1, 2**31 - 1, 1_700_000_000, 1_234_567_890, -5, 2**32 + 7]


def content(r, size):
    kind = r.randrange(3)
    if kind == 0:
        return r.randbytes(size)
    if kind == 1:
        return (b"The same line again and again.\n" * (size // 31 + 1))[:size]
    return bytes(r.choice(b"abcdefgh \n") for _ in range(size))


def attributes(r, o):
    x = {}
    if o["X"] and r.random() < .5:
        for name in r.sample(["user.a", "user.b", "user.long-name", "user.c"], r.randrange(1, 4)):
            x[name] = r.randbytes(r.choice([0, 1, 5, 31, 32, 33, 300]))
    acl = None
    if o["A"] and r.random() < .5:
        acl = ",".join(r.sample(["u:1001:rw", "u:1002:r", "g:1001:rx", "g:4:w", "m::rwx", "u:first:x"], r.randrange(1, 3)))
        acl = acl.replace("u:1001:rw,u:first:x", "u:1001:rw").replace("u:first:x,u:1001:rw", "u:1001:rw")
    return dict(x=x, acl=acl)


def one(r, o):
    common = dict(t=r.choice(TIMES), uid=r.choice([0, 0, 1001, 1002, 70000]), gid=r.choice([0, 0, 1001, 1002, 3, 80000]),
                  ns=r.choice([0, 0, 1, 999, 500_000_000, 123_456_789]))
    kind = r.random()
    if kind < .78:
        return f(content(r, r.choice(SIZES)), mode=r.choice([0o644, 0o644, 0o600, 0o755, 0o4711, 0o444]),
                 **common, **attributes(r, o))
    if kind < .88:
        return l(r.choice(["a", "b/c", "../x", "/abs/olute", "n" * 200]), **common)
    if kind < .92:
        return node("c", r.choice([1, 1, 5, 300]), r.choice([3, 5, 255, 256, 70000]), **common)
    if kind < .95:
        return node("b", r.choice([1, 1, 7, 300]), r.choice([0, 1, 255, 256, 70000]), **common)
    return node(r.choice("ps"), **common)


def tree(r, o):
    out, folders = {}, [""]
    for _ in range(r.choice([0, 1, 3, 8, 20, 60])):
        base = r.choice(folders)
        name = base + r.choice(WORDS) + r.choice(["", "", str(r.randrange(100))])
        if name in out:
            continue
        if r.random() < .2 and name.count("/") < 5:
            out[name] = d(mode=r.choice([0o755, 0o755, 0o700, 0o2775]), t=r.choice(TIMES), uid=r.choice([0, 1001]),
                          gid=r.choice([0, 1002]), **attributes(r, o))
            folders.append(name + "/")
        else:
            out[name] = one(r, o)
    files = [name for name, e in out.items() if e["kind"] not in "dh"]
    for name in r.sample(files, min(len(files), r.choice([0, 0, 1, 3]))):
        out[r.choice(folders) + r.choice(WORDS) + ".link"] = h(name)
    return out


def changed(r, o, src):
    """What the receiver has: most of the same, with changes in all places."""
    out = {}
    for name, e in src.items():
        if r.random() < .15 or e["kind"] == "h" and e["target"] not in out:
            continue
        if any(out.get(part, d())["kind"] != "d" for part in parents(name)):
            continue
        e = dict(e)
        way = r.randrange(9)
        if e["kind"] == "f":
            data = bytearray(e["data"])
            if way == 0 and data:
                data[0] ^= 1
            elif way == 1 and data:
                data[len(data) // 2] ^= 1
            elif way == 2 and data:
                data[-1] ^= 1
            elif way == 3:
                data = data[len(data) // 2:] + data[:len(data) // 2]
            elif way == 4:
                data = data[:len(data) * 3 // 4]
            elif way == 5:
                data[len(data) // 3:len(data) // 3] = b"put in"
            e["data"] = bytes(data)
            if way < 6:
                e["t"] = r.choice([e["t"], 5])
            elif way == 6:
                e["mode"], e["uid"] = 0o640, 1002
        elif way == 0:
            e = one(r, o) if e["kind"] != "d" else e
        out[name] = e
    for _ in range(r.choice([0, 0, 1, 4])):
        out.setdefault("extra" + str(r.randrange(50)), r.choice([one(r, o), d()]))
    return out


def parents(name):
    parts = name.split("/")
    return ["/".join(parts[:i]) for i in range(1, len(parts))]


def options(r, protocol, way):
    p = protocol or r.choice([27, 28, 29, 30, 31, 32, 32, 32, 32, 32])
    o = dict.fromkeys("AXHpz", False)
    out = [] if p == 32 and r.random() < .5 else ["--protocol=%d" % p]

    def some(chance, *more):
        if r.random() < chance:
            out.append(r.choice(more))
            return True
        return False
    letters = "r" if r.random() < .93 else "d"
    for letter, chance in dict(l=.7, p=.5, t=.7, o=.5, g=.5, D=.5, c=.15, U=.15 if p >= 30 else 0, O=.05, J=.05, u=.05, W=.1, S=.1,
                               I=.1, n=.12, i=.1, v=.15, R=.08, x=.03, m=.08, y=.08, K=.03, E=.05).items():
        if r.random() < chance:
            letters += letter
    for letter in "AXH":
        if r.random() < .2 and (p >= 30 or letter == "H"):
            letters += letter
            o[letter] = True
    out.append("-" + letters)
    if p >= 30:
        some(.4, "--checksum-choice=md5", "--checksum-choice=md5", "--checksum-choice=md4", "--checksum-choice=sha1",
             "--checksum-choice=xxh64", "--checksum-choice=xxh3", "--checksum-choice=xxh128", "--checksum-choice=xxh64,md5",
             *([] if "c" in letters else ["--checksum-choice=none", "--checksum-choice=md5,none"]))
        some(.3, "-z", "--zc=zlib", "--zc=zlibx", "--zc=lz4", "--zc=zstd", "--zc=zstd")
    else:
        some(.3, "-z", "--zc=zlib", "--zc=zlibx", "-zz")
    some(.3, "--no-inc-recursive")
    some(.4, "-B700", "-B1400", "-B128", "-B10000", "-B40")
    if letters[0] == "r" and some(.3, "--delete", "--delete-before", "--delete-after", "--delete-delay", "--delete-excluded"):
        some(.2, "--max-delete=1", "--force", "--ignore-errors")
    some(.1, "--checksum-seed=1", "--checksum-seed=2000000000", "--checksum-seed=-7")
    some(.1, "--numeric-ids")
    some(.1, "--inplace", "--append", "--append-verify", "--partial", "--partial-dir=.part", "--delay-updates")
    some(.07, "--backup", "--backup-dir=old", "--suffix=.old")
    some(.1, "--existing", "--ignore-existing", "--size-only", "--max-size=1000", "--min-size=100", "--ignore-times")
    some(.07, "--remove-source-files")
    some(.1, "--stats", "--progress", "-vv", "-vvv", "--info=all2", "-ii", "--stderr=client")
    some(.05, "--timeout=60", "--bwlimit=100000", "--fsync", "--mkpath", "--omit-dir-times")
    some(.05, "--usermap=1001:1002", "--chown=1001:1002", "--chmod=u+w", "--fake-super", "--super")
    some(.04, "--copy-links", "--safe-links", "--munge-links", "--copy-unsafe-links")
    some(.05, "-s", "--old-args")
    for _ in range(r.choice([0, 0, 0, 0, 1, 3])):
        out.append(r.choice(["--exclude=a*", "--include=*b", "--exclude=/z", "--filter=- *.b", "--filter=P extra1*",
                             "--filter=H _x", "--filter=:- .rules", "--exclude=Z/", "--filter=-! */", "-C", "--filter=S,/ x"]))
    if some(.08, "--compare-dest=../other", "--link-dest=../other", "--copy-dest=../other") and p >= 29:
        some(.4, "--compare-dest=../dst", "-yy")
    some(.08, "--iconv=utf8,latin1", "--iconv=utf8,utf8")
    return out, o


def record(folder, number, protocol):
    r = random.Random(number)
    way = r.choice(["push", "pull"])
    # Over a remote shell, or with a daemon.
    far = r.choice(["lab:", "lab:", "lab:", "lab::all/"])
    opts, o = options(r, protocol, way)
    src = tree(r, o)
    build("src", src)
    dst = {} if r.random() < .4 else changed(r, o, src)
    build("dst", dst)
    build("other", changed(r, o, src) if any("../other" in word for word in opts) else {})
    if r.random() < .08 and src:
        names = r.sample(sorted(src), min(len(src), 5))
        with open("names", "w", encoding="utf-8") as out:
            out.write("".join(name + "\n" for name in names))
        opts.append("--files-from=" + r.choice(["names", ":names" if far == "lab:" else ":/names"]))
    name = f"{folder}/{number}"
    paths = ["src/", far + "dst/"] if way == "push" else [far + "src/", "dst/"]
    opts.append("--no-motd") if far == "lab::all/" else None
    try:
        done = rsync(name + ".rec", opts, paths=paths, env={"RELAY_CONFIG": "daemon.conf"})
        status, said = done.returncode, done.stdout
    except subprocess.TimeoutExpired:
        status, said = "time", b""
    with open(name + ".txt", "wb") as out:
        out.write(f"{way} {far} {' '.join(opts)}\nstatus {status}\n".encode() + said)
    return status


def main():
    folder, first, count = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
    protocol = int(sys.argv[4]) if len(sys.argv) > 4 else None
    os.makedirs(folder, exist_ok=True)
    folder = os.path.abspath(folder)
    work = tempfile.mkdtemp(prefix="copies.")
    os.chdir(work)
    users()
    with open("daemon.conf", "w", encoding="utf-8") as out:
        out.write(f"use chroot = no\nuid = 0\ngid = 0\n[all]\npath = {work}\nread only = no\nmunge symlinks = no\ncharset = utf8\n")
    seen = {}
    for number in range(first, first + count):
        status = record(folder, number, protocol)
        seen[status] = seen.get(status, 0) + 1
    print("statuses", seen)


main()
