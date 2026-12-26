"""Kill vi at chosen moments, and see what -r brings back: kill.py VI"""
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


def attempt(vi, before, keys, shown, pause):
    """The text that the file has after the kill, and the one that -r gives."""
    with tempfile.TemporaryDirectory(prefix="vi-kill.") as folder:
        folder = os.path.realpath(folder)
        os.mkdir(folder + "/copies", 0o700)
        with open(folder + "/doc", "wb") as file:
            file.write(before)
        pid, fd = start(vi, folder)
        try:
            wait(fd, b"three")
            os.write(fd, keys)
            wait(fd, shown)
            time.sleep(pause)
        finally:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
            os.close(fd)
        # .bu-ex-open- says only who has the file open.
        copies = [n for n in os.listdir(folder + "/copies") if re.match(r"\.bu-ex-\d", n)]
        assert copies, "there is no copy"
        for name in copies:
            mode = os.stat(f"{folder}/copies/{name}").st_mode
            assert mode & 0o777 == 0o600, f"{name} has mode {mode:o}"
        with open(folder + "/doc", "rb") as file:
            left = file.read()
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
            return left, file.read()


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
    return failed != 0


sys.exit(main())
