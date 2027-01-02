#!/usr/bin/env python3
"""Random sessions at the keyboard, typed into our program and into Debian's, with the screens compared.

    python3 scripts/random-keys.py --seed 7 --count 1000 PROGRAM...

It runs as root in a container of Debian that has the originals and CAP_SYS_ADMIN, with our programs and
the driver (`cargo build -p bu-harness --example two-terminals`) in /ours. docs/random-keys.md says how.

A session is a list of steps, and a step is what a person wants: go to a place, change a word, search,
undo. After each step both screens have to be the same: letters, colors, and the place of the cursor.
At the end so do the files and the status. A session that differs is made shorter by leaving steps and
keys out. Then the original runs beside itself: what differs there does not count.
"""
import argparse
import collections
import json
import multiprocessing
import os
import random
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from random_keys import programs  # noqa: E402

DRIVER = "/ours/two-terminals"
ROOT = Path("/dev/shm/keys-" + os.environ.get("KEYS", "1"))
PROGRAMS = Path("/k")


def prepare():
    """The folders with the programs of each side, under the same names."""
    for folder in ["/t", "/k/bin"]:
        os.makedirs(folder, exist_ok=True)
    for side in ["ours", "theirs"]:
        shutil.rmtree(PROGRAMS / side, ignore_errors=True)
        os.makedirs(PROGRAMS / side)
        for name, original in programs.ORIGINALS.items():
            if os.path.exists(f"/ours/{name}"):
                os.symlink(f"/ours/{name}" if side == "ours" else original, PROGRAMS / side / name)


def parts(screen):
    """A screen as (size, cursor, rows, looks)."""
    lines = screen.split("\n")
    head = lines[0].split(" ", 2)
    rows = {line.partition("|")[0]: line.partition("|")[2] for line in lines[1:] if re.match(r"\d+\|", line)}
    return head[1], head[2], rows, [line for line in lines[1:] if line.startswith(("style", "byte"))]


class Runner:
    def __init__(self, number):
        self.folder = ROOT / str(number)
        self.driver = None
        self.shown = []

    def write(self, *lines):
        self.driver.stdin.write("".join(line + "\n" for line in lines).encode())
        self.driver.stdin.flush()

    def line(self):
        line = self.driver.stdout.readline()
        if not line:
            raise RuntimeError("the driver ended")
        return line.decode()

    def run(self, session, sides=("ours", "theirs"), patience=1100):
        """What differs first, or None, and the slow steps."""
        if self.driver is None or self.driver.poll() is not None:
            self.driver = subprocess.Popen([DRIVER], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        shutil.rmtree(self.folder, ignore_errors=True)
        for side, which in zip("ab", sides):
            base = self.folder / side
            os.makedirs(base)
            os.symlink(PROGRAMS / which, self.folder / f"{side}.bin")
            for name, text in session["files"].items():
                path = base / name
                os.makedirs(path.parent, exist_ok=True)
                if text is None:
                    os.makedirs(path, exist_ok=True)
                else:
                    path.write_bytes(text.encode("utf-8", "surrogateescape"))
                    os.utime(path, (1700000000, 1700000000))
            for path in [base, *base.rglob("*")]:
                os.chown(path, 1000, 1000)

        def words(items):
            return " ".join(item.encode("utf-8", "surrogateescape").hex() for item in items)
        lines = [f"folder {self.folder}", f"patience {patience}", f"command {words(session['command'])}", "start %d %d" % tuple(session["size"])]
        lines += [f"env {words(item)}" for item in session["env"].items()]
        if session.get("second"):
            lines.append(f"second {words(session['second'])}")
        if session.get("show"):
            lines.append("show")
        if session.get("input") is not None:
            lines.append(f"input /t/{session['input']}")
        program = programs.PROGRAMS[session["program"]]
        for goal, keys, rest in session["steps"]:
            if goal == "resize":
                lines.append("size %d %d %s" % (*keys, words([session.get("redraw", program.redraw)])))
            elif goal == "terminal":
                lines.append(f"terminal {keys}")
            else:
                lines.append(f"keys {rest} {words([keys])}")
        self.write(*lines, "go")
        slow, found = [], None
        while True:
            word, *rest = self.line().split(" ", 3)
            if word == "shown":
                self.shown.append(["".join(self.line() for _ in range(int(self.line()))) for _ in "ab"])
            elif word == "slow":
                slow.append([int(rest[0]), int(rest[1]) / 10, int(rest[2]) / 10])
            elif word == "differs":
                screens = []
                for _ in "ab":
                    screens.append("".join(self.line() for _ in range(int(self.line()))))
                number, last, tail = int(rest[0]), rest[1] == "1", rest[2].split(" ", 1)
                ended = json.loads(tail[1].replace("None", "null").replace("Some(", "").replace(")", ""))
                one, two = (program.plain(parts(screen)) for screen in screens)
                if session.get("show") and last:
                    self.write("go")
                    continue
                if one == two and ended == [None, None] and (tail[0] == "true" or last):
                    self.write("go")
                    if tail[0] == "true":
                        continue
                elif not last:
                    self.write("wait")
                    continue
                else:
                    self.write("stop")
                kind = ("end" if (ended[0] is None) != (ended[1] is None) else "text" if one[2] != two[2]
                        else "cursor" if one[1] != two[1] else "look" if one != two else "busy")
                found = {"kind": kind, "step": number, "screens": screens, "ended": ended}
            elif word == "done":
                status = json.loads(rest[2].replace("None", "null").replace("Some(", "").replace(")", ""))
                if found is None and status[0] != status[1]:
                    found = {"kind": "status", "step": int(rest[0]), "screens": [str(s) for s in status]}
                if found is None:
                    found = self.files(program, int(rest[0]))
                return found, slow

    def files(self, program, step):
        trees = []
        for side in "ab":
            base = self.folder / side
            tree = {}
            for path in sorted(base.rglob("*")):
                name = str(path.relative_to(base))
                if not program.ignored.search(name):
                    tree[name] = (os.readlink(path) if path.is_symlink() else None if path.is_dir()
                                  else program.content(name, path.read_bytes().decode("utf-8", "backslashreplace")))
            trees.append(tree)
        if trees[0] == trees[1]:
            return None
        names = [name for name in sorted({*trees[0], *trees[1]}) if trees[0].get(name, 0) != trees[1].get(name, 0)]
        return {"kind": "files", "step": step, "screens": [{name: tree.get(name, "(not there)") for name in names} for tree in trees]}

    def shorten(self, session, found, end):
        """The same session with as few steps and keys as still show a difference of this kind."""
        tries = [90]

        def fails(steps):
            never, typed = programs.PROGRAMS[session["program"]].never, [keys if isinstance(keys, str) else "" for _, keys, _ in steps]
            if tries[0] <= 0 or time.time() > end or any(never.fullmatch(keys) or never.fullmatch(before + keys) for before, keys in zip(["", *typed], typed)):
                return None
            tries[0] -= 1
            result, _ = self.run({**session, "steps": start + steps}, patience=programs.PROGRAMS[session["program"]].patience)
            if not result or result["kind"] != found["kind"]:
                return None
            return {**result, "step": max(result["step"] - len(start), 0)}

        def drop(steps, found):
            size = max(1, len(steps) // 2)
            while True:
                at = 0
                while at < len(steps):
                    less = steps[:at] + steps[at + size:]
                    result = fails(less)
                    if result:
                        steps, found = less[:max(result["step"], 0)] if result["kind"] not in ("files", "status") else less, result
                    else:
                        at += size
                if size == 1:
                    return steps, found
                size //= 2
        steps = session["steps"]
        if found["kind"] not in ("files", "status"):
            steps = steps[:found["step"]]
        # What each session of a program starts with stays.
        start, steps = [step for step in steps if step[0] == "start"], [step for step in steps if step[0] != "start"]
        steps, found = drop(steps, {**found, "step": found["step"] - len(start)})
        single = []
        for goal, keys, rest in steps:
            if goal in ("resize", "terminal") or len(keys) < 2:
                single.append([goal, keys, rest])
                continue
            pieces = programs.pieces(keys)
            single += [[goal, piece, rest if piece.endswith("\x1b") or number == len(pieces) - 1 else 0]
                       for number, piece in enumerate(pieces)]
        result = fails(single)
        if result:
            steps, found = drop(single if result["kind"] in ("files", "status") else single[:result["step"]], result)
        return {**session, "steps": start + steps}, {**found, "step": found["step"] + len(start)}


def work(job):
    """One session: (program, index, what differs, its short session, slow steps)."""
    name, seed, index, shorten, end = job
    if time.time() > end:
        return name, index, {"kind": "left out"}, None, [], 0
    program = programs.PROGRAMS[name]
    session = program.session(random.Random(f"{name} {seed} {index}"))
    session["program"] = name
    session["env"] = {"PATH": "/k/bin:/usr/bin:/bin:/usr/sbin", "TERM": "xterm-256color", "LANG": "C.UTF-8", "HOME": "/t/h", "SHELL": "/bin/sh",
                      "TZ": "UTC", **session.get("env", {})}
    session["files"] = {"h": None, **session["files"]}
    runner = work.runner
    start = time.time()
    found, slow = runner.run(session)
    if os.environ.get("TIMES"):
        print(index, "%.2f" % (time.time() - start), len(session["steps"]), found and (found["kind"], found["step"]), file=sys.stderr, flush=True)
    slow = [[session["steps"][number - 1][0], *times] for number, *times in slow if number <= len(session["steps"])]
    if found is None:
        return name, index, None, None, slow, len(session["steps"])
    again, _ = runner.run(session)
    if again is None:
        return name, index, {"kind": "once", "first": found}, session, slow, 0
    twin, _ = runner.run(session, ("theirs", "theirs"))
    if twin is not None and twin["step"] <= found["step"]:
        return name, index, {"kind": "original"}, None, slow, 0
    likes = work.seen[name, found["kind"], session["steps"][found["step"] - 1][0]] = work.seen[name, found["kind"], session["steps"][found["step"] - 1][0]] + 1
    if likes <= shorten:
        session, found = runner.shorten(session, found, end + 30)
    return name, index, found, session, slow, 0


def begin(counter):
    with counter.get_lock():
        counter.value += 1
        work.runner, work.seen = Runner(counter.value), collections.Counter()


def spell(session):
    """The keys of a session in a form for people."""
    names = {"\x1b": "ESC ", "\r": "RET ", "\t": "TAB ", "\x7f": "BS ", " ": "SPC "}
    out = []
    for goal, keys, _ in session["steps"]:
        if goal in ("resize", "terminal"):
            out.append(f"<{goal} {keys}>")
        else:
            out.append("".join(names.get(c) or (f"^{chr(ord(c) + 64)} " if c < " " else c) for c in keys))
    return " | ".join(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--seed", default="1")
    parser.add_argument("--count", type=int, default=200)
    parser.add_argument("--first", type=int, default=0)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--shorten", type=int, default=6, help="how many sessions of each kind each job makes shorter")
    parser.add_argument("--short", type=int, default=3, help="how many sessions of each kind are shown")
    parser.add_argument("--minutes", type=float, default=1e9, help="begin no session after this time")
    parser.add_argument("--out", help="a file for the differences, one JSON object in each line")
    parser.add_argument("program", nargs="+", choices=sorted(programs.PROGRAMS))
    args = parser.parse_args()
    prepare()
    counter = multiprocessing.Value("i", 0)
    end = time.time() + args.minutes * 60
    out = open(args.out, "a", encoding="utf-8") if args.out else None
    with multiprocessing.Pool(args.jobs, begin, (counter,)) as pool:
        for name in args.program:
            kinds, groups, slow, steps = collections.Counter(), {}, collections.defaultdict(list), 0
            jobs = ((name, args.seed, index, args.shorten, end) for index in range(args.first, args.first + args.count))
            for _, index, found, session, late, length in pool.imap_unordered(work, jobs, 4):
                steps += length
                kinds[found["kind"] if found else "equal"] += 1
                for goal, ours, theirs in late:
                    slow[goal].append((ours, theirs))
                if found and session:
                    key = (found["kind"], session["steps"][-1][0] if session["steps"] else "start")
                    groups.setdefault(key, []).append((index, spell(session)))
                    if out:
                        print(json.dumps({"program": name, "seed": args.seed, "index": index, "found": found, "session": session}), file=out, flush=True)
            print(f"{name}: {args.count} sessions, {steps} steps in equal ones, {dict(kinds)}")
            for key, items in sorted(groups.items(), key=lambda item: -len(item[1])):
                print(f"  {len(items):5} {key[0]} after {key[1]}")
                for index, text in sorted(items, key=lambda item: len(item[1]))[:args.short]:
                    print(f"        {index}: {text[:200]}")
            for goal, times in sorted(slow.items(), key=lambda item: -len(item[1]))[:12]:
                times.sort()
                print(f"  slow {len(times):4} {goal}: {times[len(times) // 2][0]:.0f} ms, and {times[len(times) // 2][1]:.0f} ms")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
