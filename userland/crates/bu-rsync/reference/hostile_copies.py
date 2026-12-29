#!/usr/bin/env python3
"""Random copies with another end that means harm: hostile_copies.py FIRST COUNT PROGRAM HOSTILE

HOSTILE is the example of userland/rsync with that name. By turns PROGRAM is the client that gets files, the server
that gets files, the client that sends some, and the server that sends some. It may give up in any way, but it must not
crash, hang, take much memory, or touch a file outside of the destination.

Ahead of them come copies in which little says that much is to be held: many long attributes, and a packed piece that
gets long. There the program stays below a limit of its own.
"""
import collections
import hashlib
import os
import random
import resource
import shutil
import signal
import subprocess
import sys
import tempfile

GETS = ["--delete", "--delete-after", "--delete-delay --force", "-b", "-b --backup-dir=.old", "-b --backup-dir=d/.old", "--partial",
        "--partial-dir=.p", "--delay-updates", "--partial-dir=.p --delay-updates", "-T .t", "-T d", "--link-dest=../more", "--copy-dest=../more",
        "--compare-dest=../more", "--link-dest=d", "--inplace", "-u", "-K", "--fake-super", "--append", "--append-verify", "-S",
        "--mkpath", "--fuzzy", "--preallocate", "--existing", "--delete-missing-args", "--trust-sender"]
BOTH = ["-H", "-AX", "-X", "-c", "-z", "--zc=lz4", "--zc=zstd", "--zc=zlib", "-R", "--no-inc-recursive", "-n", "--numeric-ids", "-U",
        "--iconv=utf8,latin1", "-i", "-vv", "--stats", "--remove-source-files", "-I", "--no-W", "-B700", "--cc=md5", "--cc=none",
        "--max-alloc=8M", "--filter=:_.rules", "--timeout=5", "--files-from=../names", "-d", "--munge-links", "--safe-links"]


def build():
    for name, data in {"from/a": 3000, "from/d/b": 90000, "from/d/c": 10, "to/a": 3000, "to/d/b": 80000, "to/old": 100, "more/a": 3000,
                       "more/d/b": 50000, "outside/secret": 50, "outside/d/x": 50}.items():
        os.makedirs(os.path.dirname(name), exist_ok=True)
        with open(name, "wb") as out:
            out.write((name.encode() + b" is what this file says\n") * (data // 20))
        os.utime(name, (1_600_000_000, 1_600_000_000))
    os.symlink("../outside", "to/way")
    os.symlink("a", "from/link")
    with open("names", "w", encoding="utf-8") as out:
        out.write("a\nd/\n")


def seen(*roots):
    out = {}
    for root in roots:
        for top, dirs, files in os.walk(root):
            for name in [""] * (top == root) + dirs + files:
                path = os.path.join(top, name)
                s = os.lstat(path)
                it = [oct(s.st_mode), s.st_uid, s.st_gid, s.st_size, s.st_mtime_ns if not os.path.isdir(path) else 0]
                if os.path.isfile(path) and not os.path.islink(path):
                    with open(path, "rb") as data:
                        it.append(hashlib.md5(data.read()).hexdigest())
                out[path] = it
    return out


FLOODS = {
    "64 values of 4 MiB": ("-aX", "entry name=a data=x xattrs=64 each=4194304\nend\nwhole\n"),
    "a piece of 16 kB for 500 MiB": ("-a --zc=zstd", "entry name=a data=blow%20up%204000 size=100\nend\nwhole\n"),
}


def floods(program, hostile):
    """How much memory the program takes when it may have 1 or 8 MiB for one thing, in both roles in which it gets files."""
    wrong = 0
    for what, (opts, script) in FLOODS.items():
        for way, most in (("pull", "1m"), ("pull", "8m"), ("receives", "1m")):
            for name in os.listdir("."):
                shutil.rmtree(name) if os.path.isdir(name) else os.unlink(name)
            os.mkdir("to")
            with open("script", "w", encoding="utf-8") as out:
                out.write(script)
            with open("rsh", "w", encoding="utf-8") as out:
                out.write(f"#!/bin/sh\nshift\nexec {hostile} script \"$@\"\n" if way == "pull"
                          else '#!/bin/sh\nshift\nshift\nfor a; do printf "%s\\0" "$a"; done > args\nexit 1\n')
            os.chmod("rsh", 0o755)
            command = [program, "-e", os.getcwd() + "/rsh", *opts.split(), "--no-i-r", f"--max-alloc={most}"]
            if way == "pull":
                command += ["h:from/", "to/"]
            else:
                subprocess.run([*command, "./", "h:to/"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
                with open("args", encoding="utf-8") as text:
                    command = [hostile, "script", "--client", program, *text.read().split("\0")[:-1]]
            # The other end takes memory too, so that of the program alone is asked of the system.
            child = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True)
            peak = 0
            while child.poll() is None:
                peak = max(peak, memory(program))
            said, status = child.communicate()[0].decode(errors="replace"), child.returncode
            bad = peak > 40 or status == 0 and way == "pull" or not peak
            wrong += bad
            print(f"{'== ' if bad else ''}{what}, {way}, --max-alloc={most}: at most {peak} MB, status {status}")
            if bad or os.environ.get("SHOW"):
                print(said[-600:])
    return wrong


def memory(program):
    """The most that any run of PROGRAM took until now, in MB."""
    most = 0
    for number in filter(str.isdigit, os.listdir("/proc")):
        try:
            if os.readlink(f"/proc/{number}/exe") == os.path.realpath(program):
                with open(f"/proc/{number}/status", encoding="utf-8") as text:
                    most = max([most, *(int(line.split()[1]) // 1024 for line in text if line.startswith("VmHWM"))])
        except OSError:
            pass
    return most


def main():
    first, count, program, hostile = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3], sys.argv[4]
    work = tempfile.mkdtemp(prefix="hostile.")
    os.chdir(work)
    statuses, wrong, most = collections.Counter(), floods(program, hostile), 0
    for number in range(first, first + count):
        r = random.Random(number)
        for name in os.listdir("."):
            shutil.rmtree(name) if os.path.isdir(name) else os.unlink(name)
        build()
        way = ["pull", "receives", "push", "sends"][number % 4]
        gets = way in ("pull", "receives")
        opts = [r.choice(["-a", "-a", "-r", "-rlt"])]
        for _ in range(r.choice([0, 1, 2, 4])):
            opts += r.choice(GETS if gets and r.random() < .6 else BOTH).split()
        opts = [opt.replace("_", " ") for opt in opts]
        if "-K" in opts:
            os.unlink("to/way")
        with open("rsh", "w", encoding="utf-8") as out:
            out.write(f"#!/bin/sh\nshift\nexec {hostile} seed:{number} \"$@\"\n")
        os.chmod("rsh", 0o755)
        far = [program, "-e", f"{work}/rsh", *opts]
        if way == "pull":
            command = [*far, "h:from/", "to/"]
        elif way == "push":
            command = [*far, "from/", "h:to/"]
        else:
            # What a client would start the server with.
            paths = ["from/", "h:to/"] if gets else ["h:from/", "to/"]
            with open("rsh", "w", encoding="utf-8") as out:
                out.write('#!/bin/sh\nshift\nshift\nfor a; do printf "%s\\0" "$a"; done > args\nexit 1\n')
            subprocess.run([*far, *paths], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
            if not os.path.exists("args"):
                statuses["no server"] += 1
                continue
            with open("args", encoding="utf-8") as text:
                command = [hostile, f"seed:{number}", "--client", program, *text.read().split("\0")[:-1]]
        safe = ["outside", "more", "names"] + (["from"] if gets or "--remove-source-files" not in opts else [])
        before = seen(*safe)
        child = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True)
        try:
            said = child.communicate(timeout=40)[0].decode(errors="replace")
            status = child.returncode
        except subprocess.TimeoutExpired:
            os.killpg(child.pid, signal.SIGKILL)
            said, status = child.communicate()[0].decode(errors="replace"), "hangs"
        after, bad = seen(*safe), []
        for path in sorted(set(before) | set(after)):
            # A file here can get one more name by --link-dest, and that is all.
            if before.get(path) != after.get(path):
                bad.append(f"{path}: {before.get(path)} -> {after.get(path)}")
        if status in ("hangs", 99) or status < 0 or status > 127 or f"{program}" in said and "panicked" in said or "rsync/src" in said:
            bad.append(f"it ends with {status}")
        memory = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss // 1024
        if memory > most:
            most = memory
            if memory > 150:
                bad.append(f"{memory} MB")
        statuses[status] += 1
        if bad:
            wrong += 1
            print(f"== {number} {way} {' '.join(opts)}\n   " + "\n   ".join(bad))
        if bad or os.environ.get("SHOW"):
            print(said[-1500:])
        sys.stdout.flush()
    os.chdir("/")
    shutil.rmtree(work, ignore_errors=True)
    print("runs", count, "wrong", wrong, "statuses", dict(statuses), f"at most {most} MB")


if __name__ == "__main__":
    main()
