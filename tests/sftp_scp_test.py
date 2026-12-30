#!/usr/bin/env python3
"""What a recorded case cannot hold of sftp, scp, and ssh-copy-id -s: copies with a server, and what a bad server does.

Run with a word behind it, this file is that bad server.
"""
import os
from pathlib import Path
import platform
import pty
import select
import shlex
import signal
import struct
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
# Linux has one kind of program, which is static.
STATIC = f"{platform.machine()}-unknown-linux-musl" if sys.platform == "linux" else ""
TARGET = ["--target", STATIC, "--config", ROOT / ".cargo/static.toml"] if STATIC else []
binary = ROOT / "userland/target" / STATIC / "debug"
SERVER = binary / "sftp-server"
# Cargo starts programs with this command where it is set: some Macs run them in a machine of their own.
RUNNER = shlex.split(os.environ.get("CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER", "")) if sys.platform == "darwin" else []


def setUpModule():
    if "SFTP_TESTS_BUILT" in os.environ:
        return
    programs = [word for name in ("sftp", "scp", "sftp-server", "ssh-keygen", "ssh-copy-id") for word in ("-p", name)]
    subprocess.run(
        ["cargo", "build", "--manifest-path", ROOT / "userland/Cargo.toml", "--locked",
         "--quiet", "--target-dir", ROOT / "userland/target", *TARGET, *programs],
        check=True, timeout=600)


class InRunner(unittest.TestCase):
    """These tests start programs of ours from others, so the tests go to the runner with them."""

    def test_all(self):
        done = subprocess.run([*RUNNER, "python3", __file__], env={**os.environ, "SFTP_TESTS_BUILT": "1"})
        self.assertEqual(done.returncode, 0)


def load_tests(loader, tests, pattern):
    return loader.loadTestsFromTestCase(InRunner if RUNNER else Copies)


class Paste(bytes):
    """Keys that come from a paste."""


class Bad:
    """A server of SFTP version 3 that answers as well as it has to, and in one way as `kind` says."""

    def __init__(self, kind):
        self.kind = kind
        self.ends = False

    def take(self, size):
        data = sys.stdin.buffer.read(size)
        if len(data) < size:
            sys.exit()
        return data

    def say(self, kind, number, rest):
        body = struct.pack(">BI", kind, number) + rest
        sys.stdout.buffer.write(struct.pack(">I", len(body)) + body)
        sys.stdout.buffer.flush()

    def serve(self):
        text = lambda data: struct.pack(">I", len(data)) + data
        status = lambda code, note=b"": struct.pack(">I", code) + text(note) + text(b"")
        name = lambda one, mode: text(one) + text(one) + struct.pack(">II", 4, mode)
        while True:
            body = self.take(struct.unpack(">I", self.take(4))[0])
            kind, number = struct.unpack(">BI", body[:5])
            first = lambda at: body[at + 4:at + 4 + struct.unpack(">I", body[at:at + 4])[0]]
            if kind == 1:
                self.say(2, 3, text(b"expand-path@openssh.com") + text(b"1"))
            elif kind == 16:
                self.say(104, number, struct.pack(">I", 1) + name(b"/", 0o40755))
            elif kind in (7, 17) and self.kind == "acks":
                self.say(101, number, status(2))
            elif kind in (7, 8, 17):
                folder = self.kind == "names" or first(5).endswith(b"/.")
                self.say(105, number, struct.pack(">II", 4, 0o40755 if folder else 0o100644))
            elif kind == 200 and first(5) == b"expand-path@openssh.com":
                # The home folder of everybody is where a file of the user could be.
                known = first(5 + 4 + 23) == b"~bob"
                home = b"" if self.kind == "empty" else b"/x/.*rc" if known else b"/x/.bashrc"
                self.say(104, number, struct.pack(">I", 1) + name(home, 0))
            elif kind in (3, 11):
                self.say(102, number, text(b"h"))
            elif kind == 5:
                at = struct.unpack(">Q", body[10:18])[0]
                self.say(*((101, number, status(1)) if at else (103, number, text(b"data\n"))))
            elif kind == 6 and self.kind == "acks":
                self.say(101, number, status(0, b"x" * 4096))
            elif kind == 12 and self.kind == "names":
                self.say(104, number, struct.pack(">I", 100) + name(b"n" * 200, 0o100644) * 100)
            elif kind == 12:
                self.say(101, number, status(1))
            else:
                self.say(101, number, status(0))


class Between:
    """sftp-server, but for the requests that it refuses or answers in its own way, as `kind` says."""

    def __init__(self, kind, *words):
        self.kind = kind
        self.words = words
        self.seen = 0
        self.later = []

    def message(self, stream):
        head = stream.read(4)
        return stream.read(struct.unpack(">I", head)[0]) if len(head) == 4 else sys.exit()

    def answer(self, body, pass_on):
        kind, number = struct.unpack(">BI", body[:5])
        if (self.kind, kind, self.seen) == ("add-hold", 8, 0):
            self.seen = 1
            # Once the write is here, the other side waits for this answer.
            self.later.append(self.message(sys.stdin.buffer))
            with open("log", "a") as log:
                log.write("more\n")
            Path("held").touch()
            while not Path("go").exists():
                time.sleep(0.01)
        refused = struct.pack(">BIIII", 101, number, 4, 0, 0)
        if self.kind == "read-end" and kind == 5 and self.seen >= 2:
            return struct.pack(">BIIII", 101, number, 1, 0, 0)
        what, _, how = self.kind.partition("-")
        if kind == {"read": 5, "write": 6}.get(what):
            self.seen += 1
            if self.seen >= 3 and how == "gone":
                sys.exit()
            if self.seen == 3 or (self.seen > 3 and how == "rest"):
                return refused
        if what == "device" and kind in (8, 10):
            return refused
        # The question for the length of a file comes late, and another program was faster.
        if (self.kind, kind, self.seen) == ("add-slow", 8, 0):
            self.seen = 1
            time.sleep(0.3)
            with open("log", "a") as log:
                log.write("more\n")
        # The second write does not work, and nor does what follows it. Another program is faster than the end.
        if self.kind == "add-refused" and kind == 6:
            self.seen += 1
            if self.seen == 2:
                with open("there/old", "a") as log:
                    log.write("more\n")
            if self.seen > 1:
                return refused
        # The file gets another name, and one that is done takes its place.
        if self.kind == "write-moved" and kind == 4:
            os.rename("there/old", "there/moved")
            os.rename("done", "there/old")
        # What asks for a new size of an open file, or of a name.
        if kind in (9, 10):
            at = 9 + struct.unpack(">I", body[5:9])[0]
            if struct.unpack(">I", body[at:at + 4])[0] & 1:
                Path("cut").touch()
        # A log begins anew right after the server measured it.
        if self.kind == "anew" and kind == 8 and not self.seen:
            self.seen = 1
            answer = pass_on(body)
            Path("log").write_text("")
            return answer
        answer = pass_on(body)
        # After so many requests of one kind, another program is at work, as the file `then` says.
        if what == "then" and kind == int(how.partition("-")[0]):
            self.seen += 1
            if self.seen == int(how.partition("-")[2]):
                for line in Path("then").read_text().splitlines():
                    one, two = line.split()
                    if one == ">>":
                        with open(two, "a") as file:
                            file.write("more\n")
                    else:
                        os.rename(one, two)
        # A log gets longer once it is open, before it is compared, and begins anew while it is copied.
        if self.kind == "anew-longer" and kind in (3, 6):
            os.truncate("new", (4 if kind == 3 else 2) << 20)
        # How much of a file goes each way.
        if self.kind == "count" and (kind == 6 or answer[0] == 103):
            at = 17 + struct.unpack(">I", body[5:9])[0]
            size = struct.unpack(">I", body[at:at + 4] if kind == 6 else answer[5:9])[0]
            with open("sent", "a") as sent:
                sent.write(f"{size}\n")
        self.seen += what == "page" and kind == 8
        # What is in such a file changes once the copy is about to go on.
        if self.kind == "page-less" and kind == 8 and self.seen == 2:
            Path("there/page").write_text("less\n")
        if self.kind == "add-key" and kind == 6:
            with open("there/keys", "a") as keys:
                keys.write("ssh-ed25519 other\n")
        # Another program writes to the same file, once the copy is in it, or has all of it.
        if (self.kind, kind, answer[0], self.seen) in (("add-put", 6, 101, 0), ("add-get", 5, 101, 0)):
            self.seen = 1
            with open("log", "a") as log:
                log.write("more\n")
        # The files of /sys have one size, whatever is in them. A file that loses its end has a new one.
        if what == "page" and answer[0] == 105 and (how != "lost" or self.seen < 2):
            answer = answer[:9] + struct.pack(">Q", 4096) + answer[17:]
        if what == "device" and kind in (7, 17) and answer[0] == 105:
            size = answer[9:17] if how == "size" else b""
            return struct.pack(">BII", 105, number, 5 if size else 4) + size + struct.pack(">I", 0o20666)
        return answer

    def serve(self):
        with subprocess.Popen([SERVER, *self.words], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            def pass_on(body):
                child.stdin.write(struct.pack(">I", len(body)) + body)
                child.stdin.flush()
                return self.message(child.stdout)

            while True:
                body = self.later.pop() if self.later else self.message(sys.stdin.buffer)
                answer = self.answer(body, pass_on)
                sys.stdout.buffer.write(struct.pack(">I", len(answer)) + answer)
                sys.stdout.buffer.flush()


class Copies(unittest.TestCase):
    def setUp(self):
        self.place = tempfile.TemporaryDirectory()
        self.addCleanup(self.place.cleanup)
        self.here = Path(self.place.name)
        # The modules after this one start in the folder that was there.
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.here)
        os.umask(0o022)
        (self.here / "there").mkdir()

    def sftp(self, *commands, server="", options=()):
        words = [binary / "sftp", *options, "-b", "-", "-D", f"{SERVER} {server}"]
        return subprocess.run(words, input="\n".join(commands) + "\n", capture_output=True, text=True, timeout=60)

    def scp(self, *words, server="", mask=0o022):
        words = [binary / "scp", "-D", self.path(f"{SERVER} {server}"), *words]
        return subprocess.run(words, capture_output=True, text=True, timeout=60, umask=mask)

    def path(self, line):
        """A program that runs a command. scp takes -D for one path, whatever is in it."""
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        program = Path(folder.name, "a server")
        program.write_text(f"#!/bin/sh\nexec {line}\n")
        program.chmod(0o755)
        return str(program)

    def bad(self, *words):
        return shlex.join([sys.executable, str(Path(__file__).resolve()), *words])

    def talk(self, child, text):
        try:
            return child.communicate(text, timeout=30)
        except subprocess.TimeoutExpired:
            child.kill()
            raise

    def there(self, path):
        return f"h:{self.here}/there/{path}"

    def rights(self, path):
        return f"{(self.here / path).stat().st_mode & 0o7777:o}"

    def test_a_file_that_is_copied_onto_itself_stays_whole(self):
        for command in ("put report", "get report", "put -p report", "get -p report"):
            Path("report").write_text("data\n")
            self.assertEqual(self.sftp(command).returncode, 0, command)
            self.assertEqual(Path("report").read_text(), "data\n", command)
        Path("there/report").write_text("something longer\n")
        self.assertEqual(self.sftp("put report there", "get there/report other").returncode, 0)
        self.assertEqual(Path("other").read_text(), "data\n")

    def test_another_name_of_the_same_file_does_not_empty_it(self):
        Path("d").mkdir()
        Path("there/d").mkdir()
        Path("report").write_text("data\n")
        for name in ("d/a", "d/b", "there/d/a", "there/d/b", "again"):
            os.link("report", name)
        os.symlink("report", "link")
        later = time.time() + 1e6
        for commands in (["get -r there/d"], ["put -r d there"], ["put report again", "get report again"],
                         ["put report link", "get report link", "put link report", "get link report"]):
            os.utime("report", (later, later))
            self.assertEqual(self.sftp(*commands).returncode, 0, commands)
            self.assertEqual(Path("report").read_text(), "data\n", commands)
        for words in (["-r", self.there("d/."), self.there("d")], ["-r", "d/.", self.there("d")], ["-r", self.there("d/."), "d"]):
            os.utime("report", (later, later))
            self.assertEqual(self.scp(*words).returncode, 0, words)
            self.assertEqual(Path("report").read_text(), "data\n", words)

    def test_a_shorter_file_leaves_nothing_of_a_longer_one(self):
        def lay():
            for folder in ("d", "there/d", "there/e"):
                Path(folder).mkdir(exist_ok=True)
            for path, text in (("d/a", "short\n"), ("there/d/a", "something longer\n"), ("there/e/a", "short\n"), ("e", "something longer\n")):
                Path(path).write_text(text)

        for copy, path in (
            (lambda: self.sftp("put d/a there/d/a"), "there/d/a"),
            (lambda: self.sftp("put -r d there"), "there/d/a"),
            (lambda: self.sftp("get there/e/a e"), "e"),
            (lambda: self.scp("d/a", self.there("d/a")), "there/d/a"),
            (lambda: self.scp(self.there("e/a"), "e"), "e"),
            (lambda: self.scp(self.there("e/a"), self.there("d/a")), "there/d/a"),
        ):
            lay()
            done = copy()
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            self.assertEqual(Path(path).read_text(), "short\n")
        lay()
        # A server that sets no size counts only where something of the longer file is left.
        self.assertEqual(self.sftp("put d/a there/new", server="-P fsetstat").returncode, 0)
        done = self.sftp("put d/a there/d/a", server="-P fsetstat")
        self.assertEqual(done.returncode, 1)
        self.assertIn("cannot set the size", done.stderr)

    def test_a_new_file_goes_on_where_its_copy_broke_off(self):
        new = os.urandom(3_000_000)
        Path("new").write_bytes(new)
        Path("there/new").write_bytes(new)
        for kind, text, path in (
            ("write-rest", "put new there/old\n", "there/old"),
            ("read", "get there/new old\n", "old"),
            ("read-gone", "get there/new old\n", "old"),
        ):
            Path(path).unlink(missing_ok=True)
            words = [binary / "sftp", "-b", "-", "-D", self.bad(kind)]
            done = subprocess.run(words, input=text, capture_output=True, text=True, timeout=60)
            self.assertNotEqual(done.returncode, 0, kind)
            self.assertNotIn("can ", done.stderr, kind)
            there = Path(path).read_bytes()
            self.assertTrue(0 < len(there) < len(new) and new.startswith(there), (len(there), kind))
            self.assertEqual(self.sftp("re" + text.strip()).returncode, 0)
            self.assertEqual(Path(path).read_bytes(), new)
        # What came behind a write that failed stays there, and an error tells of the gap.
        for program in ("sftp", "scp"):
            Path("there/old").unlink()
            words = [binary / program, *(["-D", self.bad("write"), "-b", "-"] if program == "sftp" else ["-D", self.path(self.bad("write")), "new", self.there("old")])]
            done = subprocess.run(words, input="put new there/old\n" * (program == "sftp"), capture_output=True, text=True, timeout=60)
            self.assertEqual(done.returncode, 1)
            self.assertIn("can have a gap", done.stderr)
            self.assertEqual((Path("there/old").stat().st_size, Path("cut").exists()), (len(new), False))
        self.assertEqual(self.sftp("put new there/old").returncode, 0)
        self.assertEqual(Path("there/old").read_bytes(), new)

    def test_a_gap_is_found_when_the_copy_goes_on(self):
        new = os.urandom(12_000_000)
        # The third write fails, and all that are on their way behind it arrive.
        for size, *options in ((3_000_000, "-B", "32768", "-R", "128"), (len(new),), (len(new), "-R", "1024"), (len(new), "-B", "1000", "-R", "1024")):
            with self.subTest(size=size, options=options):
                Path("new").write_bytes(new[:size])
                Path("there/new").unlink(missing_ok=True)
                words = [binary / "sftp", *options, "-b", "-", "-D", self.bad("write")]
                done = subprocess.run(words, input="put new there/new\n", capture_output=True, text=True, timeout=60)
                self.assertEqual(done.returncode, 1)
                self.assertIn("can have a gap", done.stderr)
                left = Path("there/new").read_bytes()
                gap = next(at for at in range(len(left)) if left[at] != new[at])
                self.assertTrue(0 < len(left) - gap <= 4 << 20, (gap, len(left)))
                # The one who has the broken copy can also fetch the rest.
                for command in ("reput new there/new", "reget new there/new"):
                    Path("there/new").write_bytes(left)
                    done = self.sftp(command)
                    self.assertTrue(Path("there/new").read_bytes() == new[:size], (command, "a gap"))
                    self.assertEqual((done.returncode, done.stderr.count("differs from")), (0, 1), done.stderr)

    def test_what_another_program_does_while_a_copy_compares_makes_no_file_of_two(self):
        new, other = os.urandom(3_000_000), os.urandom(3_000_000)
        part = new[:2_000_000]
        for command, kind, then, before, after in (
            # What was compared gets another name. The copy goes on in it, and makes nothing with a hole.
            ("reput new there/new", "then-5-1", "there/new there/moved", {"new": new, "there/new": part}, {"there/moved": new}),
            ("reget there/new new", "then-5-1", "new moved", {"there/new": new, "new": part}, {"moved": new}),
            # Another file takes the place of the target, or of the source.
            ("reput new there/new", "then-5-1", "there/new there/moved\nother there/new", {"new": new, "there/new": part, "other": other}, {"there/moved": new, "there/new": other}),
            ("reget there/new new", "then-5-1", "other there/new", {"there/new": new, "new": part, "other": other}, {"new": new}),
            # An older target makes room for one that is longer than the source, which stays.
            ("reput new there/new", "then-5-1", "there/new there/moved\nother there/new", {"new": new[:9], "there/new": b"old", "other": other}, {"there/moved": new[:9], "there/new": other}),
            ("reget there/new new", "then-5-1", "new moved\nother new", {"there/new": new[:9], "new": b"old", "other": other}, {"moved": new[:9], "new": other}),
        ):
            with self.subTest(command=command, then=then, size=len(before["new"])):
                for path in ("new", "moved", "there/new", "there/moved"):
                    Path(path).unlink(missing_ok=True)
                for path, text in before.items():
                    Path(path).write_bytes(text)
                Path("then").write_text(then)
                words = [binary / "sftp", "-b", "-", "-D", self.bad(kind)]
                done = subprocess.run(words, input=command + "\n", capture_output=True, text=True, timeout=60)
                for path, text in after.items():
                    self.assertTrue(Path(path).read_bytes() == text, (path, done.returncode, done.stderr))
                self.assertEqual(done.returncode, 0, done.stderr)

    def test_a_file_that_gets_longer_before_the_copy_goes_on_stays_as_it_is(self):
        new = os.urandom(3_000_000)
        for command, source, target in (("reput new there/new", "new", "there/new"), ("reget there/new new", "there/new", "new")):
            # A question for the name, then the file is opened, and then it is read.
            for kind in ("then-17-1", "then-3-1", "then-5-1"):
                for there in (len(new), 2_000_000):
                    for grows in (target, source) if kind == "then-5-1" else (target,):
                        with self.subTest(command=command, kind=kind, there=there, grows=grows):
                            Path(source).write_bytes(new)
                            Path(target).write_bytes(new[:there])
                            Path("then").write_text(f">> {grows}")
                            words = [binary / "sftp", "-b", "-", "-D", self.bad(kind)]
                            done = subprocess.run(words, input=command + "\n", capture_output=True, text=True, timeout=60)
                            left = new[:there] + b"more\n" * (grows == target)
                            if grows == target and there < len(new) and kind != "then-5-1":
                                # It was that long already when it was opened and measured, so it is compared so.
                                self.assertEqual((done.returncode, done.stderr.count("differs from")), (0, 1), done.stderr)
                                left = new
                            else:
                                self.assertEqual((done.returncode, done.stderr.count("\n")), (1, 1), done.stderr)
                            self.assertTrue(Path(target).read_bytes() == left)

    def test_a_source_that_gets_longer_and_then_shorter_cuts_no_target_that_is_longer(self):
        new, old = os.urandom(1 << 20), os.urandom(3 << 20)
        for command in ("reput new there/new", "put -a new there/new"):
            with self.subTest(command=command):
                Path("new").write_bytes(new)
                Path("there/new").write_bytes(old)
                words = [binary / "sftp", "-b", "-", "-D", self.bad("anew-longer")]
                done = subprocess.run(words, input=command + "\n", capture_output=True, text=True, timeout=60)
                self.assertEqual((done.returncode, Path("there/new").stat().st_size), (1, 3 << 20), done.stderr)
                self.assertIn(f"the file ended after {2 << 20} of {3 << 20} bytes", done.stderr)
                self.assertTrue(Path("there/new").read_bytes() == new + bytes(1 << 20) + old[2 << 20:])

    def test_no_copy_goes_on_where_the_server_tells_no_size_of_an_open_file(self):
        new, other = os.urandom(3_000_000), os.urandom(3_000_000)
        part, broken = new[:2_000_000], new[:1_000_000] + b"o" * 1_000_000
        for command, kind, then, before in (
            # A log rotates once it is open, and the next one is as long as the broken copy.
            ("reget there/log log", "then-3-1", "there/log there/log.1\nother there/log", {"there/log": new, "log": part, "other": other[:len(part)]}),
            # A longer file takes the place of a target that differs, once that was read.
            ("reput log there/log", "then-5-1", "there/log there/log.1\nother there/log", {"log": new, "there/log": broken, "other": other + b"more"}),
        ):
            with self.subTest(command=command):
                for path, text in before.items():
                    Path(path).write_bytes(text)
                Path("then").write_text(then)
                words = [binary / "sftp", "-b", "-", "-D", self.bad(kind, "-P", "fstat")]
                done = subprocess.run(words, input=command + "\n", capture_output=True, text=True, timeout=60)
                self.assertEqual((done.returncode, done.stderr.count("\n"), done.stderr.count("tells no size")), (1, 1, 1), done.stderr)
                there = [path.read_bytes() for path in (*Path("there").iterdir(), Path("log"), Path("other")) if path.exists()]
                self.assertTrue(all(text in there for text in before.values()))
        # Without anything there, nothing has to be compared.
        for command, path in (("reput log there/new", "there/new"), ("reget log new", "new")):
            done = self.sftp(command, server="-P fstat")
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            self.assertEqual(Path(path).read_bytes(), Path("log").read_bytes())

    def test_a_file_that_comes_when_none_was_there_stays(self):
        for command, kind, path in (("reput new there/new", "then-17-1", "there/new"), ("reget there/new new", "then-3-1", "new")):
            for words in ((), ("-P", "fstat")):
                Path("there/new" if path == "new" else "new").write_text("short\n")
                Path(path).unlink(missing_ok=True)
                Path("other").write_text("something longer\n")
                Path("then").write_text(f"other {path}")
                line = [binary / "sftp", "-b", "-", "-D", self.bad(kind, *words)]
                done = subprocess.run(line, input=command + "\n", capture_output=True, text=True, timeout=60)
                self.assertEqual((done.returncode, done.stderr.count("\n")), (1, 1), done.stderr)
                self.assertEqual(Path(path).read_text(), "something longer\n")

    def test_a_log_that_begins_anew_after_its_folder_was_listed_does_not_shorten_the_copy(self):
        old = os.urandom(2_000_000)
        Path("there/logs").mkdir()
        Path("there/logs/log").write_bytes(old)
        Path("logs").mkdir()
        Path("logs/log").write_bytes(old[:1_000_000])
        Path("anew").write_bytes(os.urandom(100_000))
        Path("then").write_text("anew there/logs/log")
        words = [binary / "sftp", "-b", "-", "-D", self.bad("then-12-1")]
        done = subprocess.run(words, input="reget -r there/logs .\n", capture_output=True, text=True, timeout=60)
        self.assertEqual((done.returncode, Path("anew").exists()), (1, False), done.stderr)
        self.assertIn("local file is larger than remote", done.stderr)
        self.assertTrue(Path("logs/log").read_bytes() == old[:1_000_000])

    def test_a_copy_over_an_older_file_that_broke_off_is_whole_after_it_goes_on(self):
        new = os.urandom(3_000_000)
        # An older file of any length up to that of the new one, and one with the same end, as disk images have.
        olds = (b"o" * 2_000_000, b"o" * 3_000_000, new[:1_000_000] + b"o" * 1_000_000 + new[2_000_000:])
        put, get = ("write-gone", "put", "d/new", "there/d/new"), ("read-gone", "get", "there/d/new", "d/new")
        for kind, copy, source, target in (put, get):
            folders = f"{Path(source).parent} {Path(target).parent.parent}"
            ways = [([f"{copy} -a {source} {target}"], ()), ([f"re{copy} {source} {target}"], ()),
                    ([f"{copy} {source} {target}"], ("-a",)), ([f"{copy} -a -r {folders}"], ())]
            if copy == "get":
                ways += [((), ("-a", self.there("d/new"), target)), ((), ("-a", "-r", self.there("d"), "."))]
            for old, (commands, options) in ((old, way) for old in olds for way in ways):
                with self.subTest(old=len(old), commands=commands, options=options):
                    for path, text in ((source, new), (target, old)):
                        Path(path).parent.mkdir(exist_ok=True)
                        Path(path).write_bytes(text)
                    words = [binary / "sftp", "-b", "-", "-D", self.bad(kind)]
                    done = subprocess.run(words, input=f"{copy} {source} {target}\n", capture_output=True, text=True, timeout=60)
                    self.assertNotEqual(done.returncode, 0)
                    broken = Path(target).read_bytes()
                    self.assertTrue(len(broken) == len(old) and broken[:32768] == new[:32768] and broken != new)
                    if commands:
                        done = self.sftp(*commands, options=options)
                    else:
                        words = [binary / "sftp", "-q", "-D", str(SERVER), *options]
                        done = subprocess.run(words, capture_output=True, text=True, timeout=60)
                    self.assertTrue(Path(target).read_bytes() == new, "a file of two")
                    self.assertEqual((done.returncode, done.stderr.count("\n"), done.stderr.count("differs from")), (0, 1, 1), done.stderr)
        # A longer one stays, and that is an error.
        for path in ("d/new", "there/d/new"):
            Path(path).write_bytes(new)
        for command, path in (("reput d/new there/d/long", "there/d/long"), ("reget there/d/new d/long", "d/long")):
            Path(path).write_bytes(new + b"more")
            self.assertEqual(self.sftp(command).returncode, 1)
            self.assertTrue(Path(path).read_bytes() == new + b"more")

    def test_a_target_stays_that_is_longer_than_what_is_in_a_file_of_sys(self):
        def run(command, target, before, after, says="", server=SERVER, rights=0o600):
            with self.subTest(command=command, before=before, server=server):
                Path(target).unlink(missing_ok=True)
                Path(target).write_text(before)
                Path(target).chmod(rights)
                words = [binary / "sftp", "-b", "-", "-D", str(server)]
                done = subprocess.run(words, input=command + "\n", capture_output=True, text=True, timeout=60)
                Path(target).chmod(0o600)
                self.assertEqual((done.returncode, Path(target).read_text()), (int(says != ""), after), done.stderr)
                self.assertIn(says, done.stderr)

        # The size that the server tells is 4096, and five bytes are there.
        Path("there/page").write_text("data\n")
        get, page = ("reget there/page page", "page"), self.bad("page")
        for before in ("something\n", "data\nmore\n"):
            run(*get, before, before, "larger than remote", page)
        for before in ("", "da", "data\n", "old", "old!\n"):
            run(*get, before, "data\n", "", page)
        if os.getuid():
            # Without the right to read the target, it cannot be compared, and it is longer all the same.
            run(*get, "something\n", "something\n", "larger than remote", page, 0o200)
            run(*get, "old", "data\n", "", page, 0o200)
        run(*get, "old", "old", "cannot read", self.bad("page", "-P", "read"))
        # What is in it gets shorter in the last moment. The target does not.
        Path("there/page").write_text("0123456789")
        run(*get, "something\n", "less\nhing\n", "can be a mix", self.bad("page-less"))
        # A real one.
        real = Path("/sys/devices/system/cpu/possible")
        if not real.exists():
            return
        text = real.read_text()
        self.assertLess(len(text), real.stat().st_size)
        for command, target, says in ((f"reget {real} own", "own", "larger than remote"), (f"reput {real} there/own", "there/own", "same size or larger")):
            for before in ("x" * 20, text + "more\n"):
                run(command, target, before, before, says)
            for before in (text[:2], "x", text):
                run(command, target, before, text)
        run(f"reput {real} there/own", "there/own", "x" * 20, "x" * 20, "same size or larger", f"{SERVER} -P read")

    def test_a_copy_that_goes_on_sends_only_the_rest(self):
        new = os.urandom(9_000_000)
        # What is compared of the end, and of the rest.
        compared = (4 << 20) + 15 * 4096
        for copy, source, target in (("reput", "new", "there/new"), ("reget", "there/new", "new")):
            for there, *options in ((100,), (70_000,), (6_000_000,), (6_000_000, "-B", "5000", "-R", "3"), (len(new) - 1,), (len(new),)):
                Path(source).write_bytes(new)
                Path(target).write_bytes(new[:there])
                Path("sent").write_text("")
                words = [binary / "sftp", *options, "-b", "-", "-D", self.bad("count")]
                done = subprocess.run(words, input=f"{copy} {source} {target}\n", capture_output=True, text=True, timeout=60)
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertNotIn("differs", done.stderr)
                self.assertTrue(Path(target).read_bytes() == new, (copy, there))
                sent = sum(int(line) for line in Path("sent").read_text().split())
                self.assertTrue(0 <= sent - (len(new) - there) <= min(there, compared), (copy, there, sent))

    def test_a_file_that_cannot_be_compared_is_copied_anew(self):
        new = os.urandom(300_000)
        Path("new").write_bytes(new)
        for there in (200_000, len(new)):
            # As after a copy over an older file that broke off.
            Path("there/new").write_bytes(new[:100_000] + b"o" * (there - 100_000))
            done = self.sftp("reput new there/new", server="-P read")
            self.assertEqual(done.returncode, 0)
            self.assertIn("(Permission denied): copying all of it", done.stderr)
            self.assertTrue(Path("there/new").read_bytes() == new)
        if os.getuid() == 0:
            return
        # A copy that is whole needs no right to write to it.
        for command, path in (("reput new there/new", "there/new"), ("reget there/new new", "new")):
            for there in (len(new), 200_000):
                Path(path).write_bytes(new[:there])
                Path(path).chmod(0o400)
                done = self.sftp(command)
                self.assertEqual((done.returncode, "cannot write" in done.stderr), (int(there < len(new)),) * 2, done.stderr)
                Path(path).chmod(0o600)
                self.assertTrue(Path(path).read_bytes() == new[:there])
                Path(path).write_bytes(new)
        Path("own").write_bytes(b"o" * 200_000)
        Path("own").chmod(0o200)
        done = self.sftp("reget there/new own")
        self.assertEqual(done.returncode, 0)
        self.assertIn("(Permission denied)", done.stderr)
        Path("own").chmod(0o600)
        self.assertTrue(Path("own").read_bytes() == new)

    def test_what_another_program_adds_stays_when_a_write_fails(self):
        new = os.urandom(3_000_000)
        Path("new").write_bytes(new)
        for program in ("sftp", "scp"):
            for old in (None, 32768, 2_000_000):
                Path("there/old").unlink(missing_ok=True)
                if old:
                    Path("there/old").write_bytes(b"o" * old)
                line = self.bad("add-refused")
                words = [binary / program, *(["-D", line, "-b", "-"] if program == "sftp" else ["-D", self.path(line), "new", self.there("old")])]
                done = subprocess.run(words, input="put new there/old\n" * (program == "sftp"), capture_output=True, text=True, timeout=60)
                self.assertEqual(done.returncode, 1, done.stderr)
                left = Path("there/old").read_bytes()
                self.assertTrue(left.startswith(new[:32768]) and left.endswith(b"more\n"), (program, old, len(left)))
                self.assertFalse(Path("cut").exists(), (program, old))

    def test_a_file_that_takes_the_place_of_a_broken_copy_stays(self):
        Path("new").write_bytes(os.urandom(3_000_000))
        for program in ("sftp", "scp"):
            Path("there/old").unlink(missing_ok=True)
            Path("done").write_text("all of it\n")
            line = self.bad("write-moved")
            words = [binary / program, *(["-D", line, "-b", "-"] if program == "sftp" else ["-D", self.path(line), "new", self.there("old")])]
            done = subprocess.run(words, input="put new there/old\n" * (program == "sftp"), capture_output=True, text=True, timeout=60)
            self.assertEqual(done.returncode, 1, done.stderr)
            self.assertEqual(Path("there/old").stat().st_size, len("all of it\n"))
            self.assertEqual(Path("there/old").read_text(), "all of it\n")

    def test_a_log_that_begins_anew_while_it_is_copied_onto_itself_is_not_cut(self):
        # More than a pipe holds, so that scp cannot have read all of it when the log begins anew.
        Path("log").write_bytes(os.urandom(4 << 20))
        os.link("log", "there/log")
        words = [binary / "scp", "-D", self.path(self.bad("anew")), "log", self.there("log")]
        done = subprocess.run(words, capture_output=True, text=True, timeout=60)
        self.assertEqual((done.returncode, Path("cut").exists()), (1, False), done.stderr)
        self.assertIn("the file ended after", done.stderr)

    def test_a_copy_that_breaks_off_cuts_no_file_that_can_be_the_source(self):
        new = os.urandom(3_000_000)
        put, get = "put new there/old\n", "get there/new old\n"
        there = [self.there("new"), self.there("old")]
        for program, kind, given, path in (
            ("sftp", "write", put, "there/old"), ("sftp", "write-gone", put, "there/old"),
            ("sftp", "read", get, "old"), ("sftp", "read-gone", get, "old"),
            ("scp", "write", ["new", there[1]], "there/old"), ("scp", "read", [there[0], "old"], "old"),
            ("scp", "write", there, "there/old"), ("scp", "read", there, "there/old"),
        ):
            # Another file, which was longer or shorter, and the source by another name.
            for size in (4_000_000, 2_000_000, None):
                same, old = size is None, b"o" * (size or 0)
                for name in ("new", "old", "there/new", "there/old"):
                    Path(name).unlink(missing_ok=True)
                Path("new").write_bytes(new)
                os.link("new", "there/new")
                if same:
                    os.link("new", path)
                else:
                    Path(path).write_bytes(old)
                words = [binary / program, *(["-D", self.bad(kind), "-b", "-"] if program == "sftp" else ["-D", self.path(self.bad(kind)), *given])]
                text = given if program == "sftp" else ""
                done = subprocess.run(words, input=text, capture_output=True, text=True, timeout=60)
                self.assertNotEqual(done.returncode, 0, words)
                self.assertIn("can be a mix", done.stderr, words)
                left = Path(path).read_bytes()
                if same:
                    self.assertTrue(left == new, (len(left), words))
                else:
                    # Between the two can be more of the new one, behind a write that was refused.
                    self.assertTrue(left[:32768] == new[:32768] and left[len(new):] == old[len(new):], (len(left), words))
                    self.assertTrue(len(left) >= len(old) and b"o" * 32768 in left, (len(left), words))
                self.assertFalse(Path("cut").exists(), words)

    def test_what_another_program_adds_stays_when_the_interrupt_key_ends_the_copy(self):
        Path("log").write_text("data\n")
        os.link("log", "there/log")
        words = [binary / "sftp", "-D", self.bad("add-hold")]
        with subprocess.Popen(words, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as child:
            child.stdin.write("put log there/log\n")
            child.stdin.flush()
            started = time.monotonic()
            while not Path("held").exists() and time.monotonic() - started < 30:
                time.sleep(0.01)
            child.send_signal(signal.SIGINT)
            Path("go").touch()
            self.talk(child, "bye\n")
        self.assertEqual(Path("log").read_text(), "data\nmore\n")

    def test_a_file_that_ends_before_its_size_is_no_whole_copy(self):
        new = os.urandom(3_000_000)
        for path, text in (("there/new", new), ("there/page", b"data\n")):
            Path(path).write_bytes(text)
        for kind, name, status in (("read-end", "new", 1), ("page", "page", 0), ("page-lost", "page", 1)):
            for words in (("sftp", "-b", "-", "-D", self.bad(kind)), ("scp", "-D", self.path(self.bad(kind)), self.there(name), "copy"),
                          ("scp", "-D", self.path(self.bad(kind)), self.there(name), self.there("copy"))):
                words = [binary / words[0], *words[1:]]
                done = subprocess.run(words, input=f"get there/{name} copy\n", capture_output=True, text=True, timeout=60)
                self.assertEqual((done.returncode, "the file ended after" in done.stderr), (status, status == 1), (words, done.stderr))

    def test_what_another_program_adds_to_a_file_that_is_copied_onto_itself_stays(self):
        def lay(text="data\n"):
            for path in ("log", "there/log"):
                Path(path).unlink(missing_ok=True)
            Path("log").write_text(text)
            os.link("log", "there/log")

        send = "printf 'C0644 5 log\\n'; cat log; echo more >>log; printf '\\0'; head -c 3 >/dev/null"
        for words in (("sftp", "-b", "-", "-D", self.bad("add-put")), ("sftp", "-b", "-", "-D", self.bad("add-get")),
                      ("scp", "-p", "-D", self.path(self.bad("add-put")), "log", self.there("log")), [*self.old(send)[1:], "h:log", "log"]):
            lay()
            words = [binary / (words[0] if words[0] != "-O" else "scp"), *words[words[0] != "-O":]]
            text = "get there/log log\n" if "add-get" in str(words) else "put log there/log\n"
            done = subprocess.run(words, input=text, capture_output=True, text=True, timeout=60)
            self.assertEqual((done.returncode, done.stderr), (0, ""), words)
            self.assertEqual(Path("log").read_text(), "data\nmore\n", words)
        # What comes before the copy is done is there too, and also when the file was empty.
        slow, end = self.path(self.bad("add-slow")), self.path(self.bad("add-get"))
        for text, *words in (("data\n", "-p", "-D", slow, "log", self.there("log")), ("", "-D", end, self.there("log"), "log")):
            lay(text)
            done = subprocess.run([binary / "scp", *words], capture_output=True, text=True, timeout=60)
            self.assertEqual((done.returncode, done.stderr), (0, ""), words)
            self.assertEqual(Path("log").read_text(), text + "more\n", words)
        # Between two servers, there is one more line from each.
        lay()
        self.assertEqual(subprocess.run([binary / "scp", "-D", slow, self.there("log"), self.there("log")], timeout=60).returncode, 0)
        self.assertEqual(Path("log").read_text(), "data\nmore\nmore\n")

    def test_no_key_of_ssh_copy_id_is_in_two_writes(self):
        subprocess.run([binary / "ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "key"], check=True, timeout=60)
        words = " ".join(Path("key.pub").read_text().split()[:2])
        keys = [f"{words} {number} {'x' * 1500}\n" for number in range(100)]
        Path("key.pub").write_text("".join(keys))
        Path("there/keys").write_text("old")
        self.old(f'printf "%s\\n" "$@" >words; exec {self.bad("add-key")}')
        program = Path("in-place-of-ssh").rename("ssh")
        program.write_text(program.read_text().replace('while [ "$1" != -- ]; do shift; done\nshift 2\n', ""))
        done = subprocess.run([binary / "ssh-copy-id", "-f", "-s", "-t", "there/keys", "-i", "key.pub", "h"], capture_output=True, text=True,
                              env={**os.environ, "PATH": f"{self.here}:{os.environ['PATH']}"}, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        there = Path("there/keys").read_text().splitlines(True)
        self.assertEqual([line for line in there if line != "ssh-ed25519 other\n"], ["old\n", *keys])
        self.assertGreater(there.count("ssh-ed25519 other\n"), 1)
        # A command that the configuration has for this host does not run in place of the server.
        self.assertIn("-oRemoteCommand=none", Path("words").read_text().split())
        # Lines of the most that one request holds, and more of them than a list of others can have.
        keys = [f"{words} {number:03} ".ljust(32767, "x") + "\n" for number in range(600)]
        Path("key.pub").write_text("".join(keys))
        Path("there/keys").write_text("old\n")
        program.write_text(program.read_text().replace(self.bad("add-key"), str(SERVER)))
        done = subprocess.run([binary / "ssh-copy-id", "-f", "-s", "-t", "there/keys", "-i", "key.pub", "h"], capture_output=True, text=True,
                              env={**os.environ, "PATH": f"{self.here}:{os.environ['PATH']}"}, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertTrue(Path("there/keys").read_text() == "old\n" + "".join(keys))

    def test_a_copy_to_a_device_is_a_copy(self):
        Path("report").write_text("data\n")
        for done in (self.sftp("get report /dev/null"), self.scp(f"h:{self.here}/report", "/dev/null")):
            self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual(self.sftp("put report /dev/null").returncode, 0)
        self.assertEqual(self.scp("report", "h:/dev/null").returncode, 0)

    def old(self, script):
        """A program in the place of ssh, that finds our scp as the server's."""
        program = self.here / "in-place-of-ssh"
        program.write_text(f"#!/bin/sh\nPATH={binary}:$PATH\nwhile [ \"$1\" != -- ]; do shift; done\nshift 2\n{script}\n")
        program.chmod(0o755)
        return [binary / "scp", "-O", "-S", program]

    def test_the_older_protocol_keeps_folders_times_and_rights(self):
        for path, mode in (("tree/sub", 0o500), ("tree/a b", 0o640), ("tree", 0o750)):
            place = self.here / path
            (self.here / "tree").mkdir(exist_ok=True)
            place.write_text("text") if path.endswith("b") else place.mkdir(exist_ok=True)
            os.utime(place, (5, 981173106))
            place.chmod(mode)
        os.utime("tree", (5, 981173106))
        scp = self.old('sh -c "$1"')
        for words in (("tree", self.there("up")), (self.there("up"), "down"), (self.there("up"), self.there("over"))):
            subprocess.run([*scp, "-rp", *words], check=True, timeout=60)
        for place in ("there/up", "down", "there/over"):
            for path in ("", "/sub", "/a b"):
                want, have = Path("tree" + path).stat(), Path(place + path).stat()
                self.assertEqual((have.st_mode, have.st_mtime), (want.st_mode, want.st_mtime), place + path)

    def test_the_older_protocol_never_cuts_a_file_that_is_there(self):
        new, old = b"n" * 1_000_000, b"o" * 2_000_000
        Path("new").write_bytes(new)
        for script, words, path in (
            # The one that sends goes away, or says that it could not read all.
            ("printf 'C0644 1000000 new\\n'; head -c 300000 new", ("h:new", "old"), "old"),
            ("printf 'C0644 1000000 new\\n'; cat new; printf '\\001no\\n'; head -c 3 >/dev/null", ("h:new", "old"), "old"),
            (self.bad("cut") + ' | sh -c "$1"', ("new", self.there("old")), "there/old"),
        ):
            Path(path).write_bytes(old)
            done = subprocess.run([*self.old(script), *words], capture_output=True, timeout=60)
            self.assertEqual(done.returncode, 1, done.stderr)
            self.assertEqual(Path(path).stat().st_size, len(old), script)

    def test_the_older_protocol_copies_what_is_in_a_folder(self):
        Path("tree/sub").mkdir(parents=True)
        Path("tree/sub/a").write_text("data\n")
        Path("there/tree").mkdir()
        scp = self.old('sh -c "$1"')
        for words, path in (
            (("tree/.", self.there("tree")), "there/tree"), (("tree/sub/..", self.there("new")), "there/new"),
            ((self.there("tree/."), "."), "."), ((self.there("tree/."), "down"), "down"),
            ((self.there("tree/sub/.."), "again"), "again"), ((self.there("tree/."), self.there("over")), "there/over"),
        ):
            done = subprocess.run([*scp, "-r", *words], capture_output=True, text=True, timeout=60)
            self.assertEqual((done.returncode, done.stderr), (0, ""), words)
            self.assertEqual(Path(path, "sub/a").read_text(), "data\n", words)

    def test_a_pattern_that_fits_nothing_is_a_name_in_the_older_protocol(self):
        scp = self.old('sh -c "$1"')
        for name in ("photo[1].jpg", "what?"):
            Path("there", name).write_text("data\n")
            done = subprocess.run([*scp, self.there(name), "."], capture_output=True, text=True, timeout=60)
            self.assertEqual((done.returncode, done.stderr, Path(name).read_text()), (0, "", "data\n"))

    def test_a_server_that_copies_to_another_gets_a_path_and_no_host(self):
        for source, options, line in (
            ("h:backup:2026.tar", (), "scp ./backup:2026.tar two:archive/"), ("h:*", ("-O",), "scp -O ./* two:archive/"),
            ("h:'-a b'", ("-rO",), "scp -r -O ./'-a b' two:archive/"), ("h:/x:y", (), "scp /x:y two:archive/"),
            ("h:~/x:y", (), "scp ~/x:y two:archive/"), ("h:", ("-r",), "scp -r ./. two:archive/"),
        ):
            words = [word for word in self.old('echo "$*"') if word != "-O"]
            done = subprocess.run([*words, "-R", *options, source, "two:archive/"], capture_output=True, text=True, timeout=60)
            self.assertEqual((done.returncode, done.stdout), (0, line + "\n"), done.stderr)

    def test_braces_for_a_server_that_copies_to_another_name_paths_of_one_kind(self):
        words = [word for word in self.old('echo "$*"') if word != "-O"]
        for source, line in (
            ("h:{index,backup:2026.tar}", "scp ./{index,backup:2026.tar} two:archive/"),
            ("h:/tmp/{index,backup:2026.tar}", "scp /tmp/{index,backup:2026.tar} two:archive/"),
            ("h:'{/tmp/index,backup:2026.tar}'", "scp ./'{/tmp/index,backup:2026.tar}' two:archive/"),
        ):
            done = subprocess.run([*words, "-R", source, "two:archive/"], capture_output=True, text=True, timeout=60)
            self.assertEqual((done.returncode, done.stdout), (0, line + "\n"), done.stderr)
        done = subprocess.run([*words, "-R", "h:{/tmp/index,backup:2026.tar}", "two:archive/"], capture_output=True, text=True, timeout=60)
        self.assertEqual((done.returncode, done.stdout), (1, ""))
        self.assertIn("quote the braces", done.stderr)

    def test_braces_are_letters_but_in_ls(self):
        for name in ("x{1}", "x1", "{m,n}", "m", "n"):
            Path("there", name).write_text(name)
        Path("{77}").touch()
        done = self.sftp("cd there\nls -1 {m,n}\nls -1 x{1}\nget x{1}\nrm x{1}\nrm {m,n}\nput {77}")
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual(Path("x{1}").read_text(), "x{1}")
        self.assertEqual({path.name for path in Path("there").iterdir()}, {"x1", "m", "n", "{77}"})
        shown = done.stdout.splitlines()
        self.assertEqual([line for line in shown if line in ("m", "n", "x1")], ["m", "n", "x1"])

    def test_a_server_of_the_older_protocol_gives_only_what_was_asked_for(self):
        for script, words in (
            ("printf 'C0644 1 .profile\\nx\\0'", ("h:*", "there")),
            ("printf 'C0644 1 b\\nx\\0'", ("h:a", "there")),
            ("printf 'D0755 0 b\\nC0644 1 a\\nx\\0E\\n'", ("-r", "h:a", "there")),
            ("printf 'D0755 0 a\\nC0644 1 ../b\\nx\\0E\\n'", ("-r", "h:a", "there")),
            ("printf 'D0755 0 .\\nC0644 1 b\\nx\\0E\\n'", ("-r", "h:a", "there")),
            ("printf 'D0755 0 a\\nC0644 1 b\\nx\\0E\\n'", ("h:a", "there")),
            ("printf 'C0644 1 b\\nx\\0'", ("h:a", self.there(""))),
        ):
            done = subprocess.run([*self.old(f'case "$1" in *-t*) sh -c "$1";; *) {script}; cat >/dev/null;; esac'), *words], capture_output=True, timeout=60)
            self.assertEqual(done.returncode, 1, done.stderr)
            found = [path.name for path in Path("there").rglob("*")]
            self.assertIn(found, ([], ["a"]), script)

    def test_a_signal_that_ends_scp_makes_no_file_shorter(self):
        Path("there/new").write_bytes(bytes(1 << 20))
        Path("old").write_bytes(b"o" * (2 << 20))
        with subprocess.Popen([binary / "scp", "-l", "8", "-D", str(SERVER), self.there("new"), "old"], stderr=subprocess.DEVNULL) as child:
            started = time.monotonic()
            while Path("old").read_bytes()[:1] == b"o" and time.monotonic() - started < 10:
                time.sleep(0.05)
            child.send_signal(signal.SIGTERM)
            self.assertEqual(child.wait(10), 1)
        left = Path("old").read_bytes()
        size = left.count(0)
        self.assertTrue(0 < size < 1 << 20 and left == bytes(size) + b"o" * ((2 << 20) - size), size)

    def test_only_the_size_tells_that_a_copy_is_whole(self):
        for old, kind, status in (("something longer\n", "device", 1), ("something longer\n", "device-size", 1),
                                  ("old\n", "device-size", 0), ("old\n", "device", 1)):
            Path("new").write_text("short\n")
            Path("there/old").write_text(old)
            words = [binary / "scp", "-D", self.path(self.bad(kind)), "new", self.there("old")]
            done = subprocess.run(words, capture_output=True, text=True, timeout=60)
            self.assertEqual((done.returncode, "cannot set the size" in done.stderr), (status, status == 1), (old, kind))

    def test_a_new_folder_loses_its_lent_rights_though_stat_is_refused(self):
        Path("d").mkdir()
        Path("d/f").touch()
        Path("d").chmod(0o555)
        done = self.scp("-r", "d", self.there("new"), server="-P stat")
        self.assertEqual((done.returncode, done.stderr, self.rights("there/new")), (0, "", "555"))
        done = self.scp("-r", "d", self.there("other"), server="-P stat,lstat")
        self.assertEqual(done.returncode, 1)
        self.assertIn("does not tell the rights", done.stderr)
        Path("d").chmod(0o755)

    def test_an_earlier_file_stays_when_no_write_worked(self):
        Path("new").write_text("short\n")
        Path("there/old").write_text("something longer\n")
        for words in (["new", self.there("old")], ["-p", "new", self.there("old")]):
            done = self.scp(*words, server="-P write")
            self.assertEqual(done.returncode, 1)
            self.assertIn("Permission denied", done.stderr)
            self.assertEqual(Path("there/old").read_text(), "something longer\n")
        self.assertEqual(self.scp("new", self.there("old")).returncode, 0)
        self.assertEqual(Path("there/old").read_text(), "short\n")

    def test_a_blank_at_the_end_of_a_name_counts_when_it_is_quoted(self):
        for command in ("rm report\\ ", 'rm "report "  \r'):
            Path("report").touch()
            Path("report ").touch()
            self.assertEqual(self.sftp(command).returncode, 0)
            self.assertTrue(Path("report").exists())
            self.assertFalse(Path("report ").exists())

    def test_the_limit_of_the_server_holds_for_large_requests(self):
        Path("large").write_bytes(os.urandom(700_000))
        for size in ("262144", "524288"):
            done = self.sftp("put large there", "get there/large back", options=["-B", size])
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertEqual(Path("large").read_bytes(), Path("back").read_bytes())

    def test_only_a_new_folder_gets_the_rights_of_the_source(self):
        def make(name, mode):
            Path(name).mkdir(mode=0o700)
            Path(name).chmod(mode)

        for path in ("d", "there/d"):
            make(path, 0o755)
            Path(path, "f").touch()
            Path(path).chmod(0o555)
        make("old", 0o700)
        make("there/old", 0o700)
        for words, path, mode in (
            (["-r", self.there("d/."), "old"], "old", "700"),
            (["-r", "d/.", self.there("old")], "there/old", "700"),
            (["-r", self.there("d/."), self.there("old")], "there/old", "700"),
            (["-r", self.there("d"), "new"], "new", "500"),
            (["-r", "d", self.there("new")], "there/new", "500"),
            (["-r", self.there("d"), self.there("new2")], "there/new2", "500"),
            (["-rp", self.there("d/."), "old"], "old", "555"),
            (["-rp", "d/.", self.there("old")], "there/old", "555"),
        ):
            done = self.scp(*words, mask=0o077)
            self.assertEqual((done.returncode, done.stderr), (0, ""), words)
            self.assertEqual(self.rights(path), mode, words)
        for path in ("d", "there/d"):
            Path(path).chmod(0o1777)
        for words, path in (
            (["-rp", self.there("d"), "drop"], "drop"),
            (["-rp", "d", self.there("drop")], "there/drop"),
            (["-rp", self.there("d"), self.there("drop2")], "there/drop2"),
        ):
            self.assertEqual(self.scp(*words).returncode, 0)
            self.assertEqual(self.rights(path), "1777", words)

    def test_reput_needs_the_size_of_what_is_there(self):
        Path("a").write_text("abc\n")
        Path("there/a").write_text("something longer\n")
        # That of the open file counts, and not what its name leads to.
        for refused, why in (("fstat", "tells no size"), ("stat", "same size or larger")):
            done = self.sftp("reput a there/a", server=f"-P {refused}")
            self.assertEqual(done.returncode, 1)
            self.assertIn(why, done.stderr)
            self.assertEqual(Path("there/a").read_text(), "something longer\n")
        self.assertEqual(self.sftp("reput a there/new").returncode, 0)
        self.assertEqual(Path("there/new").read_text(), "abc\n")
        # A device has no beginning.
        self.assertEqual(self.sftp("reput a /dev/null", "reget a /dev/null").returncode, 0)
        # A new file has to be new, so none is made through a link.
        os.symlink("away", "there/link")
        self.assertEqual(self.sftp("reput a there/link").returncode, 1)
        self.assertFalse(Path("there/away").exists())

    def test_a_pattern_tells_which_folder_cannot_be_read(self):
        for path in ("a/1.csv", "b/2.csv"):
            Path("there", path).parent.mkdir()
            Path("there", path).touch()
        Path("there/plain").touch()
        done = self.sftp("get there/*/*.csv")
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        Path("1.csv").unlink()
        done = self.sftp("get there/*/*.csv", server="-P readdir")
        self.assertEqual(done.returncode, 1)
        if os.getuid() == 0:
            return
        Path("there/a").chmod(0)
        done = self.sftp("get there/*/*.csv")
        Path("there/a").chmod(0o700)
        self.assertEqual(done.returncode, 1)
        self.assertIn('there/a/"): Permission denied', done.stderr)
        self.assertNotIn("plain", done.stderr)
        self.assertEqual((Path("1.csv").exists(), Path("2.csv").exists()), (False, True))

    def test_answers_that_fill_a_pipe_do_not_stop_an_upload(self):
        Path("large").write_bytes(bytes(8 << 20))
        words = [binary / "sftp", "-b", "-", "-D", self.bad("acks")]
        done = subprocess.run(words, input=b"put large\n", capture_output=True, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)

    def test_the_interrupt_key_ends_a_slow_copy(self):
        Path("large").write_bytes(bytes(1 << 20))
        Path("there/large").write_bytes(b"o" * (1 << 19))
        words = [binary / "sftp", "-l", "8", "-D", str(SERVER)]
        with subprocess.Popen(words, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as child:
            child.stdin.write("put large there\n")
            child.stdin.flush()
            for line in child.stdout:
                if line.startswith("Uploading"):
                    break
            time.sleep(0.3)
            child.send_signal(signal.SIGINT)
            started = time.monotonic()
            out, said = self.talk(child, "!echo after\nbye\n")
            self.assertLess(time.monotonic() - started, 10)
            self.assertIn("\nafter\n", out)
            self.assertEqual(child.returncode, 0)
        left = Path("there/large").read_bytes()
        size = left.count(0)
        self.assertTrue(size < 1 << 19 and left == bytes(size) + b"o" * ((1 << 19) - size), size)
        self.assertIn("can be a mix", said)

    def typed(self, *steps):
        """What sftp shows at a terminal: at each prompt, a step types its keys and then waits for its text."""
        ours, theirs = pty.openpty()
        self.addCleanup(os.close, ours)
        words = [binary / "sftp", "-q", "-D", f"{SERVER} -d {self.here}/there"]
        env = {**os.environ, "TERM": "xterm", "SHELL": "/bin/sh"}
        with subprocess.Popen(words, stdin=theirs, stdout=theirs, stderr=theirs, env=env, start_new_session=True) as child:
            os.close(theirs)
            seen, shown = b"", b""

            def until(text):
                nonlocal seen, shown
                while text not in seen:
                    self.assertTrue(select.select([ours], [], [], 20)[0], seen)
                    more = os.read(ours, 4096)
                    seen, shown = seen + more, shown + more
                seen = seen.partition(text)[2]

            try:
                until(b"sftp> ")
                for keys, text in steps:
                    # A terminal puts marks around a paste for a program that asks for them.
                    marked = shown.rfind(b"\x1b[?2004h") > shown.rfind(b"\x1b[?2004l")
                    marks = (b"\x1b[200~", b"\x1b[201~") if marked and isinstance(keys, Paste) else (b"", b"")
                    os.write(ours, marks[0] + keys.removesuffix(b"\r") + marks[1] + b"\r")
                    until(text)
                    until(b"sftp> ")
                os.write(ours, b"\x04")
                until(b"\n")
                # sftp waits until the terminal has shown all that it wrote.
                try:
                    while select.select([ours], [], [], 20)[0] and os.read(ours, 4096):
                        pass
                except OSError:
                    pass  # So Linux says that no program has the terminal any more.
                self.assertEqual(child.wait(20), 0)
            finally:
                child.kill()

    def test_tab_completes_a_name_that_needs_quotes_and_up_brings_a_line_back(self):
        Path("there/it's # 1").write_text("data\n")
        Path("there/other").touch()
        Path("there/-r").write_text("data\n")
        self.typed((b"get i\t1st\r", b"\r\n"), (b"\x1b[A\x7f\x7f\x7f2nd\r", b"\r\n"), (b"get -\t3rd\r", b"\r\n"))
        for copy in ("1st", "2nd", "3rd"):
            self.assertEqual(Path(copy).read_text(), "data\n")

    def test_tab_after_lls_quotes_for_the_shell(self):
        for name in ("Report (1).pdf", "it's $5"):
            Path(name).touch()
        for keys in (b"Rep\t", b"'Rep\t", b'"Rep\t'):
            self.typed((b"lls -1 " + keys + b"| cat\r", b"\rReport (1).pdf\r\n"))
        for keys in (b"it\t", b"'it\t", b'"it\t', b"it\\'s\\ \\$\t"):
            self.typed((b"lls -1 " + keys + b"| cat\r", b"\rit's $5\r\n"))

    def test_each_line_of_a_paste_is_a_command(self):
        Path("there/one").write_text("one\n")
        Path("version").write_text("mine\n")
        self.typed((Paste(b"get one\rversion\r"), b"SFTP protocol version 3\r\n"))
        self.assertEqual([Path(name).read_text() for name in ("one", "version")], ["one\n", "mine\n"])

    def test_a_tab_in_a_paste_is_a_blank(self):
        for name in ("report", "report2026.csv"):
            Path("there", name).write_text(name)
        # The terminal cannot mark what comes while a command runs.
        for keys in (
            Paste(b"get report\t2026.csv\rversion\r"),
            b"pwd\rget report\t2026.csv\rversion\r",
            # The second of two pastes is there before its prompt.
            b"\x1b[200~pwd\x1b[201~\r\x1b[200~get report\t2026.csv\x1b[201~\rversion\r",
        ):
            Path("report2026.csv").write_text("mine\n")
            Path("2026.csv").unlink(missing_ok=True)
            self.typed((keys, b"SFTP protocol version 3\r\n"))
            self.assertEqual([Path(name).read_text() for name in ("2026.csv", "report2026.csv")], ["report", "mine\n"])

    def test_a_name_with_a_newline_is_no_command(self):
        Path("there/notes").write_text("theirs\n")
        for folder in ("there", "."):
            Path(folder, "report\nget notes\n").touch()
        for keys in (b'get "rep\t', b"get rep\t", b'get "rep\x1b*', b"ls rep\x1b{", b"put 'rep\t", b"lls 'rep\t"):
            Path("notes").write_text("mine\n")
            self.typed((keys + b"\x15version\r", b"SFTP protocol version 3\r\n"))
            self.assertEqual(Path("notes").read_text(), "mine\n", keys)

    def test_a_key_writes_braces_only_in_ls(self):
        for name in ("report1", "report2"):
            Path("there", name).write_text(name)
        self.typed((b"ls -1 rep\x1b{\r", b"report1\r\nreport2\r\n"), (b"get report\x1b{1\r", b"\r\n"))
        self.assertEqual(Path("report1").read_text(), "report1")

    def test_the_interrupt_key_ends_a_folder_without_an_end(self):
        words = [binary / "sftp", "-D", self.bad("names")]
        with subprocess.Popen(words, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as child:
            child.stdin.write("pwd\nls\n")
            child.stdin.flush()
            for line in child.stdout:
                if line == "sftp> ls\n":
                    break
            time.sleep(0.3)
            child.send_signal(signal.SIGINT)
            out, err = self.talk(child, "!echo after\nbye\n")
            self.assertIn("interrupted", err)
            self.assertIn("\nafter\n", out)

    def test_a_home_folder_gives_no_copy_its_name(self):
        for source, name in (("evil:~bob/notes.txt", "notes.txt"), ("evil:~bob", "bob")):
            words = [binary / "scp", "-r", "-D", self.path(self.bad("home")), source, "."]
            done = subprocess.run(words, capture_output=True, text=True, timeout=60)
            self.assertEqual((done.returncode, done.stderr), (0, ""), source)
            self.assertEqual({path.name for path in self.here.iterdir()} - {"there"}, {name})
            path = Path(name)
            path.rmdir() if path.is_dir() else path.unlink()

    def test_a_home_folder_without_a_name_is_an_error(self):
        Path("own").touch()
        for words, status in ((["evil:~bob/notes.txt", "."], 1), (["-r", "evil:~bob", "."], 1), (["own", "evil:~bob/x"], 255)):
            words = [binary / "scp", "-D", self.path(self.bad("empty")), *words]
            done = subprocess.run(words, capture_output=True, text=True, timeout=60)
            self.assertEqual(done.returncode, status)
            self.assertIn("expand ~bob: the server names no folder", done.stderr)
            self.assertEqual({path.name for path in self.here.iterdir()}, {"there", "own"})

    def test_a_pattern_can_be_the_name_itself(self):
        Path("there/x[1]").write_text("data\n")
        done = self.scp(self.there("x[1]"), ".")
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual(Path("x[1]").read_text(), "data\n")
        self.assertEqual(self.scp(self.there("y[1]"), ".").returncode, 1)
        Path("there/Quarter 1[1].csv").write_text("data\n")
        done = self.scp(self.there("Quarter\\ 1[1].csv"), ".")
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual(Path("Quarter 1[1].csv").read_text(), "data\n")

    def test_the_words_and_options_of_the_original(self):
        Path("a").write_text("data\n")
        self.assertEqual(self.sftp("mput a there", "mget there/a b").returncode, 0)
        self.assertEqual(Path("b").read_text(), "data\n")
        for options in (["-2"], ["-q"], ["-N"], ["-q", "-N"], ["-N", "-q"]):
            done = self.sftp("pwd", options=options)
            self.assertEqual((done.returncode, "Attached to" in done.stderr + done.stdout), (0, "-N" in options), options)

    def test_chmod_h_changes_a_file_and_no_link(self):
        Path("a").touch(0o600)
        Path("d").mkdir()
        os.symlink("a", "link")
        done = self.sftp("chmod -h 640 a", "chmod -h 750 d")
        self.assertEqual((done.returncode, self.rights("a"), self.rights("d")), (0, "640", "750"))
        self.assertEqual(self.sftp("chmod -h 777 link").returncode, 1)
        self.assertEqual(self.rights("a"), "640")

    def test_the_log_names_a_file_that_was_not_opened_for_writing(self):
        Path("a").touch()
        for more, told in (("", True), ("-P open", False)):
            done = self.sftp("put a there/b", server=f"-e -R -l VERBOSE {more}")
            self.assertEqual(done.returncode, 1)
            lines = done.stderr.splitlines()
            at = next(at for at, line in enumerate(lines) if line.startswith("Refusing") and " open " in line)
            opened = f'open "{self.here.resolve()}/there/b" flags WRITE,CREATE mode 0644'
            self.assertEqual(lines[at - 1] == opened, told, done.stderr)

    def test_a_key_that_is_cut_off_gets_no_certificate(self):
        def keygen(*words):
            return subprocess.run([binary / "ssh-keygen", *words], capture_output=True, text=True, timeout=60)

        for kind in ("ed25519", "rsa", "ecdsa"):
            self.assertEqual(keygen("-q", "-t", kind, "-N", "", "-f", kind).returncode, 0)
            name, key, _ = Path(f"{kind}.pub").read_text().split(" ", 2)
            whole = key.rstrip("=")
            for size in (len(whole) // 4 * 4 - 4, len(whole) // 8 * 4):
                Path("cut.pub").write_text(f"{name} {whole[:size]} note\n")
                self.assertNotEqual(keygen("-s", "ed25519", "-I", "id", "cut.pub").returncode, 0)
                self.assertFalse(Path("cut-cert.pub").exists())
            self.assertEqual(keygen("-s", "ed25519", "-I", "id", f"{kind}.pub").returncode, 0)
            self.assertEqual(keygen("-L", "-f", f"{kind}-cert.pub").returncode, 0)

    def test_a_second_list_of_requests_is_an_error(self):
        for letter in ("-P", "-p"):
            done = subprocess.run([SERVER, letter, "remove", letter, "rename"], input="", capture_output=True, text=True)
            self.assertEqual((done.returncode, done.stderr), (255, f"{letter} can be given only once\n"))


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] in ("acks", "names", "home", "empty"):
        Bad(sys.argv[1]).serve()
    elif len(sys.argv) > 1 and sys.argv[1].partition("-")[0] in ("read", "write", "device", "page", "add", "anew", "count", "then"):
        Between(*sys.argv[1:]).serve()
    elif sys.argv[1:] == ["cut"]:
        left = 300_000
        while left > 0:
            left -= os.write(1, os.read(0, left))
    else:
        unittest.main()
