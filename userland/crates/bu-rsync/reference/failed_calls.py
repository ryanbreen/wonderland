#!/usr/bin/env python3
"""Let each system call of a copy fail once, and look at what is left.

failed_calls.py PROGRAM [PATTERN]

PROGRAM is an rsync with the feature `faults` (see crates/bu-sys/src/faults.rs). Each set of options in SETS that
PATTERN finds runs on one computer and through a shell in both directions, and there for each side: the first call on
a file fails, then the second one, until a run has fewer calls than that. KINDS says what a failure is. After each run
    each file that was at the destination is still somewhere, or what replaces it is there whole
    nothing is gone that a run without a failure leaves alone
    a source is gone only if all of it is at the destination, and if no call for it failed
    the exit status is 0 only if everything is as after a run without a failure
    a second run without a failure finds a way out of what the first one left
and it ended by itself. A set with DAEMON goes through the daemon of the rsync that is installed, and one with SERVED through that of PROGRAM. One with BATCH writes a
batch, and if the status is 0, the batch has to make the same files. One with READ reads a batch. The environment: KINDS and WAYS take some of these, STEP=N takes each Nth call, ONE=SET:WAY:FAULT
runs one and shows it.
"""
import collections
import multiprocessing
import os
import random
import re
import shutil
import signal
import stat
import subprocess
import sys

OLD, NEW = 1_600_000_000, 1_700_000_000
KINDS = ["once", "stays:read", "full", "kill"]
WAYS = ["local", "push/here", "push/there", "pull/here", "pull/there"]
SETS = [
    "-a", "-a --partial", "-a --partial-dir=.part", "-a --partial-dir=HERE/stage", "-a --delay-updates",
    "-a --delay-updates --partial-dir=HERE/stage --remove-source-files",
    "-a --delay-updates --partial-dir=.old --backup-dir=.old --remove-source-files",
    "RSYNC_PARTIAL_DIR=. -a --partial --remove-source-files", "RSYNC_PARTIAL_DIR=.part -a --partial --delay-updates",
    "-a -b", "-a -b --delete --force", "-a -b --backup-dir=bak --delete", "-a -b --backup-dir=HERE/bak --delete-after --force",
    "-a -b --partial", "-a --inplace", "-a --inplace --preallocate", "-a --append", "-a --append --preallocate",
    "-a --append-verify", "-a --append-verify --preallocate", "-a --append-verify --preallocate --remove-source-files",
    "-a --inplace -b", "-a -S", "-a --preallocate --partial", "-a --remove-source-files",
    "-a --remove-source-files --force --partial", "-a --force", "-a --force --delete", "-a --delete-before", "-a --delete-during",
    "-a --delete-delay", "-a --delete-after --delay-updates", "-a --delete-excluded --exclude=kept*", "-a -x --delete",
    "-aH", "-aH --remove-source-files", "-aH --delete --force", "-aH --inplace", "-aH --delay-updates --no-inc-recursive",
    "-aAX", "-aAX --remove-source-files", "-aAX --delete --force", "-a --link-dest=../other", "-aH --link-dest=../other --delete",
    "-a --copy-dest=../other", "-a --files-from=HERE/list", "-a --files-from=HERE/list --remove-source-files",
    "-a -f:_.rules --delete", "-a -f:_.rules --delete-after --delay-updates --force", "-a -f:e_.rules --remove-source-files",
    "-a --temp-dir=HERE/scratch", "-a --fuzzy --delete-delay", "-a -z --no-W", "-a --ignore-errors --delete",
    "MANY -aH", "MANY -aH --remove-source-files",
    "DAEMON -a -b --backup-dir=bak --delete", "DAEMON -a --remove-source-files",
    "SERVED -a -b --backup-dir=bak --delete", "SERVED -aH --remove-source-files --delay-updates --partial-dir=.part",
    "SERVED -aAX --delete-after --force", "SERVED -a --inplace --link-dest=../other", "SERVED -a --partial -f:_.rules --delete", "BATCH -aH --delete", "READ -aH -b --backup-dir=bak --delete",
]
# The words ahead of the options, and the ways in which they go. A stranger's daemon has no calls that fail.
WORDS = {"MANY": WAYS, "DAEMON": ["push/here", "pull/here"], "SERVED": WAYS[1:], "BATCH": ["local", "push/here", "pull/here"], "READ": ["local"]}
# In a tree with more files than one list holds, only these fail.
MANY = [f"1:{kind}:{call}@{name}" for kind in ("once", "stays") for call, name in (
    ("openat", "/src/a/h1"), ("read", "/src/a/h1"), ("openat", "/dst/a/.h1."), ("rename", "/dst/a/h1"), ("link", "/dst/z/"),
    ("openat", "/src/a/h1"), ("stat", "/src/a/h1"))]
# The calls that give a file its attributes.
SETTING = ("chmod", "chown", "utimes", "setxattr", "removexattr")
ROOTS = ("src", "dst", "other", "bak", "stage", "scratch")


def tree(options):
    """What is in the folders: a path, and what it is, its data, its time, and its mode."""
    r = random.Random(5)
    out = {}

    def f(name, size, when=NEW, mode=0o644, data=None):
        out[name] = ("f", r.randbytes(size) if data is None else data, when, mode)
        return out[name][1]
    if "MANY" in options:
        for n in range(1200):
            f(f"src/a/{n}", 3)
        f("src/a/h1", 5000)
        f("src/a/h3", 5000)
        out["src/z/h2"], out["src/z/h4"] = ("h", "src/a/h1"), ("h", "src/a/h3")
        return out
    for name in ("a/report", "b/report"):
        data = f("src/" + name, 70000)
        f("dst/" + name, 0, OLD, data=r.randbytes(9000) + data[9000:20000] + r.randbytes(18000))
    f("src/new.txt", 5000)
    f("src/a/kept.tmp", 300)
    f("dst/b/same", 700, NEW, data=f("src/b/same", 700))
    data = f("src/grown", 60000)
    f("dst/grown", 0, OLD, data=data[:20000])
    f("dst/long", 50000, OLD, 0o600)
    f("src/long", 3000, NEW, 0o640)
    f("src/fold/in", 400)
    f("dst/fold", 600, OLD)
    f("dst/link", 500, OLD)
    out["src/link"] = ("l", "nowhere", NEW, 0)
    out["dst/linked"] = ("l", "nowhere", OLD, 0)
    f("src/linked", 800)
    f("src/a/h1", 2000)
    out["src/z/h2"] = ("h", "src/a/h1")
    f("dst/z/h2", 2100, OLD)
    f("dst/gone/one", 300, OLD)
    f("dst/gone/two", 0, OLD)
    f("dst/kept", 310, OLD)
    f("dst/a/kept.tmp", 330, OLD)
    f("src/attrs", 900)
    f("dst/attrs", 910, OLD)
    f("src/only", 0)
    if any(word in options for word in ("--force", "--delete")):
        f("src/turn", 40000)
        f("dst/turn/x", 200, OLD)
        f("dst/turn/y/z", 210, OLD)
    if ".rules" in options:
        f("src/.rules", 0, data=b"P gone\n- kept.tmp\n")
        f("dst/.rules", 0, OLD, data=b"P gone\n")
    for name in ("new.txt", "a/h1", "long"):
        kind, data, when, mode = out["src/" + name]
        out["other/" + name] = (kind, data if name != "long" else data + b"x", when, mode)
    return out


def build(files, options):
    for root in ROOTS:
        shutil.rmtree(root, ignore_errors=True)
        os.mkdir(root)
    for name, it in files.items():
        if it[0] == "h":
            continue
        os.makedirs(os.path.dirname(name), exist_ok=True)
        if it[0] == "l":
            os.symlink(it[1], name)
        else:
            with open(name, "wb") as out:
                out.write(it[1])
            os.chmod(name, it[3])
            if name == "src/attrs" and ("X" in options):
                os.setxattr(name, "user.word", b"value")
                os.setxattr(name, "system.posix_acl_access", bytes.fromhex(
                    "02000000" "01000600ffffffff" "02000400e9030000" "04000400ffffffff" "10000600ffffffff" "20000400ffffffff"))
        os.utime(name, (it[2], it[2]), follow_symlinks=False)
    for name, it in files.items():
        if it[0] == "h":
            os.makedirs(os.path.dirname(name), exist_ok=True)
            os.link(it[1], name)
    for top, _, _ in sorted(os.walk("src"), reverse=True):
        os.utime(top, (NEW, NEW))
    if "--files-from" in options:
        with open("list", "w", encoding="utf-8") as out:
            out.write("a/report\nb/report\ngrown\nfold/in\nlink\nlinked\nnew.txt\n")


def look():
    """Everything that is there: a path, and its kind, its data, its mode, its time, and its attributes."""
    out = {}
    for root in ROOTS:
        for top, folders, files in os.walk(root):
            for name in folders + files:
                path = f"{top}/{name}"
                it = os.lstat(path)
                if stat.S_ISDIR(it.st_mode):
                    # Any other time than the one that a folder gets from its source is that of this moment.
                    out[path] = ("d", b"", it.st_mode, it.st_mtime_ns if it.st_mtime_ns == NEW * 10**9 else 0, ())
                elif stat.S_ISLNK(it.st_mode):
                    out[path] = ("l", os.readlink(path), 0, 0, ())
                else:
                    with open(path, "rb") as data:
                        out[path] = ("f", data.read(), it.st_mode, it.st_mtime_ns, tuple(
                            (key, os.getxattr(path, key)) for key in sorted(os.listxattr(path))))
    return out


def run(program, options, way, fault=None, name="ready"):
    """Copy, with FAULT or none, and give the status, what it says, and the call that failed."""
    here = os.getcwd()
    words = [word.replace("HERE", here).replace("_", " ") if not word.startswith("RSYNC") else word for word in options.split() if word not in WORDS]
    own = dict(word.split("=", 1) for word in words if word.startswith("RSYNC"))
    words = [word for word in words if not word.startswith("RSYNC")]
    env = {**os.environ, **own, "BU_FAULT_ROOT": here + "/", "BU_FAULT_LOG": here + "/log"}
    way, _, side = way.partition("/")
    env.update({"BU_FAULT" if side != "there" else "FAR_FAULT": fault} if fault else {})
    if os.path.exists("log"):
        os.unlink("log")
    with open("rsh", "w", encoding="utf-8") as out:
        out.write(f"#!/bin/sh\nshift\nshift\nBU_FAULT=$FAR_FAULT exec {program} \"$@\"\n")
    os.chmod("rsh", 0o755)
    paths = {"local": ["src/", "dst/"], "push": ["src/", f"h:{here}/dst/"], "pull": [f"h:{here}/src/", "dst/"]}[way]
    if "BATCH" in options:
        words.append(f"--write-batch={here}/batch")
    if "DAEMON" in options or "SERVED" in options:
        paths = [path.replace(f"h:{here}", "h::here") for path in paths]
        with open("daemon", "w", encoding="utf-8") as out:
            out.write(f"use chroot = no\nuid = 0\ngid = 0\nmunge symlinks = no\n[here]\npath = {here}\nread only = no\n")
        daemon = "rsync" if "DAEMON" in options else f"BU_FAULT=$FAR_FAULT exec {program}"
        env["RSYNC_CONNECT_PROG"] = f"{daemon} --server --daemon --config={here}/daemon ."
    else:
        words += ["-e", here + "/rsh"]
    if "READ" in options:
        words, paths = [*words, f"--read-batch={here}/{name}"], ["dst/"]
    child = subprocess.Popen([program, *words, *paths], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, start_new_session=True)
    try:
        said = child.communicate(timeout=25)[0].decode(errors="replace")
        status = child.returncode
    except subprocess.TimeoutExpired:
        os.killpg(child.pid, signal.SIGKILL)
        status, said = "hangs", child.communicate()[0].decode(errors="replace")
    try:
        with open("log", encoding="utf-8") as log:
            hit = log.read().replace(here + "/", "").strip()
    except FileNotFoundError:
        hit = ""
    return status, said, hit


def judge(options, before, after, clean, status, hit):
    """What is wrong. CLEAN is what a run without a failure leaves.

    HIT is the call that failed, or nothing if there was none."""
    bad = []
    if status in ("hangs", 101) or status == 0 and hit.endswith("killed"):
        bad.append(f"it ends with {status}")
    left = {it[1] for it in after.values() if it[0] == "f"}
    then = {it[1] for it in clean.values() if it[0] == "f"}
    hidden = re.compile("kept" if "--exclude=kept" in options or ".rules" in options else "$^")
    # The user wants that what cannot be read is deleted.
    wanted = "--ignore-errors" in options and " src" in hit
    in_place = "--inplace" in options or "--append" in options
    source = {name[4:]: it for name, it in before.items() if name.startswith("src/") and not hidden.search(name)}
    for name, it in before.items():
        root, name = name.split("/", 1)
        now = after.get(f"{root}/{name}")
        if root == "src":
            if now == it or it[0] == "d":
                continue
            there = after.get("dst/" + name)
            if now or "--remove-source-files" not in options:
                bad.append(f"the source {name} is changed")
            elif there is None or there[:2] != it[:2] or it[0] == "f" and (there[2:4] != it[2:4] or "X" in options and there[4] != it[4]):
                bad.append(f"LOST: the source {name} is removed, and at the destination is " + (
                    "nothing" if there is None else f"another one ({there[0]} of {len(there[1])} bytes)"))
            elif hit.endswith(" src/" + name) and hit.split()[0] not in ("close", "unlink"):
                bad.append(f"DOUBT: the source {name} is removed, although {hit}")
            continue
        if root != "dst":
            if now != it and it[0] != "d" and root == "other":
                bad.append(f"{root}/{name} is changed")
            continue
        if it[0] == "d" or it[1] in left or it[0] == "l" and now == it:
            continue
        parts = name.split("/")
        ways = ["/".join(parts[:i + 1]) for i in range(len(parts))]
        by = next((way for way in ways if source.get(way, "d")[0] != "d"), name)
        new, there = source.get(by), after.get("dst/" + by)
        if new is None:
            if it[1] in then or "dst/" + name in clean:
                bad.append(f"LOST: {name}, which stays without a failure")
        elif it[0] == "f" and it[1] in then:
            bad.append(f"LOST: {name}, of which a run without a failure has a backup")
        elif wanted and not there:
            pass
        elif there and there[:2] == new[:2] or new[0] == "d" and there and there[0] == "d":
            pass
        elif there and there[0] == new[0] == it[0] == "f" and in_place:
            size = max(len(new[1]), len(it[1]))
            one, two, three = (data.ljust(size, b"\0") for data in (there[1], new[1], it[1]))
            wrong = sum(a not in (b, c) for a, b, c in zip(one[:len(there[1])], two, three))
            if wrong > 0 or len(there[1]) < min(len(new[1]), len(it[1])):
                bad.append(f"LOST: {name} has {wrong} bytes that were nowhere, and a length of {len(there[1])} ({len(it[1])} before)")
        elif there and "--partial" in options and new[0] == there[0] == "f" and new[1].startswith(there[1]) and len(there[1]) >= len(it[1]):
            pass
        else:
            bad.append(f"LOST: {name}, and at {by} is " + (f"{there[0]} of {len(there[1])} bytes" if there else "nothing"))
    if status == 0:
        # --append can leave less than a copy from the beginning. And whether new rules came before a folder is looked
        # at depends on the moment.
        diff = [name for name in sorted({**after, **clean}) if after.get(name) != clean.get(name) and (
            "--append" not in options or after.get(name) != before.get("src" + name[3:])) and not (
            "--delete" in options.split() and hidden.search(name))]
        if diff:
            bad.append("status 0, but not as it has to be: " + " ".join(diff[:4]))
    waiting = [name for name in after if re.search(r"/\.[^/]+\.\w{6}$", name) and name not in before]
    # What was moved aside and cannot be taken away is told.
    told = hit.split()[:1] == ["unlink"] or status != 0 and any(os.path.basename(name) in hit for name in waiting) and hit.split()[0] in ("openat", "stat", "fstat")
    if waiting and status != "hangs" and "kill" not in hit.split()[-1:] and not told:
        bad.append("left behind: " + " ".join(waiting[:3]))
    return bad


def heals(program, options, way, before, clean, hit, fine):
    """A second run after that with the failure HIT, and what is wrong after it. FINE is the status without a failure."""
    status, said, _ = run(program, options, way)
    after = look()
    bad = [f"the second run: {bad}" for bad in judge(options, before, after, clean, status if status == "hangs" else -1, hit)
           if "a backup" not in bad and "DOUBT" not in bad]
    # What was named and is gone by now is told, and so is a file whose backup would take the place of a folder of backups.
    if status == 23 and "make_backup" in said and "not empty" in said:
        return bad
    # A file whose data came and whose attributes could not be set is not the old one of the batch any more, and it is
    # the only one. All its data has to be there, as that of the others.
    changed = re.findall(r'\(No batched update for "(.*)"\)', said)
    failed = {re.sub(r"/\.([^/]+)\.\w{6}$", r"/\1", word) for word in hit.split()[1:]} if hit.split()[0] in SETTING else set()
    known = status == 23 and changed and all("dst/" + name in before and "dst/" + name in failed for name in changed)
    if status != fine and not known and not (status == 23 and "--files-from" in options and "--remove" in options):
        return [*bad, f"the second run ends with {status}: {said.strip()[-300:]}"]
    names = {name for name in before if name.startswith("src/") and name[4:] not in ("a/kept.tmp",)}
    diff = [name for name in sorted(names) if (after.get("dst" + name[3:]) or (0,))[:2] != (clean.get("dst" + name[3:]) or (0,))[:2]]
    if diff and "--append" not in options and fine != 1:
        bad.append("the second run does not mend " + " ".join(diff[:3]))
    return bad


def first(program, files, options):
    build(files, options)
    if "READ" in options:
        subprocess.run([program, "-aH", "--delete", "--only-write-batch=ready", "src/", "dst/"], check=True)
    return look()


def job(work):
    program, options, way, kind, step = work
    top = f"/work/failed/{os.getpid()}"
    os.makedirs(top, exist_ok=True)
    os.chdir(top)
    files = tree(options)
    before = first(program, files, options)
    status, said, _ = run(program, options, way)
    clean = look()
    out = [("no failure", bad, said) for bad in judge(options, before, clean, clean, status, "")]
    fine = status
    # Two of the sets ask for what cannot be: one has backups in a folder that has to go, and one has one folder for two things.
    if fine != (1 if "--backup-dir=.old" in options else 23 if options == "-a -b --delete --force" else 0) or fine == 1 and clean != before:
        out.append(("no failure", f"it ends with {status}", said))
    count, n = 1, 1
    which = MANY if "MANY" in options else None
    while True:
        if which is not None:
            if n > len(which) or kind != "once":
                break
            fault = which[n - 1]
        else:
            fault = f"{n}:{kind}"
        build(files, options)
        status, said, hit = run(program, options, way, fault)
        if not hit and which is None:
            break
        if hit:
            after = look()
            hit += " kill" if kind == "kill" else ""
            bads = judge(options, before, after, clean, status, hit)
            made = status == 0 and "BATCH" in options
            if made:
                os.rename("batch", "made")
            if "DAEMON" in options and way.startswith("push"):
                # What that daemon does with the files is its own affair.
                bads = [bad for bad in bads if not re.match("LOST: (?!the source)", bad)]
            if status != "hangs":
                bads += heals(program, options, way, before, clean, hit, fine)
            if made:
                build(files, options)
                again = run(program, options.replace("BATCH", "READ"), "local", name="made")
                if again[0] or look() != clean:
                    bads.append(f"the batch does not make the same: {again[0]} {again[1][:300]}")
            out += [(f"{fault} = {hit}", bad, said) for bad in bads]
            count += 1
        n += step
    return options, way, kind, count, out


def main():
    program, pattern = sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else ""
    if os.environ.get("ONE"):
        options, way, fault = os.environ["ONE"].split("|")
        os.makedirs("/work/failed/one", exist_ok=True)
        os.chdir("/work/failed/one")
        files = tree(options)
        before = first(program, files, options)
        fine = run(program, options, way)[0]
        clean = look()
        build(files, options)
        status, said, hit = run(program, options, way, fault or None)
        after = look()
        print("status", status, "hit", hit, said, sep="\n")
        print(judge(options, before, after, clean, status, hit))
        for name in sorted({**before, **after}):
            if before.get(name) != after.get(name):
                print(name, *(f"{it[0]} {len(it[1])} {it[2]:o} {it[3]}" if it else "-" for it in (before.get(name), after.get(name), clean.get(name))), sep=" | ")
        print(*heals(program, options, way, before, clean, hit, fine), sep="\n")
        return
    kinds, ways = os.environ.get("KINDS", " ".join(KINDS)).split(), os.environ.get("WAYS", " ".join(WAYS)).split()
    work = [(program, options, way, kind, int(os.environ.get("STEP", 1))) for options in SETS if re.search(pattern, options) for kind in kinds
            for way in ways if way in WORDS.get(options.split()[0], WAYS)]
    runs, seen = 0, collections.Counter()
    with multiprocessing.Pool(int(os.environ.get("JOBS", os.cpu_count()))) as pool:
        for options, way, kind, count, out in pool.imap_unordered(job, work):
            runs += count
            if out:
                print(f"== {options} | {way} | {kind}: {count} runs, {len(out)} wrong")
            shown = collections.Counter()
            for fault, bad, said in out:
                seen[re.split(r"[:,(]", bad)[0]] += 1
                what = re.sub(r"(\.\w{6}\b|\d+)", "", bad)
                shown[what] += 1
                if shown[what] <= int(os.environ.get("EACH", 1)):
                    print(f"   {fault}: {bad}")
                    if os.environ.get("SHOW"):
                        print("      " + said.strip().replace("\n", "\n      ")[:1500])
            sys.stdout.flush()
    print("sets", len(work), "runs", runs, "wrong", sum(seen.values()), dict(seen))
    shutil.rmtree("/work/failed", ignore_errors=True)
    sys.exit(bool(seen))


if __name__ == "__main__":
    main()
