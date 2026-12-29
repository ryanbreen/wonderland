#!/usr/bin/env python3
"""Random copies that replace, move, and delete files, and what is lost in them.

kept_copies.py KIND FIRST COUNT PROGRAM [OTHER]

Each number from FIRST on gives folders and options, the same ones for the same number. Every file has content of
its own, so that it can be found again wherever a backup has put it. KIND is
    plain   PROGRAM must not lose a file that OTHER keeps, beyond the rules in `lost`
    full    the destination has little room (run this one in `unshare -rm`, for it mounts a small file system)
    ended   a signal ends one of the two sides while the files are on their way
"""
import collections
import hashlib
import os
import random
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time

WORDS = ["a", "b", "c", "a~", "b~", "c.old", "f1", "f2", "f3", "old", ".part", "d", "e"]
OLD, NEW = 1_600_000_000, 1_700_000_000


def names(r, count):
    """Files and folders: a name of a file never stands ahead of another name."""
    out = {}
    for _ in range(count):
        name = "/".join(r.choice(WORDS) for _ in range(r.choice([1, 1, 2, 2, 3])))
        parts = name.split("/")
        above = ["/".join(parts[:i]) for i in range(1, len(parts))]
        if name in out or any(out.get(part, "d") != "d" for part in above):
            continue
        out.update((part, "d") for part in above)
        out[name] = r.choice("ffffffffdlp")
    return out


class Folders:
    def __init__(self, r, kind):
        self.r, self.kind, self.count = r, kind, 0
        self.sizes = [0, 5, 700, 5000, 30000, 60000] if kind == "plain" else [5, 5000, 30000, 60000, 90000]
        self.src = self.fill(names(r, r.choice([1, 3, 8, 15])), None, NEW)
        self.dst = self.fill(names(r, r.choice([0, 2, 5])), None, OLD)
        # Most of the names are on both sides.
        for name, it in self.src.items():
            above = name.rpartition("/")[0]
            if r.random() < .7 and name not in self.dst and (not above or self.dst.get(above, ("",))[0] == "d"):
                self.dst[name] = self.other(it)
        self.others = [{name: self.other(it) for name, it in self.src.items()
                        if name.count("/") == 0 and r.random() < .7 and it[0] != "d"} for _ in range(2)]
        # Further names of files of the source, and of the destination.
        self.links = [self.pairs(self.src), self.pairs(self.dst)]

    def bytes(self):
        self.count += 1
        size = self.r.choice(self.sizes)
        return (b"%d.%d\n" % (self.r.getrandbits(40), self.count)) + self.r.randbytes(size)

    def fill(self, kinds, _, when):
        return {name: (kind, self.bytes() if kind == "f" else b"", when + self.r.choice([0, 0, 5])) for name, kind in kinds.items()}

    def other(self, it):
        kind, data, when = it
        way = self.r.randrange(5)
        if kind != "f" or way == 0:
            return it
        if way == 1:
            return ("f", data, when - 50)
        if way == 2:
            return ("f", self.bytes(), when + self.r.choice([-50, 50]))
        if way == 3:
            return ("f", self.bytes() + data[len(data) // 3:], when - 9)
        return ("f", data[:len(data) // 2] + b"%d" % self.r.getrandbits(40), when - 50)

    def pairs(self, tree):
        files = sorted(name for name, it in tree.items() if it[0] == "f")
        out = []
        for name in self.r.sample(files, min(len(files), self.r.choice([0, 0, 1, 3]))):
            second = name.rpartition("/")[0]
            second = (second + "/" if second else "") + "link" + str(self.r.randrange(4))
            if second not in tree:
                out.append((name, second))
        return out


def build(root, tree, links=()):
    os.makedirs(root, exist_ok=True)
    for name, (kind, data, when) in sorted(tree.items()):
        path = root + "/" + name
        if kind == "d":
            os.makedirs(path, exist_ok=True)
        elif kind == "l":
            os.symlink("nowhere", path)
        elif kind == "p":
            os.mkfifo(path)
        else:
            with open(path, "wb") as out:
                out.write(data)
            os.utime(path, (when, when))
    for name, second in links:
        if not os.path.lexists(f"{root}/{second}"):
            os.link(f"{root}/{name}", f"{root}/{second}")


def options(r, kind):
    out = ["-a"]

    def some(chance, *these):
        if r.random() < chance:
            out.extend(r.choice(these).split())
            return True
        return False
    some(.5, "-H")
    if some(.5, "-b"):
        some(.6, "--suffix=.old", "--backup-dir=old", "--backup-dir=HERE/bak", "--backup-dir=old --suffix=.old")
    some(.2, "-u")
    if some(.4, "--link-dest=../other0", "--copy-dest=../other0", "--compare-dest=../other0", "--link-dest=../other0 --link-dest=../other1"):
        some(.2, "-I")
    if not some(.2, "--inplace", "--inplace", "--append", "--append-verify"):
        some(.35, "--partial-dir=.part", "--partial-dir=HERE/parts", "--partial-dir=.part")
        some(.3, "--delay-updates")
        some(.15, "-T HERE/scratch", "-T old")
    some(.2, "--partial")
    some(.6, "--delete", "--delete-before", "--delete-during", "--delete-after", "--delete-delay")
    some(.4, "--remove-source-files")
    some(.1, "-I", "-c", "--size-only")
    some(.1, "--existing", "--ignore-existing", "--force", "--max-delete=1", "--fuzzy", "--ignore-errors")
    some(.2, "--no-W", "-W", "--no-W -B700", "--no-inc-recursive", "--protocol=29", "-S", "--preallocate", "-z")
    # Two options for one folder, one folder for all, a folder that is none, and what is written in its place.
    some(.3, "--partial-dir=old --backup-dir=old --delay-updates", "--partial-dir=HERE/parts --delay-updates", "--partial-dir=. --delay-updates",
         "RSYNC_PARTIAL_DIR=. --partial", "RSYNC_PARTIAL_DIR=.part --partial --delay-updates", "--append-verify --preallocate",
         "--append --preallocate --partial", "--inplace --preallocate", "--force --delete", "--force --partial", "-x --delete-after",
         "--delete-missing-args", "-H --partial-dir=HERE/parts", "--partial --remove-source-files")
    if kind == "ended":
        out.append("--bwlimit=%d" % r.choice([300, 1000, 3000]))
    return out


def has(opts, *words):
    return any(opt == word or opt.startswith(word + "=") for opt in opts for word in words)


def found(*roots):
    """What is in the files, by name."""
    out = {}
    for root in roots:
        for top, _, files in os.walk(root):
            for name in files:
                path = os.path.join(top, name)
                if stat.S_ISREG(os.lstat(path).st_mode):
                    with open(path, "rb") as data:
                        out[path] = data.read()
    return out


ROOTS = ("src", "dst", "other0", "other1", "bak", "parts", "scratch")


def lost(before, after, opts, src):
    """The names whose content is nowhere any more although no option asked for that. SRC is what the source had."""
    left = set(after.values())
    backs, deletes = has(opts, "-b"), any(opt.startswith("--delete") for opt in opts)
    suffix = next((opt[9:] for opt in opts if opt.startswith("--suffix=")), "" if has(opts, "--backup-dir") else "~")
    folder = next((opt[13:] for opt in opts if opt.startswith("--backup-dir=")), "")
    # These write into the old file, or put what has come in its place.
    partly = has(opts, "--inplace", "--append", "--append-verify", "--partial")
    # A further name of a file that is written into changes with it.
    twice = collections.Counter(data for path, data in before.items() if path.startswith("dst/"))
    out = []
    for path, data in sorted(before.items()):
        if data in left:
            continue
        root, name = path.split("/", 1)
        if root == "dst":
            here = "/".join(part for part in (folder, name) if part) + suffix
            # The older one of two backups goes, and what a run before this one has left half done.
            older = backs and any(there + suffix == name or f"{folder}/{there}{suffix}" == name for there in
                                  (path[4:] for path in before if path.startswith("dst/")))
            # So does one that is where a folder for backups has to be.
            ways = [way[len(folder) + 1:] for way in (here, name) if folder and way.startswith(folder + "/")]
            in_way = backs and any(path.startswith(f"dst/{way}/") for path in before for way in ways)
            if older or in_way or name.split("/")[-2:-1] == [".part"] or here == name:
                continue
            kind = src.get(name, ("",))[0]
            now, wanted = after.get("dst/" + name), before.get("src/" + name)
            # What the folder of --compare-dest has needs no place here.
            elsewhere = has(opts, "--compare-dest") and now is None and before.get("other0/" + name) == wanted
            replaced = kind == "f" and (partly or now == wanted or elsewhere)
            parts = name.split("/")
            gives_way = any(src.get("/".join(parts[:i]), "d")[0] != "d" for i in range(1, len(parts)))
            if not backs and (replaced or kind not in ("f", "") or gives_way or deletes and not kind or partly and twice[data] > 1):
                continue
        elif "--append" in opts or "--inplace" in opts and any(n > 1 for n in twice.values()):
            # It is not looked at whether the old file is the beginning of the new one, or has a further name whose
            # new content is another.
            continue
        out.append(path)
    return out


def run(r, kind, program, folders, opts, way, end):
    for root in ROOTS:
        if os.path.ismount(root):
            subprocess.run(["umount", root], check=True)
        shutil.rmtree(root, ignore_errors=True)
        os.mkdir(root)
    build("src", folders.src, folders.links[0])
    if kind == "full":
        need = sum(4096 + (len(it[1]) + 4095) // 4096 * 4096 for it in folders.dst.values())
        subprocess.run(["mount", "-t", "tmpfs", "-o", f"size={need + 8192 + end[0]}", "none", "dst"], check=True)
    build("dst", folders.dst, folders.links[1])
    for n, other in enumerate(folders.others):
        build(f"other{n}", other)
    with open("rsh", "w", encoding="utf-8") as out:
        out.write(f"#!/bin/sh\nshift\nshift\nexec {program} \"$@\"\n")
    os.chmod("rsh", 0o755)
    here = os.getcwd()
    paths = {"local": ["src/", "dst/"], "push": ["src/", f"h:{here}/dst/"], "pull": [f"h:{here}/src/", "dst/"]}[way]
    before = found(*ROOTS)
    env = {**os.environ, **dict(opt.split("=", 1) for opt in opts if opt.startswith("RSYNC"))}
    opts = [opt.replace("HERE", here) for opt in opts if not opt.startswith("RSYNC")]
    child = subprocess.Popen([program, "-e", here + "/rsh", *opts, *paths], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, start_new_session=True)
    if kind == "ended":
        time.sleep(end[1])
        target = child.pid
        if end[3] and way != "local":
            seen = subprocess.run(["pgrep", "-P", str(child.pid)], stdout=subprocess.PIPE, check=False).stdout.split()
            target = int(seen[0]) if seen else target
        try:
            os.kill(target, end[2])
        except ProcessLookupError:
            pass
    try:
        said = child.communicate(timeout=30)[0].decode(errors="replace")
    except subprocess.TimeoutExpired:
        os.killpg(child.pid, signal.SIGKILL)
        return "hangs", before, found(*ROOTS), child.communicate()[0].decode(errors="replace")
    # The other side can still be at work.
    until = time.time() + 10
    while time.time() < until:
        try:
            os.killpg(child.pid, 0)
        except ProcessLookupError:
            break
        time.sleep(.01)
    else:
        os.killpg(child.pid, signal.SIGKILL)
        return "stays", before, found(*ROOTS), said
    return child.returncode, before, found(*ROOTS), said


def main():
    kind, first, count, programs = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4:]
    work = tempfile.mkdtemp(prefix="kept.")
    os.chdir(work)
    seen, wrong, more, less = collections.Counter(), 0, 0, 0
    for number in range(first, first + count):
        r = random.Random(number)
        folders, opts = Folders(r, kind), options(r, kind)
        way = r.choice(["local", "push", "pull"])
        end = (r.choice([0, 4096, 20000, 60000, 150000]), r.choice([.01, .03, .06, .1, .2, .4]) * r.random() * 2,
               r.choice([signal.SIGTERM, signal.SIGINT, signal.SIGKILL]), r.random() < .3)
        results = []
        for program in programs:
            status, before, after, said = run(r, kind, program, folders, opts, way, end)
            links = {second: folders.src[name] for name, second in folders.links[0]}
            gone = lost(before, after, opts, {**links, **folders.src})
            every = {path for path, data in before.items() if data not in set(after.values())}
            results.append((status, gone, said, before, after, every))
        mine, bad = results[0], []
        seen[mine[0]] += 1
        if os.environ.get("STATUS") == str(mine[0]):
            bad.append("the status")
        if mine[0] in ("hangs", "stays") or mine[0] == 101 or "panicked" in mine[2] or mine[0] in (-6, 134):
            bad.append(f"it ends with {mine[0]}")
        gone = mine[1]
        if kind == "plain" and len(results) > 1:
            gone = [path for path in mine[1] if path not in results[1][5]]
            less += len(results[1][1])
            if mine[0] != results[1][0] and os.environ.get("SHOW"):
                bad.append(f"status {mine[0]}, and {results[1][0]} of the other")
        elif len(results) > 1:
            more += bool(results[1][1])
        if gone:
            bad.append("lost: " + " ".join(gone))
        if bad:
            wrong += 1
            print(f"== {number} {way} {' '.join(opts)}" + (f" {end}" if kind != "plain" else ""))
            print("   " + "; ".join(bad))
            if os.environ.get("SHOW"):
                for result in results:
                    print("  ---", result[0], result[1], result[2], sep="\n")
                    for path in sorted(set(result[3]) | set(result[4])):
                        old, new = (hashlib.md5(it[path]).hexdigest()[:6] + f" {len(it[path])}" if path in it else "-" for it in result[3:5])
                        print(f"     {path}: {old} -> {new}")
        sys.stdout.flush()
    os.chdir("/")
    print(kind, "runs", count, "wrong", wrong, "statuses", dict(seen), *(["the other lost", less if kind == "plain" else more] if len(programs) > 1 else []))
    if not os.environ.get("KEEP"):
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
