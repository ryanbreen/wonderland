"""Run with the path to the built whiptail binary.

What the suite cannot hold: signals, answers that go to files, what must never reach the terminal,
input that comes while a box is open, new sizes, and numbers that are far out of range.
"""
import contextlib
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import signal
import subprocess
import sys
import tempfile
import termios
import time
import unittest

BINARY = Path(sys.argv.pop(1)).resolve()
# What must not get out: a title for the window, a bell, and both as single characters of C1.
EVIL = "a\x1b]0;evil\x07b\x9d0;c\x9c\x9b31md\x7f\x08e"


class Case(unittest.TestCase):
    def setUp(self):
        place = tempfile.TemporaryDirectory()
        self.addCleanup(place.cleanup)
        self.place = Path(place.name).resolve()
        self.size = 24, 80
        self.seen = b""

    def launch(self, *args, env={}, is_stopped=False, **more):
        # A terminal of its own, because macOS takes one back when its first program ends.
        self.master, slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        termios.tcsetwinsize(slave, self.size)
        self.before = termios.tcgetattr(self.master)
        if is_stopped:
            # As with Control-S.
            termios.tcflow(slave, termios.TCOOFF)

        def session():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        tty = {name: slave for name in ("stdin", "stdout", "stderr")}
        env = {"TERM": "xterm", "LC_ALL": "C.UTF-8", "PATH": "/usr/bin:/bin"} | env
        child = subprocess.Popen([BINARY, *args], cwd=self.place, preexec_fn=session, env=env, **(tty | more))
        self.addCleanup(os.close, slave)
        self.addCleanup(self.finish, child)
        return child

    def finish(self, child):
        if child.poll() is None:
            child.kill()
            self.status(child)

    def until(self, words):
        """Read until the words come, in any colors. What was read before does not count."""
        end = time.monotonic() + 10
        new = b""
        while words not in re.sub(rb"\x1b(\[[\d;]*m|\(B)", b"", new):
            ready = select.select([self.master], [], [], max(0, end - time.monotonic()))[0]
            self.assertTrue(ready, (words, new[-300:]))
            new += os.read(self.master, 4096)
        self.seen += new
        return new

    def keys(self, keys):
        os.write(self.master, keys)

    def status(self, child):
        """The exit status. On macOS a program ends only when its output is read."""
        end = time.monotonic() + 10
        while (ended := child.poll()) is None or select.select([self.master], [], [], 0)[0]:
            self.assertLess(time.monotonic(), end, "still running")
            if select.select([self.master], [], [], 0.01)[0]:
                new = os.read(self.master, 4096)
                self.seen += new
                if ended is not None and not new:
                    break
        return child.returncode

    def is_restored(self):
        self.assertEqual(termios.tcgetattr(self.master), self.before)
        self.assertGreater(self.seen.rfind(b"\x1b[?25h"), self.seen.rfind(b"\x1b[?25l"), "the cursor is hidden")
        self.assertGreaterEqual(self.seen.rfind(b"\x1b[?1000l"), self.seen.rfind(b"\x1b[?1000h"), "the mouse is reported")

    def is_harmless(self):
        text = self.seen.decode("utf-8")
        for bad in ("\x1b]", "\x07", "\x7f", "\x9b", "\x9c", "\x9d"):
            self.assertNotIn(bad, text)


class Ends(Case):
    def test_signals(self):
        for number in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT, signal.SIGQUIT):
            with self.subTest(number=number):
                child = self.launch("--inputbox", "What?", "8", "40")
                self.until(b"Cancel")
                child.send_signal(number)
                self.assertNotEqual(self.status(child), 0)
                self.is_restored()

    def test_an_abort_leaves_the_terminal_in_order(self):
        child = self.launch("--yesno", "Well?", "8", "40")
        self.until(b"<No>")
        child.send_signal(signal.SIGABRT)
        self.assertEqual(self.status(child), -signal.SIGABRT)
        self.is_restored()

    def test_a_signal_waits_for_no_output(self):
        """Neither a full pipe nor a terminal that was stopped with Control-S keeps the program there."""
        ours, theirs = os.pipe()
        self.addCleanup(os.close, ours)
        self.addCleanup(os.close, theirs)
        os.set_blocking(theirs, False)
        with contextlib.suppress(BlockingIOError):
            while os.write(theirs, b"x"):
                pass
        os.set_blocking(theirs, True)
        for more in ({"stdout": theirs}, {"is_stopped": True}):
            if "is_stopped" in more and sys.platform == "darwin":
                # macOS keeps a program until its output is read, also after SIGKILL.
                continue
            with self.subTest(more=more):
                child = self.launch("--infobox", "Working", "8", "40", **more)
                time.sleep(0.5)
                self.assertIsNone(child.poll())
                child.terminate()
                self.assertEqual(self.status(child), -signal.SIGTERM)
                self.assertTrue(os.get_blocking(theirs))

    def test_an_unfinished_key_ends_nothing(self):
        child = self.launch("--inputbox", "a", "8", "40", stderr=subprocess.DEVNULL)
        self.until(b"Cancel")
        self.keys(b"\x1b[1")
        time.sleep(0.3)
        self.assertIsNone(child.poll())
        child.terminate()
        self.assertEqual(self.status(child), -signal.SIGTERM)
        self.is_restored()

    def test_each_button_and_escape(self):
        for keys, status in ((b"\r", 0), (b"\t\r", 1), (b"\x1b", 255)):
            with self.subTest(keys=keys):
                child = self.launch("--yesno", "Well?", "8", "60")
                self.until(b"<No>")
                self.keys(keys)
                self.assertEqual(self.status(child), status)
                self.is_restored()


class Answers(Case):
    def test_places(self):
        for option, name in ((), "stderr"), (("--output-fd", "FD"), None), (("--output-fd=2",), "stderr"):
            with self.subTest(option=option), open(self.place / "answer", "w+b") as file:
                option = [str(file.fileno()) if word == "FD" else word for word in option]
                more = {name: file} if name else {"pass_fds": [file.fileno()]}
                child = self.launch(*option, "--inputbox", "What?", "8", "40", "unseen", **more)
                self.until(b"Cancel")
                self.keys(b"\x7f" * 6 + b"answer\r")
                self.assertEqual(self.status(child), 0)
                file.seek(0)
                self.assertEqual(file.read(), b"answer")
                self.is_restored()

    def test_an_answer_behind_the_box(self):
        """Both go to standard output if the options want that."""
        with open(self.place / "answer", "w+b") as file:
            child = self.launch("--output-fd", "1", "--menu", "Pick", "12", "40", "2", "a", "Alpha", "b", "Beta", stdout=file)
            # The keys wait for the box.
            while termios.tcgetattr(self.master)[3] & termios.ICANON:
                time.sleep(0.001)
            self.keys(b"\r")
            self.assertEqual(self.status(child), 0)
            file.seek(0)
            text = file.read()
        self.assertIn(b"Alpha", text)
        self.assertTrue(text.endswith(b"a"), text[-20:])

    def test_passwords_are_not_shown(self):
        with open(self.place / "answer", "w+b") as file:
            child = self.launch("--passwordbox", "Which?", "8", "40", "start", stderr=file)
            self.until(b"Cancel")
            self.keys(b"Xq\r")
            self.assertEqual(self.status(child), 0)
            file.seek(0)
            self.assertEqual(file.read(), b"startXq")
        self.assertNotIn(b"start", self.seen)
        self.assertNotIn(b"Xq", self.seen)


class Text(Case):
    def ends(self, *args, keys=b"\r", words=b"<", **more):
        child = self.launch(*args, **more)
        self.until(words)
        self.keys(keys)
        self.assertEqual(self.status(child), 0, args)
        self.is_harmless()

    def test_control_characters(self):
        (self.place / "file").write_text(EVIL)
        self.ends("--title", EVIL, "--backtitle", EVIL, "--ok-button", EVIL, "--msgbox", EVIL, "10", "60")
        self.ends("--menu", EVIL, "0", "0", "0", EVIL, EVIL, stderr=subprocess.DEVNULL)
        self.ends("--checklist", "a", "0", "0", "0", EVIL, EVIL, "off")
        self.ends("--inputbox", EVIL, "0", "0", EVIL, stderr=subprocess.DEVNULL)
        self.ends("--textbox", "file", "10", "50")
        with open(self.place / "steps", "w") as file:
            file.write(f"XXX\n50\n{EVIL}\nXXX\n")
        with open(self.place / "steps", "rb") as file:
            self.assertEqual(self.status(self.launch("--gauge", "a", "10", "50", "0", stdin=file)), 0)
        self.is_harmless()

    def test_bad_bytes(self):
        bad = b"a\xff\xfe\xc3(\xe2\x82b\xf0\x9f"
        for box in ([b"--msgbox", bad, "10", "40"], [b"--menu", bad, "0", "0", "0", bad, bad],
                    [b"--inputbox", bad, "0", "0", bad]):
            child = self.launch(*box, stderr=subprocess.DEVNULL)
            self.until(b"<")
            self.keys(b"\xff\xc3\r")
            self.assertEqual(self.status(child), 0)
        self.seen.decode("utf-8")

    def test_files_without_an_end(self):
        os.mkfifo(self.place / "pipe")
        for signal_, status in ((None, 255), (signal.SIGTERM, -signal.SIGTERM)):
            child = self.launch("--textbox", "pipe", "10", "40")
            self.until(b"\x1b[?25")
            time.sleep(0.3)
            child.send_signal(signal_) if signal_ else self.keys(b"\x1b")
            self.assertEqual(self.status(child), status)
            self.is_restored()
        # What is typed before it is there counts.
        child = self.launch("--textbox", "pipe", "10", "40")
        self.until(b"\x1b[?25")
        self.keys(b"\t\r")
        time.sleep(0.3)
        (self.place / "pipe").write_text("text\n")
        self.assertEqual(self.status(child), 0)
        # It is no more than so much.
        child = self.launch("--textbox", "/dev/zero", "10", "40", stderr=subprocess.PIPE)
        self.assertEqual(self.status(child), 255)
        self.assertIn(b"/dev/zero: ", child.stderr.read())
        child.stderr.close()

    def test_sizes(self):
        """No size makes it fail in an unplanned way."""
        for size in ((24, 80), (1, 1), (2, 3), (3, 80), (24, 2), (5, 10)):
            self.size = size
            for n in ("0", "2147483647", "-2147483648", "-1", "1"):
                for box in (["--msgbox", "a b c", n, n], ["--scrolltext", "--yesno", "a", n, n], ["--inputbox", "a", n, n],
                            ["--menu", "a", n, n, n, "one", "1"], ["--fb", "--checklist", "a", n, n, n, "one", "1", "on"]):
                    child = self.launch(*box, stderr=subprocess.PIPE)
                    # An Enter that comes before the box is a line feed, which is no key of a box.
                    while termios.tcgetattr(self.master)[3] & termios.ICANON and child.poll() is None:
                        time.sleep(0.001)
                    if child.poll() is None:
                        self.keys(b"\x1b[A\x1b[B\x1b[5~\x1b[6~\t\r\r")
                    self.assertIn(self.status(child), (0, 1, 255), (size, box))
                    self.assertNotIn(b"panicked", child.stderr.read())
                    child.stderr.close()


class Time(Case):
    def test_gauge_follows_its_input(self):
        ours, theirs = os.pipe()
        child = self.launch("--gauge", "Start", "8", "40", "5", stdin=ours)
        os.close(ours)
        self.until(b"5%")
        os.write(theirs, b"30\n")
        self.until(b"30")
        os.write(theirs, b"XXX\n60\nOther\nXXX\n")
        self.until(b"Other")
        self.assertIsNone(child.poll())
        os.close(theirs)
        self.assertEqual(self.status(child), 0)
        self.is_restored()

    def test_gauge_with_an_open_input_ends_by_signal(self):
        ours, theirs = os.pipe()
        self.addCleanup(os.close, theirs)
        child = self.launch("--gauge", "Start", "8", "40", "5", stdin=ours)
        os.close(ours)
        self.until(b"5%")
        child.terminate()
        self.assertNotEqual(self.status(child), 0)
        self.is_restored()

    def test_a_gauge_that_never_waits_ends_by_a_signal(self):
        with subprocess.Popen(["yes", "50"], stdout=subprocess.PIPE) as flood:
            child = self.launch("--gauge", "Start", "8", "40", "5", stdin=flood.stdout)
            flood.stdout.close()
            self.until(b"50%")
            child.terminate()
            self.assertEqual(self.status(child), -signal.SIGTERM)
        self.is_restored()

    def test_new_size(self):
        child = self.launch("--menu", "a", "12", "40", "3", "one", "First", "two", "Second")
        self.until(b"Cancel")
        for size in ((40, 120), (8, 20), (1, 1), (24, 80)):
            termios.tcsetwinsize(self.master, size)
            child.send_signal(signal.SIGWINCH)
            time.sleep(0.1)
        self.until(b"Cancel")
        self.keys(b"\t\t\r")
        self.assertEqual(self.status(child), 1)
        self.is_restored()


if __name__ == "__main__":
    unittest.main()
