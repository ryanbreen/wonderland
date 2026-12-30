"""Run with the path to the built ncdu binary, as a user who is not root.

What the suite cannot hold: standard output that is a file while the program has a terminal,
signals, files that nobody may read, an export over the one that it is made from, and what others
do to a folder while the list shows it.
"""
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import signal
import subprocess
import sys
import tempfile
import termios
import time
import unittest

BINARY = Path(sys.argv.pop(1)).resolve()
OLD = b'[1,2,{"progname":"ncdu"},\n[{"name":"/srv"},\n{"name":"a","asize":5}]]'


class Case(unittest.TestCase):
    def setUp(self):
        place = tempfile.TemporaryDirectory()
        self.addCleanup(place.cleanup)
        self.place = Path(place.name).resolve()
        self.master, self.slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, self.slave)
        termios.tcsetwinsize(self.slave, (24, 80))

    def launch(self, *args, **more):
        def session():
            os.setsid()
            fcntl.ioctl(self.slave, termios.TIOCSCTTY, 0)

        tty = {name: self.slave for name in ("stdin", "stdout", "stderr")}
        child = subprocess.Popen(
            [BINARY, "--ignore-config", *args], cwd=self.place, preexec_fn=session,
            env={"TERM": "xterm", "LC_ALL": "C.UTF-8"}, **(tty | more))
        self.addCleanup(self.finish, child)
        return child

    def finish(self, child):
        if child.poll() is None:
            child.kill()
            self.status(child)

    def until(self, words):
        end = time.monotonic() + 10
        seen = b""
        while words not in seen:
            ready = select.select([self.master], [], [], max(0, end - time.monotonic()))[0]
            self.assertTrue(ready, (words, seen[-300:]))
            seen += os.read(self.master, 4096)
        return seen

    def status(self, child):
        """The exit status. On macOS a program ends only when its output is read."""
        end = time.monotonic() + 10
        while child.poll() is None:
            self.assertLess(time.monotonic(), end, "still running")
            if select.select([self.master], [], [], 0.01)[0]:
                os.read(self.master, 4096)
        return child.returncode

    def run_whole(self, *args):
        return self.status(self.launch(*args))


class Export(Case):
    def slow_import(self):
        """An import that does not end. Returns the file to feed it with, and what was there."""
        os.mkfifo(self.place / "pipe")
        (self.place / "out").write_bytes(b"what was there")
        child = self.launch("-2", "-f", "pipe", "-o", "out")
        pipe = open(self.place / "pipe", "wb", buffering=0)
        self.addCleanup(pipe.close)
        pipe.write(b'[1,2,{},\n[{"name":"/srv"}')
        self.until(b"abort")
        return child, pipe

    def is_as_before(self):
        self.assertEqual((self.place / "out").read_bytes(), b"what was there")
        self.assertEqual(sorted(os.listdir(self.place)), ["out", "pipe"])

    def test_over_its_input(self):
        file = self.place / "x.json"
        file.write_bytes(OLD)
        file.chmod(0o640)
        self.assertEqual(self.run_whole("-f", "x.json", "-o", "x.json"), 0)
        self.assertEqual(json.loads(file.read_bytes())[3], json.loads(OLD)[3])
        self.assertEqual(file.stat().st_mode & 0o7777, 0o640)
        self.assertEqual(os.listdir(self.place), ["x.json"])

    def test_through_a_link(self):
        (self.place / "folder").mkdir()
        (self.place / "x.json").write_bytes(OLD)
        os.symlink("folder/new", self.place / "link")
        self.assertEqual(self.run_whole("-f", "x.json", "-o", "link"), 0)
        self.assertTrue((self.place / "link").is_symlink())
        self.assertEqual(json.loads((self.place / "folder/new").read_bytes())[3], json.loads(OLD)[3])

    def test_canceled(self):
        child, pipe = self.slow_import()
        os.write(self.master, b"q")
        # Keys are looked for as items come.
        time.sleep(0.2)
        pipe.write(b',{"name":"b"}' * 100)
        self.assertEqual(self.status(child), 1)
        self.is_as_before()

    def test_interrupted(self):
        child, pipe = self.slow_import()
        child.send_signal(signal.SIGINT)
        time.sleep(0.2)
        try:
            pipe.write(b',{"name":"b"}' * 100)
        except BrokenPipeError:
            pass
        self.assertNotEqual(self.status(child), 0)
        self.is_as_before()

    def test_killed_with_no_window(self):
        os.mkfifo(self.place / "pipe")
        (self.place / "out").write_bytes(b"what was there")
        child = self.launch("-0", "-f", "pipe", "-o", "out")
        pipe = open(self.place / "pipe", "wb", buffering=0)
        self.addCleanup(pipe.close)
        end = time.monotonic() + 10
        while len(os.listdir(self.place)) < 3:
            self.assertLess(time.monotonic(), end, "no new file")
            time.sleep(0.01)
        child.terminate()
        self.assertNotEqual(self.status(child), 0)
        self.is_as_before()

    def test_target_that_nobody_may_write(self):
        (self.place / "x.json").write_bytes(OLD)
        target = self.place / "out"
        target.write_bytes(b"old")
        target.chmod(0o400)
        self.assertEqual(self.run_whole("-f", "x.json", "-o", "out"), 1)
        self.assertEqual(target.read_bytes(), b"old")

    def test_folder_that_nobody_may_read(self):
        (self.place / "scan/closed/below").mkdir(parents=True)
        (self.place / "scan/file").write_bytes(b"1")
        (self.place / "scan/closed").chmod(0)
        self.addCleanup((self.place / "scan/closed").chmod, 0o700)
        with open(self.place / "said", "wb") as said:
            self.assertEqual(self.status(self.launch("-0", "-o", "out", "scan", stderr=said)), 1)
        self.assertEqual((self.place / "said").read_text(), "1 item could not be read. The export marks it.\n")
        top = json.loads((self.place / "out").read_bytes())[3]
        closed = [item[0] for item in top[1:] if isinstance(item, list)]
        self.assertEqual([item.get("read_error") for item in closed], [True])

    def test_own_file_is_not_listed(self):
        (self.place / "file").write_bytes(b"1")
        self.assertEqual(self.run_whole("-0", "-o", "out", "."), 0)
        top = json.loads((self.place / "out").read_bytes())[3]
        self.assertEqual([item["name"] for item in top[1:]], ["file"])

    def test_window_beside_the_export(self):
        (self.place / "scan").mkdir()
        (self.place / "scan/file").write_bytes(b"1")
        with open(self.place / "out", "wb") as out:
            child = self.launch("-2", "-o", "-", "scan", stdout=out)
            self.until(b"Scanning...")
            self.assertEqual(self.status(child), 0)
        top = json.loads((self.place / "out").read_bytes())[3]
        self.assertEqual([item["name"] for item in top[1:]], ["file"])

    def test_straight_to_a_pipe(self):
        (self.place / "x.json").write_bytes(OLD)
        os.mkfifo(self.place / "pipe")
        child = self.launch("-0", "-f", "x.json", "-o", "pipe")
        got = (self.place / "pipe").read_bytes()
        self.assertEqual(self.status(child), 0)
        self.assertEqual(json.loads(got)[3], json.loads(OLD)[3])


class List(Case):
    def press(self, keys):
        os.write(self.master, keys)

    def scan(self):
        """The list of a folder with a file and a folder."""
        (self.place / "scan/folder").mkdir(parents=True)
        (self.place / "scan/file").write_bytes(b"1" * 100_000)
        child = self.launch("--no-confirm-delete", "scan")
        self.until(b"Items: 2")
        return child

    def test_another_folder_at_the_path(self):
        child = self.scan()
        os.rename(self.place / "scan", self.place / "moved")
        (self.place / "scan").mkdir()
        (self.place / "scan/file").write_bytes(b"other")
        self.press(b"d")
        self.until(b"it is another folder now")
        self.press(b"\r")
        self.until(b"!")
        self.press(b"q")
        self.assertEqual(self.status(child), 0)
        self.assertEqual((self.place / "scan/file").read_bytes(), b"other")
        self.assertTrue((self.place / "moved/file").exists())

    def test_second_name_after_the_scan(self):
        self.scan()
        os.link(self.place / "scan/file", self.place / "scan/folder/second")
        self.press(b"jlr")
        self.until(b"second")
        # The file knows of it, although only the folder was read again.
        self.press(b"hji")
        self.until(b"Links")
        self.press(b"2")
        self.until(b"folder/second")


if __name__ == "__main__":
    unittest.main()
