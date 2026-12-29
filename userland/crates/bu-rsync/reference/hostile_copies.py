#!/usr/bin/env python3
"""Random copies with another end that means harm: hostile_copies.py FIRST COUNT PROGRAM HOSTILE [KIND]

HOSTILE is the example of userland/rsync with that name. By turns PROGRAM is the client that gets files, the server
that gets files, the client that sends some, and the server that sends some. It may give up in any way, but it must not
crash, hang, take much memory, or touch a file outside of the destination.

KIND is another way to meet such an end. "daemon": HOSTILE is a daemon, and PROGRAM its client. PROGRAM must neither show
the password nor steer the terminal. "batch": PROGRAM writes a batch of what HOSTILE or an honest copy sends, and reads it
after bytes in it were changed.

Ahead of them come copies in which little says that much is to be held: many long attributes, and a packed piece that
gets long. There the program stays below a limit of its own.
"""
import collections
import hashlib
import os
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

GETS = ["--delete", "--delete-after", "--delete-delay --force", "-b", "-b --backup-dir=.old", "-b --backup-dir=d/.old", "--partial",
        "--partial-dir=.p", "--delay-updates", "--partial-dir=.p --delay-updates", "-T .t", "-T d", "--link-dest=../more", "--copy-dest=../more",
        "--compare-dest=../more", "--link-dest=d", "--inplace", "-u", "-K", "--fake-super", "--append", "--append-verify", "-S",
        "--mkpath", "--fuzzy", "--preallocate", "--existing", "--delete-missing-args", "--trust-sender"]
BOTH = ["-H", "-AX", "-X", "-c", "-z", "--zc=lz4", "--zc=zstd", "--zc=zlib", "-R", "--no-inc-recursive", "-n", "--numeric-ids", "-U",
        "--iconv=utf8,latin1", "-i", "-vv", "--stats", "--remove-source-files", "-I", "--no-W", "-B700", "--cc=md5", "--cc=none",
        "--max-alloc=8M", "--filter=:_.rules", "--timeout=5", "--files-from=../names", "-d", "--munge-links", "--safe-links"]


def build(link=True):
    for name, data in {"from/a": 3000, "from/d/b": 90000, "from/d/c": 10, "to/a": 3000, "to/d/b": 80000, "to/old": 100, "more/a": 3000,
                       "more/d/b": 50000, "outside/secret": 50, "outside/d/x": 50}.items():
        os.makedirs(os.path.dirname(name), exist_ok=True)
        with open(name, "wb") as out:
            out.write((name.encode() + b" is what this file says\n") * (data // 20))
        os.utime(name, (1_600_000_000, 1_600_000_000))
    os.symlink("../outside", "to/way")
    if link:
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


# What the batch has at least: the values alone, or the piece in its packed form.
FLOODED = {"64 values of 4 MiB": 64 << 22, "a piece of 16 kB for 500 MiB": 16000}


def write(command, option):
    """Run COMMAND with OPTION for a batch b, and give its size. It goes through a pipe, so that what a run that fails has written stays."""
    os.mkfifo("w")
    keeper = os.open("w", os.O_RDWR)
    with open("b", "wb") as out:
        end = os.open("w", os.O_RDONLY)
        cat = subprocess.Popen(["cat"], stdin=end, stdout=out)
        os.close(end)
    child = subprocess.Popen([*command[:-2], f"{option}=w", *command[-2:]], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL, start_new_session=True)
    try:
        child.wait(40)
    except subprocess.TimeoutExpired:
        os.killpg(child.pid, signal.SIGKILL)
        child.wait()
    os.close(keeper)
    cat.wait()
    os.unlink("w")
    return os.path.getsize("b")


def floods(program, hostile):
    """How much memory the program takes when it may have 1 or 8 MiB for one thing, in both roles in which it gets files."""
    wrong = 0
    for what, (opts, script) in FLOODS.items():
        for way, most in (("pull", "1m"), ("pull", "8m"), ("receives", "1m"), ("batch", "1m")):
            for name in os.listdir("."):
                shutil.rmtree(name) if os.path.isdir(name) else os.unlink(name)
            os.mkdir("to")
            with open("script", "w", encoding="utf-8") as out:
                out.write(script)
            with open("rsh", "w", encoding="utf-8") as out:
                out.write(f"#!/bin/sh\nshift\nexec {hostile} script \"$@\"\n" if way != "receives"
                          else '#!/bin/sh\nshift\nshift\nfor a; do printf "%s\\0" "$a"; done > args\nexit 1\n')
            os.chmod("rsh", 0o755)
            command = [program, "-e", os.getcwd() + "/rsh", *opts.split(), "--no-i-r", f"--max-alloc={most}"]
            if way == "pull":
                command += ["h:from/", "to/"]
            elif way == "batch":
                written = write([*command[:-1], "h:from/", "new/"], "--write-batch")
                command = [program, *opts.split(), f"--max-alloc={most}", "--read-batch=b", "to/"]
            else:
                subprocess.run([*command, "./", "h:to/"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
                with open("args", encoding="utf-8") as text:
                    command = [hostile, "script", "--client", program, *text.read().split("\0")[:-1]]
            # The other end takes memory too, so that of the program alone is asked of the system.
            child = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True)
            peaks = [0]
            said, status, used = finish(child, 60, lambda: peaks.append(memory(program)))
            # A run may end before anybody has looked. What the system says of it holds for the other end too.
            peak = max(peaks) or used
            bad = not 0 < peak <= 40 or status == 0 and way != "receives"
            if way == "batch" and written < FLOODED[what]:
                bad, said = True, f"the batch has only {written} bytes\n" + said
            wrong += bad
            print(f"{'== ' if bad else ''}{what}, {way}, --max-alloc={most}: at most {peak} MB, status {status}")
            if bad or os.environ.get("SHOW"):
                print(said[-600:])
    return wrong


def finish(child, limit, look=lambda: None):
    """Wait for CHILD, and give what it said, its status, and the most memory in MB that it or a process of its took.
    LOOK is called again and again until then."""
    text = tempfile.TemporaryFile()
    drain = threading.Thread(target=shutil.copyfileobj, args=(child.stdout, text))
    drain.start()
    start, late = time.monotonic(), False
    while True:
        look()
        number, end, used = os.wait4(child.pid, os.WNOHANG)
        if number:
            break
        if not late and time.monotonic() - start > limit:
            os.killpg(child.pid, signal.SIGKILL)
            late = True
        time.sleep(0.0005)
    child.returncode = os.waitstatus_to_exitcode(end)
    drain.join()
    text.seek(0)
    return text.read().decode(errors="replace"), "hangs" if late else child.returncode, used.ru_maxrss // 1024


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


def batch(r, command, opts):
    """Write a batch with COMMAND, or from an honest copy, and change it. The command that reads it comes back."""
    opts = [opt for opt in opts if not opt.startswith("--files-from")]
    command = [word for word in command if not word.startswith("--files-from")]
    if r.random() < .5:
        command = [command[0], *opts, "from/", "to/"]
    write(command, r.choice(["--write-batch", "--only-write-batch"]))
    with open("b", "rb") as text:
        data = bytearray(text.read())
    for _ in range(r.choice([0, 1, 1, 2, 5, 50])):
        at = r.randrange(min(len(data), r.choice([20, 200, 2000, 200000])) + 1)
        way = r.randrange(6)
        if way == 0:
            del data[at:]
        elif way == 1:
            del data[at:at + r.choice([1, 2, 4, 100])]
        elif way == 2:
            data[at:at] = r.randbytes(r.choice([1, 4, 20]))
        elif way == 3:
            data[at:at + 4] = r.choice([b"\xff\xff\xff\x7f", b"\xff\xff\xff\xff", b"\0\0\0\x80", bytes(4)])
        elif at < len(data):
            data[at] = r.choice([data[at] ^ 1 << r.randrange(8), r.randrange(256)])
    shutil.rmtree("to")
    shutil.rmtree("from")
    shutil.rmtree("more")
    os.unlink("names")
    os.unlink("outside/d/x")
    build(link=False)
    with open("b", "wb") as out:
        out.write(data)
    if r.random() < .3:
        opts = r.choice([["-a"], ["-r"], ["-rlt", "--delete"], ["-aH", "--inplace"], ["-aX", "-b"]])
    return [command[0], *opts, "--read-batch=b", "to/"]


def main():
    first, count, program, hostile = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3], sys.argv[4]
    kind = sys.argv[5] if len(sys.argv) > 5 else ""
    work = tempfile.mkdtemp(prefix="hostile.")
    os.chdir(work)
    statuses, wrong, most = collections.Counter(), floods(program, hostile), 0
    for number in range(first, first + count):
        r = random.Random(number)
        for name in os.listdir("."):
            shutil.rmtree(name) if os.path.isdir(name) else os.unlink(name)
        build()
        way = {"": ["pull", "receives", "push", "sends"], "daemon": ["pull", "push"], "batch": ["pull"]}[kind]
        way = way[number % len(way)]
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
        far, env = [program, "-e", f"{work}/rsh", *opts], dict(os.environ)
        if kind == "daemon":
            command = [program, *opts, *(["me@h::m/from/", "to/"] if gets else ["from/", "me@h::m/to/"])]
            env.update(RSYNC_CONNECT_PROG=f"{hostile} seed:{number} --daemon", RSYNC_PASSWORD="open sesame")
        elif way == "pull":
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
        if kind == "batch":
            command = batch(r, command, opts)
        safe = ["outside", "more", "names"] + (["from"] if gets or "--remove-source-files" not in opts else [])
        before = seen(*safe)
        child = subprocess.Popen(command, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True)
        said, status, memory = finish(child, 40)
        after, bad = seen(*safe), []
        for path in sorted(set(before) | set(after)):
            # A file here can get one more name by --link-dest, and that is all.
            if before.get(path) != after.get(path):
                bad.append(f"{path}: {before.get(path)} -> {after.get(path)}")
        if status in ("hangs", 99) or status < 0 or status > 127 or f"{program}" in said and "panicked" in said or "rsync/src" in said:
            bad.append(f"it ends with {status}")
        if "\x1b" in said or "open sesame" in said:
            bad.append("it shows what it must not")
        most = max(most, memory)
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
