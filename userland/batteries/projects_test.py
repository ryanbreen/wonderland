"""Tests of projects.py with a project of two lines: it touches nothing of others, and finds a difference."""
import contextlib
import hashlib
import io
import pathlib
import shutil
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

import projects


class ProjectsTest(unittest.TestCase):
    def setUp(self):
        self.top = pathlib.Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.top)
        self.work = self.top / "work"
        # The commands are in the folder of --work, under a name that the work needs too.
        for name in ("bin", "tree", "stage", "logs"):
            (self.work / name).mkdir(parents=True)
            (self.work / name / "keep").write_text(name)
        for name in ("dash", "tar", "gzip", "cp"):
            (self.work / "bin" / name).symlink_to(shutil.which(name))
        with tarfile.open(self.top / "one-1.tar.gz", "w:gz") as packed:
            packed.addfile(tarfile.TarInfo("one-1/file"))
        self.digest = hashlib.sha256((self.top / "one-1.tar.gz").read_bytes()).hexdigest()

    def run_with(self, install, digest=None):
        before = sorted(self.top.rglob("*"))
        lines = ("true", "true", install, "true")
        known = {"one-1": ("https://name.invalid/one-1.tar.gz", digest or self.digest, lines)}
        words = ["projects.py", str(self.work / "bin"), "--archives", str(self.top), "--work", str(self.work)]
        out = io.StringIO()
        with mock.patch.dict(projects.PROJECTS, known, clear=True), mock.patch.object(sys, "argv", words):
            with contextlib.redirect_stdout(out):
                try:
                    status = projects.main()
                except SystemExit as end:
                    status = end.code
        return status, out.getvalue(), sorted(set(self.top.rglob("*")) - set(before)), before

    def test_nothing_is_left_and_nothing_is_lost(self):
        status, out, new, before = self.run_with('cp file "$D/file"')
        self.assertEqual((status, new), (0, []), out)
        self.assertEqual(sorted(self.top.rglob("*")), before)

    def test_a_difference_keeps_the_logs(self):
        # The folder in front of PATH links to COMMANDS on one side only.
        status, out, new, before = self.run_with('readlink "$(command -v cp)" > "$D/file"; echo said')
        self.assertEqual(status, 1, out)
        self.assertLessEqual(set(before), set(self.top.rglob("*")))
        logs = [path for path in new if path.is_dir()]
        self.assertEqual(len(logs), 1)
        self.assertIn(str(logs[0]), out)
        self.assertEqual((logs[0] / "one-1.ours.install").read_text(), "said\n")

    def test_a_wrong_checksum_leaves_nothing(self):
        status, _, new, _ = self.run_with("true", "0" * 64)
        self.assertIn("checksum", status)
        self.assertEqual(new, [])


if __name__ == "__main__":
    unittest.main()
