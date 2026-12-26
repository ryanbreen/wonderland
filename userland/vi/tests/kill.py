"""Kill vi at chosen moments, and see what -r brings back: kill.py VI"""
import contextlib
import fcntl
import os
import pty
import re
import select
import signal
import struct
import sys
import tempfile
import termios
import time

LINE = b"a line of the text that is long enough to look like one\n"
SMALL = b"one\ntwo\nthree\n"
LARGE = b"one\ntwo\nthree\n" + LINE * (3_000_000 // len(LINE))
# A copy of a file this long only names it, and is written again when many lines changed.
LONG = SMALL + LINE * (1_500_000 // len(LINE))
REWRITES = 200
THIRTY = b"".join(b"typed line %d\n" % n for n in range(30))
KEYS = THIRTY.replace(b"\n", b"\r")[:-1]

# What is typed, what the screen shows when vi has done it, seconds without a key, and the text
# that comes back, in front of what the file has after its third line. Without a text it is all of
# the file after a copy of its last line.
MOMENTS = [
    ("in an insertion", b"O" + KEYS, b"line 29", 0, THIRTY + SMALL),
    ("in an insertion that rests", b"O" + KEYS, b"line 29", 6, THIRTY + SMALL),
    ("after the first key", b"iZ", b"Z", 0, b"Z" + SMALL),
    ("between commands", b"xjxjx:\"done\r", b"done", 0, b"ne\nwo\nhree\n"),
    ("between commands that rest", b"xjxjx:\"done\r", b"done", 6, b"ne\nwo\nhree\n"),
    ("after an undo", b"xjxju:\"done\r", b"done", 0, b"ne\ntwo\nthree\n"),
    ("after a file was written", b"x:w\rjxAend", b"woend", 0, b"ne\nwoend\nthree\n"),
    ("after lines moved", b"ddjp:3m0\r:$t0\r:\"done\r", b"done", 0, None),
    ("after a preserve", b"x:preserve\rjx:\"done\r", b"done", 0, b"ne\nwo\nthree\n"),
]


def start(vi, folder, *args):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(folder)
        env = {"TERM": "xterm", "HOME": folder, "PATH": os.environ["PATH"]}
        env["EXINIT"] = f"set directory={folder}/copies"
        os.execve(vi, [vi, *args, "doc"], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    return pid, fd


def wait(fd, text, seen=b""):
    end = time.monotonic() + 20
    while text not in seen:
        assert time.monotonic() < end, f"{text} did not come: {seen[-300:]}"
        if select.select([fd], [], [], 0.1)[0]:
            seen += os.read(fd, 65536)
    # The copy is written before the screen, so there is nothing more to wait for.


@contextlib.contextmanager
def killed(vi, before):
    """A folder and a vi that shows the text there. It is killed at the end."""
    with tempfile.TemporaryDirectory(prefix="vi-kill.") as folder:
        folder = os.path.realpath(folder)
        os.mkdir(folder + "/copies", 0o700)
        with open(folder + "/doc", "wb") as file:
            file.write(before)
        pid, fd = start(vi, folder)

        def kill():
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
            os.close(fd)

        try:
            wait(fd, b"three")
        except BaseException:
            kill()
            raise
        yield folder, fd, kill


def copies(folder):
    # .bu-ex-open- says only who has the file open.
    return [n for n in os.listdir(folder + "/copies") if re.match(r"\.bu-ex-\d", n)]


def recovered(vi, folder):
    """The text that -r gives."""
    pid, fd = start(vi, folder, "-r")
    os.write(fd, b"\r:w! out\r:q!\r")
    try:
        while os.read(fd, 65536):
            pass
    except OSError:
        pass  # On Linux this is how the terminal of a process that ended says so.
    os.waitpid(pid, 0)
    os.close(fd)
    with open(folder + "/out", "rb") as file:
        return file.read()


def attempt(vi, before, keys, shown, pause):
    """The text that the file has after the kill, and the one that -r gives."""
    with killed(vi, before) as (folder, fd, kill):
        try:
            os.write(fd, keys)
            wait(fd, shown)
            time.sleep(pause)
        finally:
            kill()
        assert copies(folder), "there is no copy"
        for name in copies(folder):
            mode = os.stat(f"{folder}/copies/{name}").st_mode
            assert mode & 0o777 == 0o600, f"{name} has mode {mode:o}"
        with open(folder + "/doc", "rb") as file:
            left = file.read()
        return left, recovered(vi, folder)


def rewrite(vi, share=None):
    """Change each line, which has the copy written again, and kill vi at a share of that time.
    Returns whether the new copy was not in the place of the old one yet, and what -r gives.
    Without a share it returns how long the writing takes."""
    with killed(vi, LONG) as (folder, fd, kill):
        try:
            os.write(fd, b"x:%s/text/words/|1s/$/!/\r")
            end = time.monotonic() + 20
            while len(copies(folder)) < 2:
                assert time.monotonic() < end, "the copy was not written again"
            begun = time.monotonic()
            while share is None and len(copies(folder)) > 1:
                assert time.monotonic() < end, "two copies stay"
            if share is None:
                return time.monotonic() - begun
            while time.monotonic() < begun + share:
                pass
        finally:
            kill()
        during = len(copies(folder)) > 1
        text = recovered(vi, folder)
        # A new copy that had all of its text stays, beside the old one. It is enough by itself.
        left = copies(folder)
        whole = [name for name in left if name.endswith(".new")]
        assert len(left) == 1 + len(whole), f"copies that stay: {left}"
        for old in set(left) - set(whole) if whole else ():
            os.remove(f"{folder}/copies/{old}")
        assert recovered(vi, folder) == text, "-r leaves a copy that is not complete"
        return during, text


def rewrites(vi):
    """Kill vi until that was during the writing of a new copy so many times."""
    time_taken = min(rewrite(vi) for _ in range(5))
    expected = (b"ne!\ntwo\nthree\n" + LONG[len(SMALL):]).replace(b"text", b"words")
    hits = tries = failed = 0
    while hits < REWRITES and tries < 4 * REWRITES:
        during, got = rewrite(vi, time_taken * (tries % REWRITES) / REWRITES)
        tries += 1
        hits += during
        if got != expected:
            failed += 1
            print(f"rewrite, kill {tries}: -r gives {got[:60]}")
    print(f"{tries - failed} of {tries} kills, {hits} of them in {time_taken * 1000:.1f} ms")
    return failed != 0 or hits < REWRITES


def main():
    vi = os.path.abspath(sys.argv[1])
    failed = 0
    for size, before in (("small", SMALL), ("large", LARGE)):
        rest = before[len(SMALL):]
        for name, keys, shown, pause, text in MOMENTS:
            expected = text + rest if text else before.splitlines(True)[-1] + before
            left, got = attempt(vi, before, keys, shown, pause)
            written = b"ne\ntwo\nthree\n" + rest if b":w\r" in keys else before
            if got != expected or left != written:
                failed += 1
                print(f"{size}, {name}: the file has {left[:60]}, and -r gives {got[:60]}")
    print(f"{2 * len(MOMENTS) - failed} of {2 * len(MOMENTS)} moments")
    return rewrites(vi) or failed != 0


sys.exit(main())
