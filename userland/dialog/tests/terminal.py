"""Run with the path to the built dialog binary.

What the suite cannot hold: signals, answers that go to files, what must never reach the terminal,
input that comes while a box is open, new sizes, and numbers that are far out of range.
"""
import fcntl
import os
from pathlib import Path
import pty
import re
import resource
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

    def test_an_unfinished_key_ends_nothing(self):
        """The rest of a key can take its time, and neither the deadline nor a signal waits for it."""
        child = self.launch("--timeout", "1", "--yesno", "a", "8", "40")
        self.until(b"No")
        self.keys(b"\x1b[1")
        self.assertEqual(self.status(child), 255)
        child = self.launch("--inputbox", "a", "8", "40", stderr=subprocess.DEVNULL)
        self.until(b"Cancel")
        self.keys(b"\x1b[1")
        time.sleep(0.3)
        self.assertIsNone(child.poll())
        child.terminate()
        self.assertEqual(self.status(child), -signal.SIGTERM)
        self.is_restored()

    def test_sleep_ends_by_a_signal(self):
        child = self.launch("--sleep", "60", "--yesno", "Go on?", "8", "40")
        self.until(b"No")
        self.keys(b"\r")
        time.sleep(0.3)
        self.assertIsNone(child.poll())
        child.terminate()
        self.assertEqual(self.status(child), -signal.SIGTERM)
        self.is_restored()

    def test_sleep_stops_and_goes_on(self):
        child = self.launch("--sleep", "3", "--yesno", "Go on?", "8", "40")
        self.until(b"No")
        # The key waits until the whole box is drawn, and that waits until this reads it.
        while select.select([self.master], [], [], 0.2)[0]:
            self.seen += os.read(self.master, 4096)
        self.keys(b"\r")
        time.sleep(0.3)
        self.keys(b"\x1a")
        self.until(b"\x1b[?1000l")
        self.assertTrue(os.WIFSTOPPED(os.waitpid(child.pid, os.WUNTRACED)[1]))
        child.send_signal(signal.SIGCONT)
        self.until(b"No")
        self.assertEqual(self.status(child), 0)
        self.is_restored()

    def test_an_abort_leaves_the_terminal_in_order(self):
        for more in ([], ["--keep-tite"]):
            child = self.launch(*more, "--yesno", "Well?", "8", "40")
            self.until(b"No")
            child.send_signal(signal.SIGABRT)
            self.assertEqual(self.status(child), -signal.SIGABRT)
            self.is_restored()

    @unittest.skipIf(sys.platform == "darwin", "macOS keeps a program until its output is read, also after SIGKILL")
    def test_an_abort_waits_for_no_output(self):
        child = self.launch("--yesno", "Well?", "8", "40", is_stopped=True)
        time.sleep(0.5)
        child.send_signal(signal.SIGABRT)
        self.assertEqual(self.status(child), -signal.SIGABRT)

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

    def test_a_blank_presses_the_marked_button(self):
        """Without OK, Enter alone still means it. No other button tells a password."""
        for more, keys, status, text in (([], b"Q\t ", 1, b""), ([], b"Q\t\r", 0, b"Q"), (["--extra-button"], b"Q\t ", 3, b""),
                                         (["--help-button"], b"Q\t\t ", 2, b"")):
            with self.subTest(more=more, keys=keys), open(self.place / "answer", "w+b") as file:
                child = self.launch("--no-ok", *more, "--passwordbox", "Which?", "8", "50", stderr=file)
                self.until(b"Cancel")
                self.keys(keys)
                self.assertEqual(self.status(child), status)
                file.seek(0)
                self.assertEqual(file.read(), text)

    def test_an_answer_stays_whatever_comes_later(self):
        """A box that was accepted has written its answer when a later one ends in any way."""
        first = ("--inputbox", "Name", "8", "40", "--and-widget")
        yesno = ("--yesno", "Well?", "8", "40")
        for number in (signal.SIGTERM, signal.SIGHUP, signal.SIGABRT, signal.SIGKILL):
            with self.subTest(number=number), open(self.place / "answer", "w+b") as file:
                child = self.launch("--stdout", *first, *yesno, stdout=file)
                self.until(b"Cancel")
                self.keys(b"Alice\r")
                self.until(b"Well?")
                child.send_signal(number)
                self.assertEqual(self.status(child), -number)
                file.seek(0)
                self.assertEqual(file.read(), b"Alice")
        with open(self.place / "answer", "w+b") as file:
            child = self.launch(*first, "--textbox", "missing", "8", "40", stderr=file)
            self.until(b"Cancel")
            self.keys(b"Alice\r")
            self.assertEqual(self.status(child), 255)
            file.seek(0)
            self.assertTrue(file.read().startswith(b"Alice\ndialog: missing: "))
        self.is_restored()
        # The keys end before the job of a gauge does, and that needs none.
        (self.place / "keys").write_bytes(b"Alice\r")
        for box, status in ((yesno, 255), (("--gauge", "Work", "8", "40", "5"), 0)):
            with self.subTest(box=box), open(self.place / "keys", "rb") as keys, open(self.place / "answer", "w+b") as file:
                ours, theirs = os.pipe()
                fd = keys.fileno()
                child = self.launch("--input-fd", str(fd), *first, *box, pass_fds=[fd], stdin=ours, stderr=file)
                os.close(ours)
                if status == 0:
                    self.until(b"5%")
                    time.sleep(0.3)
                    os.write(theirs, b"70\n")
                    self.until(b"70%")
                os.close(theirs)
                self.assertEqual(self.status(child), status)
                file.seek(0)
                self.assertEqual(file.read(), b"Alice")
                self.is_restored()

    def test_passwords_are_told_when_they_are_accepted(self):
        """Neither Help, Cancel, Escape, nor the deadline tells one, and none of them its last key."""
        cancel, help = b"\x1b[<0;34;14M", b"\t\t\t\r"
        for keys, status, text in ((b"Q\r", 0, b"Q"), (b"Q" + help, 2, b""), (b"Q\t\t\r", 1, b""), (b"Q\x1b", 255, b""),
                                   (b"Q", 255, b""), (b"Q" + cancel, 1, b"")):
            with self.subTest(keys=keys), open(self.place / "answer", "w+b") as file:
                child = self.launch("--last-key", "--help-button", "--help-status", "--timeout", "1", "--begin", "7", "10",
                                    "--passwordbox", "Which?", "8", "50", stderr=file)
                self.until(b"Help")
                self.keys(keys)
                self.assertEqual(self.status(child), status)
                file.seek(0)
                self.assertEqual(file.read(), text)
        form = ("--mixedform", "Fill in", "12", "50", "2", "N:", "1", "1", "me", "1", "8", "20", "0", "0", "P:", "2", "1", "pass", "2", "8", "20", "0", "1")
        for keys, text in ((b"\r", b"me\npass\n"), (b"\t\t\t\r", b"HELP N:\nme\n\n")):
            with self.subTest(keys=keys), open(self.place / "answer", "w+b") as file:
                child = self.launch("--last-key", "--help-button", "--help-status", *form, stderr=file)
                self.until(b"Help")
                self.keys(keys)
                self.status(child)
                file.seek(0)
                self.assertEqual(file.read(), text)

    def test_keys_from_a_file(self):
        (self.place / "keys").write_bytes(b"yes\r")
        with open(self.place / "keys", "rb") as keys, open(self.place / "answer", "w+b") as answer:
            fd = keys.fileno()
            child = self.launch("--input-fd", str(fd), "--inputbox", "What?", "8", "40", pass_fds=[fd], stderr=answer)
            self.assertEqual(self.status(child), 0)
            answer.seek(0)
            self.assertEqual(answer.read(), b"yes")
        self.is_restored()

    def test_a_new_file_of_settings_keeps_the_keys(self):
        file = self.place / "rc"
        file.write_text("use_shadow = OFF\nbindkey * ^F HELPFILE\n")
        for name in ("rc", "link"):
            (self.place / "link").exists() or (self.place / "link").symlink_to("rc")
            child = self.launch("--create-rc", name, env={"DIALOGRC": name})
            self.assertEqual(self.status(child), 0)
            text = file.read_text()
            self.assertIn("\nbindkey * ^F HELPFILE\n", text)
            self.assertIn("\nuse_shadow = OFF\n", text)
        self.assertTrue((self.place / "link").is_symlink())
        self.assertEqual(sorted(p.name for p in self.place.iterdir()), ["link", "rc"])

    @unittest.skipIf(os.geteuid() == 0, "root may write each file")
    def test_a_file_that_one_may_not_write_is_not_replaced(self):
        file = self.place / "old"
        (self.place / "rc").symlink_to("old")
        for mode in (0o000, 0o400):
            file.write_text("aspect = 3\n")
            file.chmod(mode)
            child = self.launch("--create-rc", "rc", env={"DIALOGRC": "rc"}, stderr=subprocess.PIPE)
            self.assertEqual(self.status(child), 255)
            self.assertIn(b"dialog: rc: ", child.stderr.read())
            child.stderr.close()
            file.chmod(0o600)
            self.assertEqual(file.read_text(), "aspect = 3\n")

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

    def test_colors_move_with_their_text(self):
        (self.place / "file").write_text("\u754c\u00e9\\Z1abcdefghijklmnopqrst\n")
        child = self.launch("--color-mode", "2", "--textbox", "file", "8", "20")
        self.until("\u754c\u00e9abc".encode())
        self.keys(b"\x1b[C")
        self.until("\u00e9abcd".encode())
        self.keys(b"\r")
        self.assertEqual(self.status(child), 0)
        self.is_restored()

    def test_narrow_gauges(self):
        for columns in range(1, 13):
            child = self.launch("--mixedgauge", "Work", "12", str(columns), "50", "Copy", "7", "Paste", "-30", stderr=subprocess.PIPE)
            self.assertEqual(self.status(child), 0)
            self.assertEqual(child.stderr.read(), b"")
            child.stderr.close()

    def test_files_without_an_end(self):
        os.mkfifo(self.place / "pipe")
        for box in ("--textbox", "--editbox"):
            for signal_, status in ((None, 255), (signal.SIGTERM, -signal.SIGTERM)):
                child = self.launch(box, "pipe", "10", "40", stderr=subprocess.DEVNULL)
                self.until(b"\x1b[?25")
                time.sleep(0.3)
                child.send_signal(signal_) if signal_ else self.keys(b"\x1b")
                self.assertEqual(self.status(child), status)
                self.is_restored()
            child = self.launch("--timeout", "1", box, "pipe", "10", "40", stderr=subprocess.DEVNULL)
            self.assertEqual(self.status(child), 255)
            # It is no more than so much.
            child = self.launch(box, "/dev/zero", "10", "40", stderr=subprocess.PIPE)
            self.assertEqual(self.status(child), 255)
            self.assertIn(b"/dev/zero: ", child.stderr.read())
            child.stderr.close()

    def test_what_is_typed_before_a_file_is_there_counts(self):
        os.mkfifo(self.place / "pipe")
        for keys, status in ((b"\t", 1), (b"\t\x1b[Z", 0)):
            with self.subTest(keys=keys):
                child = self.launch("--default-button", "ok", "--editbox", "pipe", "10", "40", stderr=subprocess.DEVNULL)
                self.until(b"\x1b[?25")
                self.keys(keys)
                time.sleep(0.4)
                (self.place / "pipe").write_text("text\n")
                self.until(b"Cancel")
                self.keys(b"\x04")
                self.assertEqual(self.status(child), status)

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

    def test_a_gauge_that_never_waits_ends_by_a_signal(self):
        with subprocess.Popen(["yes", "50"], stdout=subprocess.PIPE) as flood:
            child = self.launch("--gauge", "Start", "8", "40", "5", stdin=flood.stdout)
            flood.stdout.close()
            self.until(b"50%")
            child.terminate()
            self.assertEqual(self.status(child), -signal.SIGTERM)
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

    def test_a_finished_command_rests(self):
        """Its box does not keep the processor busy, also where another one behind it goes on."""
        (self.place / "log").write_text("first\n")
        before = resource.getrusage(resource.RUSAGE_CHILDREN)
        child = self.launch("--tailboxbg", "log", "8", "40", "--and-widget", "--prgbox", "printf done", "10", "40")
        self.until(b"OK")
        time.sleep(1.5)
        self.keys(b"\r")
        self.assertEqual(self.status(child), 0)
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        self.assertLess(after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime, 0.3)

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
