"""Run with the path to the built dialog binary.

What the suite cannot hold: signals, answers that go to files, what must never reach the terminal,
input that comes while a box is open, new sizes, and numbers that are far out of range.
"""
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

    def launch(self, *args, env={}, **more):
        # A terminal of its own, because macOS takes one back when its first program ends.
        self.master, slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        termios.tcsetwinsize(slave, self.size)
        self.before = termios.tcgetattr(self.master)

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

    def test_control_c(self):
        child = self.launch("--passwordbox", "What?", "8", "40")
        self.until(b"Cancel")
        self.keys(b"\x03")
        self.assertNotEqual(self.status(child), 0)
        self.is_restored()

    def test_each_button_and_escape(self):
        for keys, status in ((b"\r", 0), (b"\t\r", 3), (b"\t\t\r", 1), (b"\t\t\t\r", 2), (b"\x1b", 255)):
            with self.subTest(keys=keys):
                child = self.launch("--extra-button", "--help-button", "--yesno", "Well?", "8", "60")
                self.until(b"Help")
                self.keys(keys)
                self.assertEqual(self.status(child), status)
                self.is_restored()

    def test_timeout(self):
        child = self.launch("--timeout", "1", "--menu", "a", "0", "0", "0", "one", "1")
        self.assertEqual(self.status(child), 255)
        self.is_restored()
        child = self.launch("--timeout", "1", "--msgbox", "a", "0", "0", env={"DIALOG_TIMEOUT": "9"})
        self.assertEqual(self.status(child), 9)

    def test_hangup_of_a_command(self):
        child = self.launch("--prgbox", "sleep 60", "10", "40")
        self.until(b"\x1b[?25")
        child.terminate()
        self.assertNotEqual(self.status(child), 0)
        self.is_restored()


class Answers(Case):
    def test_places(self):
        for option, name in (("--stdout", "stdout"), ("--stderr", "stderr"), ("--output-fd=2", "stderr")):
            with self.subTest(option=option), open(self.place / "answer", "w+b") as file:
                child = self.launch(*option.split("="), "--inputbox", "What?", "8", "40", "unseen", **{name: file})
                self.until(b"Cancel")
                self.keys(b"\x7f" * 6 + b"answer\r")
                self.assertEqual(self.status(child), 0)
                file.seek(0)
                self.assertEqual(file.read(), b"answer")
                self.is_restored()

    def test_nothing_but_the_answer_in_a_file(self):
        """A box goes to the terminal when standard output is a file."""
        with open(self.place / "out", "w+b") as file:
            child = self.launch("--yesno", "Well?", "8", "40", stdout=file)
            self.until(b"Well?")
            self.keys(b"\r")
            self.assertEqual(self.status(child), 0)
            file.seek(0)
            self.assertEqual(file.read(), b"")

    def test_passwords_are_not_shown(self):
        with open(self.place / "answer", "w+b") as file:
            child = self.launch("--passwordbox", "Which?", "8", "40", "start", stderr=file)
            self.until(b"Cancel")
            self.keys(b"Xq\r")
            self.assertEqual(self.status(child), 0)
            form = ("--mixedform", "Fill in", "12", "50", "2", "L:", "1", "1", "start", "1", "8", "20", "0", "1")
            child = self.launch(*form, stderr=file)
            self.until(b"Cancel")
            self.keys(b"Xq\r")
            self.assertEqual(self.status(child), 0)
            file.seek(0)
            self.assertEqual(file.read(), b"startXqXqstart\n")
        self.assertNotIn(b"start", self.seen)
        self.assertNotIn(b"Xq", self.seen)

    def test_edited_file_stays(self):
        file = self.place / "text"
        file.write_bytes(b"one\ntwo\n")
        with open(self.place / "answer", "w+b") as answer:
            child = self.launch("--editbox", "text", "12", "40", stderr=answer)
            self.until(b"Cancel")
            self.keys(b"X\t\r")
            self.assertEqual(self.status(child), 0)
            answer.seek(0)
            self.assertEqual(answer.read(), b"Xone\ntwo\n")
        self.assertEqual(file.read_bytes(), b"one\ntwo\n")


class Text(Case):
    def ends(self, *args, keys=b"\r", words=b"OK", **more):
        child = self.launch(*args, **more)
        self.until(words)
        self.keys(keys)
        self.assertEqual(self.status(child), 0, args)
        self.is_harmless()

    def test_control_characters(self):
        (self.place / "file").write_text(EVIL)
        os.mkdir(self.place / "names")
        (self.place / "names" / EVIL.replace("/", "")).touch()
        self.ends("--title", EVIL, "--backtitle", EVIL, "--hline", EVIL, "--ok-label", EVIL + "OK", "--msgbox", EVIL, "10", "60")
        self.ends("--colors", "--title", EVIL, "--msgbox", EVIL, "0", "0")
        self.ends("--menu", EVIL, "0", "0", "0", EVIL, EVIL, stderr=subprocess.DEVNULL)
        self.ends("--item-help", "--checklist", "a", "0", "0", "0", "b", EVIL, "off", EVIL)
        self.ends("--treeview", "a", "0", "0", "0", "b", EVIL, "on", "0")
        self.ends("--buildlist", "a", "0", "0", "0", "b", EVIL, "off", "c", EVIL, "on", stderr=subprocess.DEVNULL)
        self.ends("--inputbox", EVIL, "0", "0", EVIL, stderr=subprocess.DEVNULL)
        self.ends("--form", EVIL, "0", "0", "0", EVIL, "1", "1", EVIL, "1", "30", "20", "0", stderr=subprocess.DEVNULL)
        self.ends("--editbox", "file", "10", "50", keys=b"\t\r", stderr=subprocess.DEVNULL)
        self.ends("--textbox", "file", "10", "50", words=b"EXIT")
        self.ends("--tailbox", "file", "10", "50", words=b"EXIT")
        self.ends("--fselect", "names/", "8", "50", stderr=subprocess.DEVNULL)
        self.ends("--prgbox", "cat file", "10", "50")
        with open(self.place / "file", "rb") as file:
            child = self.launch("--programbox", EVIL, "10", "50", stdin=file)
            self.until(b"OK")
            self.keys(b"\r")
            self.assertEqual(self.status(child), 0)
        with open(self.place / "steps", "w") as file:
            file.write(f"XXX\n50\n{EVIL}\nXXX\n")
        with open(self.place / "steps", "rb") as file:
            self.assertEqual(self.status(self.launch("--gauge", "a", "10", "50", stdin=file)), 0)
        self.is_harmless()

    def test_bad_bytes(self):
        bad = b"a\xff\xfe\xc3(\xe2\x82b\xf0\x9f"
        for box in ([b"--msgbox", bad, "10", "40"], [b"--menu", bad, "0", "0", "0", bad, bad],
                    [b"--inputbox", bad, "0", "0", bad]):
            child = self.launch(*box, stderr=subprocess.DEVNULL)
            self.until(b"OK")
            self.keys(b"\xff\xc3\r")
            self.assertEqual(self.status(child), 0)
        self.seen.decode("utf-8")

    def test_numbers(self):
        """No number makes it fail in an unplanned way."""
        for n in ("99999999999999999999", "2147483647", "-2147483648", "-1", "1", "ten", ""):
            for box in (["--msgbox", "a", n, n], ["--begin", n, n, "--msgbox", "a", "5", "20"],
                        ["--menu", "a", n, n, n, "one", "1"], ["--form", "a", n, n, n, "L", n, n, "i", n, n, n, n],
                        ["--calendar", "a", "0", "0", n, n, n], ["--calendar", "a", "0", "0", "1", "1", n],
                        ["--timebox", "a", "0", "0", n, n, n], ["--rangebox", "a", "0", "0", n, n, n],
                        ["--rangebox", "a", "0", "0", "-2147483648", "2147483647", n],
                        ["--aspect", n, "--tab-len", n, "--msgbox", "a\tb", "0", "0"], ["--pause", "a", "0", "0", "0"],
                        ["--treeview", "a", "0", "0", "0", "b", "c", "on", n], ["--max-input", n, "--inputbox", "a", "0", "0"]):
                child = self.launch("--timeout", "20", *box, stderr=subprocess.PIPE)
                self.keys(b"\x1b[A\x1b[B\x1b[5~\x1b[6~\t\r\r")
                self.assertIn(self.status(child), (0, 1, 255), box)
                self.assertNotIn(b"panicked", child.stderr.read())
                child.stderr.close()

    def test_small_windows(self):
        for size in ((1, 1), (2, 3), (3, 80), (24, 2), (5, 10)):
            self.size = size
            for box in (["--msgbox", "a b c", "0", "0"], ["--yesno", "a", "10", "40"], ["--calendar", "a", "0", "0", "1", "1", "2024"],
                        ["--checklist", "a", "0", "0", "0", "one", "1", "on"], ["--fselect", "/", "0", "0"], ["--timebox", "a", "0", "0"],
                        ["--form", "a", "0", "0", "0", "L", "1", "1", "i", "1", "8", "9", "9"], ["--buildlist", "a", "0", "0", "0", "b", "c", "on"]):
                child = self.launch(*box, stderr=subprocess.PIPE)
                self.keys(b"\t\r")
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

    def test_tail_box_follows_its_file(self):
        with open(self.place / "log", "wb", buffering=0) as log:
            log.write(b"first\n")
            child = self.launch("--tailbox", "log", "12", "40")
            self.until(b"first")
            log.write(b"second\n")
            self.until(b"second")
            self.keys(b"\r")
            self.assertEqual(self.status(child), 0)

    def test_tail_box_behind_another(self):
        with open(self.place / "log", "wb", buffering=0) as log:
            log.write(b"first\n")
            child = self.launch("--begin", "0", "0", "--tailboxbg", "log", "8", "30", "--and-widget",
                                "--begin", "12", "10", "--yesno", "Well?", "6", "30")
            self.until(b"Well?")
            log.write(b"second\n")
            self.until(b"second")
            self.keys(b"\t\r")
            self.assertEqual(self.status(child), 1)

    def test_pause_counts(self):
        child = self.launch("--pause", "Wait", "10", "40", "2")
        self.until(b"1")
        self.assertEqual(self.status(child), 0)

    def test_new_size(self):
        child = self.launch("--menu", "a", "12", "40", "3", "one", "First", "two", "Second")
        self.until(b"Cancel")
        for size in ((40, 120), (8, 20), (1, 1), (24, 80)):
            termios.tcsetwinsize(self.master, size)
            child.send_signal(signal.SIGWINCH)
            time.sleep(0.1)
        self.until(b"Cancel")
        self.keys(b"\x1b[B\t\r")
        self.assertEqual(self.status(child), 1)
        self.is_restored()


if __name__ == "__main__":
    unittest.main()
