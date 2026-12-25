"""Linux host checks for live file identities and post-write changes."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

TAR = Path(sys.argv.pop(1)).resolve()


class Creation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.d = self.root / "d"
        self.d.mkdir()
        self.member = self.d / "file"
        self.member.write_bytes(b"data")

    def tar(self, *args, status=0):
        p = subprocess.run([TAR, *args], cwd=self.root, capture_output=True, timeout=5)
        self.assertEqual(p.returncode, status, (args, p.stderr))
        return p

    def test_file_changes_while_read(self):
        # A checkpoint at record 5 falls inside the 20-block first member. The words,
        # the padding, and the status are those of GNU tar 1.35 for the same commands.
        for change, message, length in [
            ("echo more >>d/a", "d/a: file changed as we read it", 10240),
            ("truncate -s 1024 d/a", "d/a: File shrank by", 10240),
            ("rm d/file", "d/file: File removed before we read it", 10240),
        ]:
            with self.subTest(change=change):
                (self.d / "a").write_bytes(b"x" * 10240)
                self.member.write_bytes(b"data")
                p = self.tar("-cf", "a", "-b1", "--sort=name", "--checkpoint=1",
                             "--checkpoint-action=exec=[ $TAR_CHECKPOINT = 5 ] && %s; true" % change,
                             "d", status=1)
                self.assertIn(message.encode(), p.stderr)
                self.assertEqual(len(self.tar("-xOf", "a", "d/a").stdout), length)

    def test_repeated_file_changes_before_removal(self):
        # GNU tar 1.35 stores the second name as a link, and what was added is lost.
        log = self.root / "log"
        log.write_bytes(b"one\n")
        self.member.write_bytes(b"x" * 10240)
        grow = "exec=[ $TAR_CHECKPOINT = 5 ] && echo two >>log; true"
        args = ["-b1", "--remove-files", "--checkpoint=1", "--checkpoint-action=" + grow]
        self.tar("-cf", "a", *args, "log", "d/file", "log")
        self.assertFalse(log.exists())
        self.tar("-xf", "a", "log")
        self.assertEqual(log.read_bytes(), b"one\ntwo\n")
        # Between two names of one file, the second stays a link, so the file stays.
        os.link(log, self.root / "other")
        self.member.write_bytes(b"x" * 10240)
        self.tar("-cf", "a", *args, "log", "d/file", "other", "log", status=2)
        self.assertEqual(log.read_bytes(), b"one\ntwo\ntwo\n")

    def test_hidden_change_keeps_every_name(self):
        # The size and the time are as before, so only the status tells. GNU tar 1.35
        # removes both names, and what was written last is lost.
        os.link(self.member, self.d / "other")
        (self.root / "large").write_bytes(b"x" * 10240)
        edit = "touch -r d/file t; printf DATA >d/file; touch -r t d/file"
        args = ["-b1", "--remove-files", "--checkpoint=1",
                "--checkpoint-action=exec=[ $TAR_CHECKPOINT = 5 ] && { %s; }; true" % edit]
        p = self.tar("-cf", "a", *args, "d/file", "large", "d/other", status=2)
        self.assertEqual(p.stderr.count(b"changed after it was read; not removed"), 2)
        self.assertEqual(self.member.read_bytes(), b"DATA")
        # What tar does to the status itself is no change.
        self.tar("-cf", "a", "--remove-files", "--atime-preserve", "--hard-dereference", "d")
        self.assertFalse(self.d.exists())

    def test_link_to_a_folder_goes_after_what_it_leads_to(self):
        (self.root / "alias").symlink_to("d")
        self.tar("-cf", "a", "--remove-files", "alias", "alias/file")
        self.assertEqual(sorted(os.listdir(self.root)), ["a", "d"])
        self.assertEqual(os.listdir(self.d), [])

    def test_link_target_changes_as_the_name_does(self):
        os.link(self.member, self.d / "other")
        top = str(self.d).lstrip("/")
        for start, there in ("", "new"), ("/", top):
            # The slash is gone when the expression sees a name, as with GNU tar 1.35.
            self.tar("-cf", "a", "--transform", "s,^%s%s/,new/," % (start, top), self.d)
            listed = self.tar("-tvf", "a").stdout.decode()
            links = [line.split(" link to ") for line in listed.splitlines() if " link to " in line]
            self.assertEqual(len(links), 1)
            (name, target), = links
            self.assertEqual(name.split()[-1].rpartition("/")[0], there)
            self.assertEqual(target.rpartition("/")[0], there)

    def test_link_count(self):
        os.link(self.member, self.d / "other")
        p = self.tar("-clf", "a", "d/file")
        self.assertEqual(p.stderr, "tar: Missing links to ‘d/file’.\n".encode())
        self.assertEqual(self.tar("-cf", "a", "--check-links", "d").stderr, b"")

    def test_cycle(self):
        (self.d / "loop").symlink_to(".")
        self.assertIn(b"cycle", self.tar("-cf", "a", "--dereference", "d", status=2).stderr)
        self.assertEqual(self.tar("-tf", "a").stdout, b"d/\nd/file\n")

    def test_followed_tree_is_not_removed(self):
        (self.root / "alias").symlink_to("d")
        self.tar("-chf", "a", "--remove-files", "alias", status=2)
        self.assertEqual(self.member.read_bytes(), b"data")

    def test_ignore_scope(self):
        (self.d / ".skip").write_bytes(b"file\n")
        self.tar("-cf", "a", "--exclude-ignore-recursive=.skip", "d", "d/file")
        self.assertEqual(self.tar("-tf", "a").stdout, b"d/\nd/.skip\nd/file\n")

    def test_ignore_patterns(self):
        (self.d / "s/t").mkdir(parents=True)
        names = ["g", "s/", "s/g", "s/t/", "s/t/f", "s/t/g"]
        for name in names:
            if not name.endswith("/"):
                (self.d / name).touch()
        # GNU tar 1.35 matches slash patterns from the start of the operand.
        for option, file, pattern, omitted in [
            ("--exclude-ignore=.skip", ".skip", "g", {"g", "s/g", "s/t/g"}),
            ("--exclude-ignore=.skip", ".skip", "t", {"s/t/", "s/t/f", "s/t/g"}),
            ("--exclude-ignore=.skip", ".skip", "s/g", set()),
            ("--exclude-ignore-recursive=.skip", ".skip", "s/g", set()),
            ("--exclude-ignore=.skip", ".skip", "*/g", {"g"}),
            ("--exclude-ignore-recursive=.skip", ".skip", "d/s/g", {"s/g"}),
            ("--exclude-vcs-ignores", ".gitignore", "s/t", set()),
            ("--exclude-vcs-ignores", ".cvsignore", "g", {"g", "s/g", "s/t/g"}),
        ]:
            with self.subTest(option=option, file=file, pattern=pattern):
                (self.d / file).write_text(pattern + "\n")
                self.tar("-cf", "a", "--sort=name", option, "d")
                (self.d / file).unlink()
                expected = ["d/", "d/" + file, "d/file"]
                expected.extend("d/" + name for name in names if name not in omitted)
                self.assertEqual(self.tar("-tf", "a").stdout.decode().splitlines(), expected)

    def test_unreadable_directory(self):
        # Run as an unprivileged owner so mode 000 denies directory access.
        locked = self.d / "x"
        locked.mkdir()
        (locked / "b").touch()
        self.addCleanup(locked.chmod, 0o700)
        locked.chmod(0)
        p = self.tar("-cf", "a", "--sort=name", "--ignore-failed-read", "d")
        self.assertEqual(p.stderr, b"tar: d/x: Warning: Cannot open: Permission denied\n")
        self.assertEqual(self.tar("-tf", "a").stdout, b"d/\nd/file\n")

    def test_snapshot(self):
        snap = self.root / "snap"
        m = self.d.stat()
        for flags, expected in [
            (["--no-check-device"], b"d/\n"),
            (["--no-check-device", "--check-device"], b"d/\nd/file\n"),
            (["--level=0"], b"d/\nd/file\n"),
        ]:
            # GNU snapshot format 0. A future cutoff makes this independent
            # of the filesystem's timestamp resolution.
            dev = m.st_dev if flags == ["--level=0"] else m.st_dev ^ 1
            snap.write_bytes(f"4102444800\n{dev} {m.st_ino} d\n".encode())
            self.tar("-cf", "a", "-g", "snap", *flags, "d")
            self.assertEqual(self.tar("-tf", "a").stdout, expected)
            self.assertIn(b"\0" + str(m.st_dev).encode() + b"\0", snap.read_bytes())

    def test_verify_reads_payload(self):
        p = self.tar("-cf", "a", "--verify", "--checkpoint=1",
                     "--checkpoint-action=exec=printf edit > d/file", "d/file", status=1)
        self.assertIn(b"d/file: Contents differ", p.stdout)

    def test_map_bytes(self):
        (self.root / "map").write_bytes(b"+%d 'a\xff b:47' # translated\n" % os.getuid())
        header = self.tar("-cf", "-", "--owner-map=map", "d/file").stdout
        self.assertEqual(header[265:270], b"a\xff b\0")
        self.assertEqual(int(header[108:115], 8), 47)


if __name__ == "__main__":
    unittest.main()
