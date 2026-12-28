"""Run with the path to the built less binary.

The btest file size limit is smaller than the sparse fixture. Exercise the
actual key loop, including a live producer and a controlling terminal.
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
# A prompt keeps the end of a long name, so the tests give a short one.
os.chdir(Path(__file__).resolve().parents[1] / "suite/inputs")
PAGES = Path("pipe.in")


class Screen:
    """The text on a terminal, as far as less moves on it."""

    PART = re.compile(rb"\x1b\[([?\d;]*)([A-Za-z])|\x1b(.)|([\r\n\b\a])|([^\x1b\r\n\b\a]+)", re.S)

    def __init__(self, rows):
        self.rows = [b""] * rows
        self.y = self.x = 0

    def feed(self, data):
        for args, final, escape, control, text in self.PART.findall(data):
            row = self.rows[self.y]
            if text:
                self.rows[self.y] = row[:self.x].ljust(self.x) + text + row[self.x + len(text):]
                self.x += len(text)
            elif control == b"\r":
                self.x = 0
            elif control == b"\b" or final == b"D":
                self.x = max(0, self.x - int(args or 1))
            elif control == b"\n":
                if self.y == len(self.rows) - 1:
                    self.rows = self.rows[1:] + [b""]
                self.y = min(self.y + 1, len(self.rows) - 1)
            elif escape == b"M" and self.y == 0:
                self.rows = [b""] + self.rows[:-1]
            elif final == b"H":
                self.y, self.x = (int(n) - 1 for n in (args or b"1;1").split(b";"))
            elif final == b"K":
                self.rows[self.y] = row[:self.x]
            elif final == b"J":
                self.rows[self.y:] = [row[:self.x]] + [b""] * (len(self.rows) - self.y - 1)


class Pager(unittest.TestCase):
    def launch(self, *args, pipe=False, less="", history="-", folder=None, **more):
        master, slave = pty.openpty()
        self.addCleanup(os.close, slave)
        termios.tcsetwinsize(slave, (6, 80))
        self.saved = termios.tcgetattr(slave)
        self.screen = Screen(6)
        self.master = master

        def session():
            os.setsid()
            fcntl.ioctl(1, termios.TIOCSCTTY, 0)

        self.child = subprocess.Popen(
            [BINARY, *args], stdout=slave, stderr=slave, preexec_fn=session,
            stdin=subprocess.PIPE if pipe else slave, cwd=folder, env={
                "TERM": "xterm", "LESS": less, "LESSHISTFILE": str(history), **more})
        self.addCleanup(self.finish, self.child, master)

    def finish(self, child, master):
        self.child, self.master = child, master
        if self.child.poll() is None:
            self.child.kill()
        self.status()
        os.close(self.master)
        if self.child.stdin:
            self.child.stdin.close()

    def until(self, marker):
        end = time.monotonic() + 5  # Same deadline as a btest case.
        buf = bytearray()
        while marker not in buf:
            ready, _, _ = select.select([self.master], [], [], max(0, end - time.monotonic()))
            self.assertTrue(ready, (marker, buf[-300:]))
            buf.extend(os.read(self.master, 4096))
        return buf

    def status(self):
        """The exit status. On macOS a program ends only when its output is read."""
        end = time.monotonic() + 5
        while self.child.poll() is None:
            self.assertLess(time.monotonic(), end, "still running")
            if select.select([self.master], [], [], 0.01)[0]:
                os.read(self.master, 4096)
        return self.child.returncode

    def read_bytes(self):
        """What the program has read, cached data and holes included, or None where
        proc_pid_io(5) is missing."""
        stats = Path(f"/proc/{self.child.pid}/io")
        if not stats.exists():
            return None
        return int(dict(line.split(": ") for line in stats.read_text().splitlines())["rchar"])

    def test_search_visible_edges(self):
        self.launch(PAGES)
        self.until(b"pipe.in")
        os.write(self.master, b"/alpha\r")
        first = self.until(b"\x1b[6;2H")
        self.assertIn(b"\x1b[7ma\x1b[27m", first)
        os.write(self.master, b"?five\r")
        last = self.until(b"\x1b[6;2H")
        self.assertIn(b"\x1b[7mf\x1b[27m", last)
        self.assertIn(b"red fox", last)
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_less_defaults_without_dash(self):
        self.launch(pipe=True, less="FRX")
        self.child.stdin.write(b"\x1b[31mone\x1b[m\ntwo\n")
        self.child.stdin.close()
        output = self.until(b"two")
        self.assertIn(b"\x1b[31mone", output)
        self.assertEqual(self.status(), 0)

    def test_truncate_while_paging(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "log"
            path.write_bytes(b"before\n" * 32000)
            self.launch(path)
            self.until(b"before")
            path.write_bytes(b"")
            os.write(self.master, b"G")
            self.until(b"~")
            path.write_bytes(b"replacement\n")
            os.write(self.master, b"G")
            self.until(b"replacement")
            os.write(self.master, b"q")
            self.assertEqual(self.status(), 0)

    def test_truncate_while_typing(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "log"
            path.write_bytes(b"before\n" * 32000)
            self.launch(path)
            self.until(b"before")
            os.write(self.master, b"|$")
            self.until(b"\x1b[6;1H!")
            path.write_bytes(b"one\ntwo\n")
            os.write(self.master, f"wc -c > {root}/count\r".encode())
            self.until(b"done")
            self.assertLessEqual(int((Path(root) / "count").read_text()), 8)
            os.write(self.master, b"\r")
            self.quit()

    def test_log_goes_on_to_the_end(self):
        with tempfile.TemporaryDirectory() as root:
            log = Path(root) / "log"
            self.launch("-o", log, "-", PAGES, pipe=True)
            text = b"".join(b"line %d\n" % n for n in range(9))
            self.child.stdin.write(text)
            self.child.stdin.flush()
            self.until(b"line 4")
            os.write(self.master, b":n")
            self.until(b"Finishing logfile")
            self.child.stdin.write(b"the end\n")
            self.child.stdin.close()
            self.until(b"alpha")
            self.quit()
            self.assertEqual(log.read_bytes(), text + b"the end\n")

    def test_file_on_the_screen_stays_open(self):
        # `:e` with the pipe itself in front does not wait for the end of the pipe.
        with tempfile.TemporaryDirectory() as root:
            log = Path(root) / "log"
            self.launch("-o", log, "-", pipe=True)
            text = b"".join(b"line %d\n" % n for n in range(9))
            self.child.stdin.write(text)
            self.child.stdin.flush()
            self.until(b"line 4")
            os.write(self.master, b":e - pipe.in\r")
            self.until(b"(file 1 of 2)")
            self.child.stdin.write(b"the end\n")
            self.child.stdin.close()
            os.write(self.master, b"G")
            self.until(b"the end")
            self.quit()
            self.assertEqual(log.read_bytes(), text + b"the end\n")

    def test_preprocessor_without_output_before_a_pipe(self):
        with tempfile.TemporaryDirectory() as root:
            fifo = Path(root) / "fifo"
            os.mkfifo(fifo)
            self.launch("fifo", folder=root, LESSOPEN="|true %s")
            self.until(b"fifo is not a regular file (use -f to see it)")
            self.assertEqual(self.status(), 1)

    def test_preprocessor_that_is_slow(self):
        # Nobody has to wait for it, whether it is for the first file or for another.
        slow = "|case %s in *last) sleep 60;; esac"
        self.launch("last", LESSOPEN=slow)
        time.sleep(0.3)
        self.quit()
        for keys in (b":e last\r", b":e save.in last\r"):
            self.launch(PAGES, LESSOPEN=slow)
            self.until(b"pipe.in")
            os.write(self.master, keys)
            time.sleep(0.3)
            self.quit()
        self.launch("last", LESSOPEN=slow)
        time.sleep(0.3)
        self.child.terminate()
        self.assertEqual(self.status(), signal.SIGTERM)
        # What is typed meanwhile is for the text, behind the commands of +.
        self.launch("+G", PAGES, LESSOPEN="|sleep 1; cat %s")
        time.sleep(0.3)
        os.write(self.master, b"g/five\r")
        self.until(b"\x1b[7mf\x1b[27m")
        self.quit()

    def test_preprocessor_that_is_interrupted(self):
        # The interrupt ends the command alone, and the keys work after it.
        for form in ("|sleep 60; cat %s", "sleep 60; echo %s"):
            for key in (b"\x03", b"\x1c")[: 1 if form[0] == "|" else 2]:
                self.launch(PAGES, LESSOPEN=form)
                time.sleep(0.3)
                os.write(self.master, key)
                self.until(b"pipe.in")
                self.quit()

    def test_examine_leaves_a_pipe_whole(self):
        with tempfile.TemporaryDirectory() as root:
            fifo = Path(root) / "fifo"
            os.mkfifo(fifo)
            both = os.open(fifo, os.O_RDWR)
            self.addCleanup(os.close, both)
            os.write(both, b"from the fifo\n")
            for options, opener in ((["-f"], ""), ([], "|-cat %s")):
                self.launch(*options, PAGES, pipe=True, LESSOPEN=opener)
                self.child.stdin.write(b"from the pipe\n")
                self.child.stdin.close()
                self.until(b"pipe.in")
                os.write(self.master, b":e save.in - %s\r" % os.fsencode(fifo))
                self.until(b"save.in")
                os.write(self.master, b":n")
                self.until(b"from the pipe")
                os.write(self.master, b":n")
                self.until(b"from the fifo")
                self.quit()
                os.write(both, b"from the fifo\n")

    def test_backward_search_in_a_part(self):
        # ^S and 1 look at a part of the pattern, and a row that wraps is no end of a line.
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "wide"
            path.write_bytes(b"thr\n" + (b"." * 77 + b"thr") * 9 + b"\n")
            self.launch(path)
            self.until(b"thr")
            os.write(self.master, b"jjj?\x131(thr)$\r")
            self.until(b"\x1b[7mt\x1b[27m")
            self.quit()

    def test_names_in_commands(self):
        with tempfile.TemporaryDirectory() as root:
            for name in ("+x;touch y", "$(touch y)", "-a\ntouch y"):
                (Path(root) / name).write_text("text\n")
                self.launch("--", name, folder=root, EDITOR="wc -l")
                self.until(b"text")
                # wc sees the name of a file, and no option or command.
                os.write(self.master, b"!wc -c % > count; wc -c '%' >> count\r")
                self.until(b"done")
                os.write(self.master, b"\r#cat %f | wc -c >> count\r")
                self.until(b"done")
                counts = (Path(root) / "count").read_text().splitlines()
                self.assertEqual([line.split()[0] for line in counts if " 5 " in f" {line} "],
                                 ["5"] * 3, counts)
                os.write(self.master, b"\r")
                self.quit()
            self.assertFalse((Path(root) / "y").exists())

    def test_signal_during_a_command(self):
        self.launch(PAGES)
        self.until(b"pipe.in")
        os.write(self.master, b"!kill -TERM $PPID\r")
        self.assertEqual(self.status(), signal.SIGTERM)

    def test_mouse_is_off_while_stopped(self):
        self.launch("--mouse", PAGES)
        self.until(b"\x1b[?1000h")
        os.write(self.master, b"\x1a")
        self.until(b"\x1b[?1000l")
        self.assertTrue(os.WIFSTOPPED(os.waitpid(self.child.pid, os.WUNTRACED)[1]))
        self.child.send_signal(signal.SIGCONT)
        self.until(b"\x1b[?1000h")
        self.quit()

    def test_missing_before_file(self):
        result = subprocess.run([BINARY, "nosuch", PAGES], capture_output=True, env={})
        self.assertEqual(result.stdout, b"nosuch: No such file or directory\n" + PAGES.read_bytes())
        self.assertEqual((result.returncode, result.stderr), (0, b""))
        self.launch("nosuch", PAGES)
        output = self.until(b"Press RETURN to continue ")
        self.assertIn(b"nosuch: No such file or directory\r\n", output)
        os.write(self.master, b"\r")
        self.until(b"pipe.in")
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_directory_before_file(self):
        result = subprocess.run([BINARY, ".", PAGES], capture_output=True, env={})
        self.assertEqual(result.stdout, b". is a directory\n" + PAGES.read_bytes())
        self.assertEqual((result.returncode, result.stderr), (0, b""))

    def test_pipe_file_boundaries(self):
        self.launch(pipe=True)
        self.child.stdin.write(PAGES.read_bytes())
        self.child.stdin.close()
        self.until(b"alpha")
        os.write(self.master, b":p")
        self.until(b"No previous file  (press RETURN)")
        os.write(self.master, b"\r:n")
        self.until(b"No next file  (press RETURN)")
        os.write(self.master, b"\r ")
        self.until(b"red fox")
        os.write(self.master, b"g")
        self.until(b"alpha")
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def quit(self):
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_pipe_stays_for_a_return(self):
        # Standard input has ended by then, and can't be read again.
        self.launch("-", "nosuch", PAGES, pipe=True)
        self.child.stdin.write(b"from the pipe\n")
        self.child.stdin.close()
        self.until(b"from the pipe")
        os.write(self.master, b":n")
        self.assertIn(b"from the pipe", self.until(b"nosuch: No such file or directory  (press RETURN)"))
        os.write(self.master, b"\r")
        self.until(b"alpha")
        os.write(self.master, b":p")
        self.until(b"from the pipe")
        self.quit()

    def test_smaller_buffer_for_a_pipe(self):
        self.launch("-B", pipe=True)
        self.child.stdin.write(b"start\n" * 9)
        self.child.stdin.flush()
        self.until(b"start")
        os.write(self.master, b"-b1\r")
        self.until(b"Max buffer space per file: 1K")
        os.write(self.master, b"\r")
        for start in range(0, 6000, 600):
            lines = "".join(f"line {n}\n" for n in range(start, start + 600))
            self.child.stdin.write(lines.encode())
            self.child.stdin.flush()
            time.sleep(0.02)
        self.child.stdin.close()
        os.write(self.master, b"G")
        self.until(b"line 5999")
        self.quit()

    def test_help_leads_to_another_file(self):
        with tempfile.TemporaryDirectory() as root:
            src, other, tags = (Path(root) / name for name in ("src.c", "other", "tags"))
            src.write_bytes(b"int p;\n" + b"body\n" * 9)
            other.write_bytes(b"other text\n" * 9)
            tags.write_text(f"p\t{src}\t1\n")
            # From the second file, a list with one file takes the place of both.
            self.launch("-T", tags, PAGES, other)
            self.until(b"pipe.in")
            os.write(self.master, b":n")
            self.until(b"other text")
            for keys, seen in [(b":tp\r", b"int p;"), (b":e" + os.fsencode(other) + b"\r", b"other text"),
                               (b":p", b"other text"), (b":x", b"int p;"), (b":n", b"other text")]:
                os.write(self.master, b"h")
                self.until(b"HELP")
                os.write(self.master, keys)
                self.until(seen)
            self.quit()

    def test_names_send_no_commands(self):
        with tempfile.TemporaryDirectory() as root:
            for name in (b"a\x1b]0;x\x07", b"b\xc2\x9b2J"):
                os.mkdir(os.fsencode(root) + b"/" + name)
            self.launch(os.fsencode(root) + b"/a\x1b]0;x\x07", os.fsencode(root) + b"/b\xc2\x9b2J",
                        b"-\x1b[2J", PAGES)
            output = self.until(b"Press RETURN to continue ")
            self.assertIn(b"/aESC]0;x^G is a directory\r\n", output)
            self.assertIn(b"/b<U+009B>2J is a directory\r\n", output)
            self.assertNotIn(b"\x1b", output)
            os.write(self.master, b"\r")
            self.until(b"pipe.in")
            self.quit()

    def test_counted_G(self):
        self.launch(PAGES)
        self.until(b"pipe.in")
        os.write(self.master, b"10G")
        page = self.until(b"\x1b[6;2H")
        self.assertIn(b"red bird", page)
        self.assertIn(b"fourteen", page)
        os.write(self.master, b"G")
        self.until(b"(END)")
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_sparse_end_and_hangup(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "sparse"
            tail = b"\nlast page\nend marker\n"
            with path.open("wb") as f:
                f.write(b"start\n" * 6)
                f.seek((1 << 30) - len(tail))
                f.write(tail)
            self.launch("-f", path)
            self.until(b"start")
            os.write(self.master, b"G")
            self.until(b"end marker")
            if (count := self.read_bytes()) is not None:
                self.assertGreaterEqual(count, len(tail))
                self.assertLess(count, 1 << 20)  # head + tail, including runtime I/O
            self.assertNotEqual(termios.tcgetattr(self.master), self.saved)
            self.child.send_signal(signal.SIGHUP)
            self.assertEqual(self.status(), -signal.SIGHUP)
            self.assertEqual(termios.tcgetattr(self.master), self.saved)

    def test_numbered_tail(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "log"
            with path.open("wb") as f:
                f.seek(8 << 20)
                f.write(b"\nfirst\nsecond\nthird\nfourth\nlast\n")
            self.launch("-fNS", "+G", path)
            # Every line before the page is counted, so the last one is the sixth.
            self.assertIn(b"6\x1b[m last", self.until(b"last"))
            if (count := self.read_bytes()) is not None:
                self.assertLess(count, 9 << 20)  # That takes reading the file, once.
            os.write(self.master, b"q")
            self.assertEqual(self.status(), 0)

    def test_follow_name_replaced(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "active"
            replacement = Path(root) / "replacement"
            path.write_bytes(b"first\n")
            replacement.write_bytes(b"other\n")
            self.launch("--follow-name", "+F", path)
            self.until(b"Waiting")
            # Equal lengths force detection by identity, without another write.
            replacement.replace(path)
            self.until(b"other")
            os.write(self.master, b"\x18q")
            self.assertEqual(self.status(), 0)

    def test_follow_name_stopped_before_the_replacement(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "active"
            replacement = Path(root) / "replacement"
            path.write_bytes(b"first\n")
            replacement.write_bytes(b"other\n")
            slow = "|grep -q other active && sleep 1 && cat %s"
            self.launch("--follow-name", "+F", "active", folder=root, LESSOPEN=slow)
            self.until(b"Waiting")
            replacement.replace(path)
            time.sleep(0.5)
            os.write(self.master, b"\x18")
            time.sleep(1.2)
            os.write(self.master, b"=")
            self.assertNotIn(b"other", self.until(b"active lines 1-1"))
            self.quit()

    def test_follow_search_after_replacement(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "active"
            replacement = Path(root) / "replacement"
            path.write_bytes(b"first\n" * 200)
            replacement.write_bytes(b"other\nready\n")
            self.launch("--follow-name", path)
            self.until(b"first")
            os.write(self.master, b"/ready\r\r\x1bF")
            self.until(b"Waiting")
            replacement.replace(path)
            # A match in the new file ends the waiting.
            self.until(b"(END)")
            self.quit()

    def test_saved_marks(self):
        with tempfile.TemporaryDirectory() as root:
            text = Path(root) / "text"
            text.write_text("".join(f"line {n}\n" for n in range(1, 40)))
            history = Path(root) / "history"
            for option, keys, seen in [
                ("--save-marks", b"20gma", b":"),
                ("--save-marks", b"'a", b"line 24"),
            ]:
                self.launch(option, text, history=history)
                self.until(b"text")
                os.write(self.master, keys)
                self.until(seen)
                self.quit()
            self.assertEqual(history.stat().st_mode & 0o777, 0o600)

    def test_option_bytes(self):
        with tempfile.TemporaryDirectory() as root:
            path = os.fsencode(root) + b"/log\xff"
            if sys.platform == "darwin":
                self.skipTest("macOS has no file names outside UTF-8")
            with open(path, "wb") as stream:
                stream.write(b"before\nhit\xfe\nthree\nfour\nfive\nsix\nseven\n")
            self.launch(b"-p\xfe", b"-Ps%f \xfd", path)
            frame = self.until(b"log<FF> <FD>")
            self.assertIn(b"hit\x1b[7m<FE>\x1b[27m", frame)
            self.assertNotIn(b"before", frame)
            os.write(self.master, b"q")
            self.assertEqual(self.status(), 0)

    def test_tag_declaration(self):
        with tempfile.TemporaryDirectory() as root:
            src = Path(root) / "src.c"
            src.write_bytes(b"int p;\nwrong\nint *p;\n" + b"body\n" * 6)
            tags = Path(root) / "tags"
            tags.write_text(f'p\t{src}\t/^int *p;$/;"\tv\n')
            self.launch("-T", tags, "-tp")
            frame = self.until(b"src.c")
            self.assertIn(b"int *p;", frame)
            self.assertNotIn(b"wrong", frame)
            os.write(self.master, b"q")
            self.assertEqual(self.status(), 0)

    def test_failed_examine(self):
        self.launch(PAGES)
        self.until(b"pipe.in")
        os.write(self.master, b"10g")
        self.until(b"fourteen")
        os.write(self.master, b":enosuch\r")
        self.until(b"nosuch: No such file or directory  (press RETURN)")
        os.write(self.master, b"\rj")
        self.until(b"fifteen")
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_unknown_tag(self):
        self.launch("-T", PAGES, PAGES)
        self.until(b"pipe.in")
        os.write(self.master, b":tnosuch\r")
        self.until(b"No such tag in tags file  (press RETURN)")
        os.write(self.master, b"\rj")
        self.until(b"red fox")
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_search_past_missing(self):
        with tempfile.TemporaryDirectory() as root:
            last = Path(root) / "last"
            last.write_bytes(b"bar\nmatched here\n")
            self.launch("--search-options=E", PAGES, "missing", last)
            self.until(b"pipe.in")
            os.write(self.master, b"/bar\r")
            self.until(b"missing: No such file or directory  (press RETURN)")
            os.write(self.master, b"\r")
            self.until(b"matched here")
            os.write(self.master, b"q")
            self.assertEqual(self.status(), 0)

    def test_less_prompt_spaces(self):
        self.launch(PAGES, less="-PsFile %f$ -N")
        frame = self.until(b"File " + os.fsencode(PAGES))
        self.assertIn(b"1\x1b[m alpha", frame)
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_typed_search_modifier(self):
        with tempfile.TemporaryDirectory() as root:
            last = Path(root) / "last"
            last.write_bytes(b"bar\nsecond file\n")
            self.launch(PAGES, last)
            self.until(b"pipe.in")
            os.write(self.master, b"/\x05bar\r")
            frame = self.until(b"second file")
            self.assertIn(b"EOF-ignore /bar", frame)
            os.write(self.master, b"q")
            self.assertEqual(self.status(), 0)

    def test_search_modifier_prompt(self):
        self.launch("--search-options=E", PAGES)
        self.until(b"pipe.in")
        os.write(self.master, b"?")
        self.until(b"EOF-ignore ?")
        os.write(self.master, b"\x05five\r")
        frame = self.until(b"\x1b[6;2H")
        self.assertIn(b"\x1b[K?five", frame)
        self.assertIn(b"\x1b[7mf\x1b[27m", frame)
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_plain_headers(self):
        self.launch("--header=1,2", PAGES)
        frame = self.until(b"pipe.in")
        self.assertIn(b"alpha", frame)
        self.assertIn(b"THREE", frame)
        self.assertNotIn(b"\x1b[7m", frame.split(b"\x1b[6;1H")[0])
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_empty_follow(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "log"
            path.touch()
            self.launch("+F", path)
            self.until(b"Waiting")
            path.write_bytes(b"appended\n")
            self.until(b"appended")
            os.write(self.master, b"\x18q")
            self.assertEqual(self.status(), 0)

    def test_late_arrow_key(self):
        # The wait for the rest of a key starts at its Escape, not at launch.
        self.launch(PAGES)
        self.until(b"pipe.in")
        time.sleep(0.2)
        os.write(self.master, b"\x1bOB")
        self.until(b"red fox")
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_short_pipe_ends_late(self):
        # The page of a short pipe counts as the first until the pipe ends.
        self.launch("-Ps?nfirst:later.", pipe=True)
        self.child.stdin.write(b"one\ntwo\n")
        self.child.stdin.flush()
        self.until(b"first")
        self.child.stdin.close()
        self.assertIn(b"\x1b[4;1Hone", self.until(b"two"))
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def test_open_pipe(self):
        self.launch(pipe=True)
        write = self.child.stdin.write
        write(b"one\n\xfftwo\nthree\nfour\nfive\nsix\n")
        self.child.stdin.flush()
        self.until(b"<FF>\x1b[27mtwo")
        write(b"seven\neight\nnine\nten\neleven\n")
        self.child.stdin.flush()
        os.write(self.master, b" ")
        self.until(b"ten")
        os.write(self.master, b"g")
        self.until(b"<FF>\x1b[27mtwo")
        os.write(self.master, b"q")
        self.assertEqual(self.status(), 0)

    def resize(self, rows):
        if termios.tcgetwinsize(self.master)[0] != rows:
            termios.tcsetwinsize(self.master, (rows, 80))
            self.screen = Screen(rows)

    def send(self, *lines):
        self.child.stdin.write(b"".join(line + b"\n" for line in lines))
        self.child.stdin.flush()

    def shows(self, ready):
        """Read until the screen is as `ready` wants it."""
        end = time.monotonic() + 5
        while not ready(self.screen.rows):
            left = max(0, end - time.monotonic())
            self.assertTrue(select.select([self.master], [], [], left)[0], self.screen.rows)
            self.screen.feed(os.read(self.master, 4096))

    def stays(self):
        """The same text is on the screen when the pipe has sent more."""
        before = self.screen.rows[:-1]
        self.send(*(b"more %d" % n for n in range(20)))
        end = time.monotonic() + 0.3
        while (left := end - time.monotonic()) > 0:
            if select.select([self.master], [], [], left)[0]:
                self.screen.feed(os.read(self.master, 4096))
        self.assertEqual(self.screen.rows[:-1], before)

    def test_waits_for_a_pipe(self):
        # The original waits for the end of the pipe in most of these.
        def lines(first, last):
            return [b"line %d" % n for n in range(first, last + 1)]

        def top(text):
            return lambda rows: rows[0] == text and rows[-1] == b":"

        def bottom(text):
            return lambda rows: rows[-2] == text

        def asks(rows):
            return rows[-1].startswith(b"Waiting for data")

        def full(count):
            return lambda rows: not {b"", b"~"} & set(rows[:count])

        late = lines(21, 30) + [b"hit 31"] + lines(32, 60)
        for args, setup, keys, first in [
            # What waits, and the line that is at the top when the text has come.
            ([], b"", b"/hit\r", b"hit 31"),
            ([], b"", b"3/hit|0$\r", b"line 30"),
            ([], b"/9$\r", b"4n", b"line 49"),
            ([], b"", b"/\x17hit\r", b"hit 31"),
            (["-a"], b"", b"/hit\r", b"hit 31"),
            (["--jump-target=-1"], b"/line 10\r", b"n", None),
            ([], b"", b"40g", b"line 40"),
            ([], b"", b"235P", b"hit 31"),
            ([], b"20g", b"5j", b"line 25"),
        ]:
            with self.subTest(args=args, keys=keys):
                self.launch(*args, pipe=True)
                self.resize(11)
                self.send(*lines(1, 20))
                self.shows(full(10))
                os.write(self.master, setup)
                if args[:1] == ["--jump-target=-1"]:
                    self.shows(bottom(b"line 10"))
                # A new size before the wait and during it, and a key that is typed ahead.
                self.resize(8)
                os.write(self.master, keys)
                self.shows(asks)
                self.resize(5)
                self.shows(asks)
                if keys == b"40g":
                    os.write(self.master, b"\x1a")
                    self.assertTrue(os.WIFSTOPPED(os.waitpid(self.child.pid, os.WUNTRACED)[1]))
                    self.child.send_signal(signal.SIGCONT)
                self.resize(9)
                self.shows(asks)
                if first is None:
                    self.send(b"line 21", b"line 10", b"line 23")
                    self.shows(bottom(b"line 10"))
                else:
                    os.write(self.master, b"" if keys == b"5j" else b"kj")
                    self.send(*late)
                    self.shows(top(first))
                    # Nothing moves the screen after that, whatever its size is.
                    self.resize(12)
                    self.shows(lambda rows: top(first)(rows) and full(11)(rows))
                self.stays()
                self.quit()

        # A percentage is a part of the whole text.
        self.launch(pipe=True)
        self.resize(11)
        self.send(*lines(1, 20))
        self.shows(full(10))
        os.write(self.master, b"50p")
        self.shows(asks)
        self.resize(6)
        self.shows(asks)
        self.send(*lines(21, 60))
        self.child.stdin.close()
        self.shows(top(b"line 31"))
        self.quit()

        # The end moves with the text and the size until a key comes, and only ^X ends F.
        for keys, key, last in (
            (b"G", b"k", b"line 29"),
            (b"F", b"\x18", b"line 30"),
            (b"/hit\x15\x7f\x1bF", b"\x18", b"line 30"),
        ):
            with self.subTest(keys=keys):
                self.launch(pipe=True)
                self.resize(11)
                self.send(*lines(1, 20))
                self.shows(full(10))
                os.write(self.master, keys)
                self.shows(bottom(b"line 20"))
                self.resize(6)
                self.shows(bottom(b"line 20"))
                self.resize(9)
                self.shows(bottom(b"line 20"))
                self.send(*lines(21, 30))
                self.shows(bottom(b"line 30"))
                os.write(self.master, key)
                self.shows(lambda rows: rows[-2:] == [last, b":"])
                self.stays()
                self.quit()

        # A line that was gone to stays where it is, whether its screen was full or not.
        for rows, keys in ((11, b"2g"), (6, b"2gj")):
            self.launch(pipe=True)
            self.resize(11)
            self.send(*lines(1, 8))
            self.shows(lambda rows: rows[7] == b"line 8")
            os.write(self.master, keys[:2])
            self.shows(top(b"line 2"))
            self.resize(rows)
            os.write(self.master, keys[2:])
            self.shows(top(b"line %d" % len(keys)))
            self.send(*lines(9, 12))
            self.shows(lambda rows: rows[min(len(rows) - 2, 9)] != b"~")
            self.shows(top(b"line %d" % len(keys)))
            self.stays()
            self.quit()

        # What the first screen needs, and a key and an interrupt before that.
        for args in ["+/hit"], ["+31"], ["+31g"]:
            self.launch(*args, pipe=True)
            self.resize(11)
            self.send(*lines(1, 20))
            time.sleep(0.2)
            self.resize(9)
            os.write(self.master, b"j")
            self.send(*late)
            self.shows(top(b"line 32"))
            self.stays()
            self.quit()
            self.launch(*args, pipe=True)
            self.resize(11)
            self.send(*lines(1, 20))
            time.sleep(0.2)
            os.write(self.master, b"\x03")
            self.shows(top(b"line 1"))
            self.send(*late)
            self.stays()
            self.quit()

    def test_a_growing_line_is_one_line(self):
        self.launch(pipe=True)
        self.child.stdin.write(b"one\nhit")
        self.child.stdin.flush()
        self.shows(lambda rows: b"hit" in rows)
        os.write(self.master, b"/hit\rn")
        self.shows(lambda rows: rows[-1].startswith(b"Waiting"))
        self.send(b" hit", b"two hit", b"three", b"four", b"five", b"six")
        self.shows(lambda rows: rows[0] == b"two hit")
        self.quit()

    def test_the_last_line_grows_into_a_match(self):
        for args, setup, keys in ([], b"/hit\r", b"\x1bF"), (["-a"], b"", b"/hit\r"):
            with self.subTest(keys=keys):
                self.launch(*args, pipe=True)
                self.child.stdin.write(b"hit\nprefix: " if setup else b"one\nprefix: ")
                self.child.stdin.flush()
                self.shows(lambda rows: b"prefix:" in rows[1])
                os.write(self.master, setup + keys)
                self.shows(lambda rows: rows[-1].startswith(b"Waiting"))
                self.send(b"hit")
                self.shows(lambda rows: b"prefix: hit" in rows and rows[-1] == b":")
                self.quit()

    def test_a_key_on_a_pipe_that_never_pauses(self):
        self.launch(pipe=True)
        writer = subprocess.Popen(
            ["sh", "-c", "i=0; while :; do i=$((i+1)); echo line $i; done"],
            stdout=self.child.stdin, stderr=subprocess.DEVNULL)
        self.addCleanup(writer.wait)
        self.addCleanup(writer.kill)
        self.shows(lambda rows: rows[4] == b"line 5" and rows[-1] == b":")
        os.write(self.master, b"G")
        self.shows(lambda rows: rows[0] != b"line 1")
        # The screen follows the end until the key, and stays after it.
        os.write(self.master, b"k")
        end = time.monotonic() + 5
        while select.select([self.master], [], [], 0.5)[0]:
            self.screen.feed(os.read(self.master, 65536))
            self.assertLess(time.monotonic(), end, self.screen.rows)
        os.write(self.master, b"Gkq")
        self.assertEqual(self.status(), 0)

    def test_commands_behind_plus_take_the_end_that_is_there(self):
        self.launch("+Gk", pipe=True)
        self.send(*(b"line %d" % n for n in range(1, 61)))
        self.shows(lambda rows: rows[-2:] == [b"line 59", b":"])
        self.quit()

    def test_keys_while_a_pattern_is_typed(self):
        with tempfile.TemporaryDirectory() as root:
            keys = Path(root) / "keys"
            keys.write_text("zz forw-search ERROR|WARN\\n\nyy forw-search END\\nj\n")
            self.launch("--incsearch", pipe=True, LESSKEYIN=str(keys))
            self.send(*(b"WARN %d" % n if n > 9 else b"%d" % n for n in range(40)))
            self.shows(lambda rows: rows[4] == b"4")
            # A binding goes on where no line has its first letter yet.
            os.write(self.master, b"zz")
            self.shows(lambda rows: rows[0] == b"WARN 10" and rows[-1] == b":")
            # So does someone who types, and a new size leaves the pattern as it is.
            os.write(self.master, b"/z\x7fN 25")
            self.shows(lambda rows: rows[0] == b"WARN 25")
            os.write(self.master, b"q")
            self.resize(8)
            self.shows(lambda rows: rows[-1] == b"/N 25q")
            self.send(b"WARN 25q", b"after")
            self.shows(lambda rows: rows[0] == b"WARN 25q")
            os.write(self.master, b"\r")
            self.shows(lambda rows: rows[-1] == b":")
            # The rest of a binding does not keep q from leaving.
            os.write(self.master, b"yy")
            self.shows(lambda rows: rows[-1].startswith(b"Waiting"))
            self.quit()


if __name__ == "__main__":
    unittest.main()
