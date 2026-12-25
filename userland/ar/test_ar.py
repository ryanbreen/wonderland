"""Checks of archive edits. Set AR to the path of our built ar."""

import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest


def symbol_object():
    fixture = Path(__file__).parent / "suite/fixtures/object.json"
    return bytearray.fromhex(json.loads(fixture.read_bytes())["entries"][0]["hex"])


class Archive(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)

    def ar(self, *args):
        return subprocess.check_output([Path(os.environ["AR"]).resolve(), *args], cwd=self.root)

    def test_replace_each_original_once(self):
        for directory in ("one", "two"):
            (self.root / directory).mkdir()
            (self.root / directory / "util.o").write_bytes(directory.encode())
        for initial in range(3):
            archive = f"lib{initial}.a"
            if initial:
                self.ar("qc", archive, *(["two/util.o"] * initial))
            self.ar("rc", archive, "one/util.o", "two/util.o")
            with self.subTest(initial=initial):
                self.assertEqual(self.ar("p", archive), b"onetwo")

    def test_extended_section_count(self):
        obj = symbol_object()
        # ELF64 gABI chapter 4. Extend the directory with null sections.
        count = 0xff00
        directory, = struct.unpack_from("<Q", obj, 40)
        struct.pack_into("<H", obj, 60, 0)
        struct.pack_into("<Q", obj, directory + 32, count)
        obj.extend(bytes(directory + count * 64 - len(obj)))
        (self.root / "large.o").write_bytes(obj)
        self.ar("rcs", "lib.a", "large.o")
        archive = (self.root / "lib.a").read_bytes()
        self.assertEqual(struct.unpack_from(">III", archive, 68), (2, 92, 92))
        self.assertEqual(archive[80:92], b"entry\0other\0")

    def test_linked_archive(self):
        (self.root / "a").write_bytes(b"first")
        (self.root / "c").write_bytes(b"second")
        for kind in ("symlink", "hardlink"):
            with self.subTest(kind=kind):
                real = self.root / f"{kind}.a"
                self.ar("rc", real, "a")
                link = self.root / kind
                if kind == "symlink":
                    link.symlink_to(real.name)
                else:
                    os.link(real, link)
                self.ar("rc", link, "c")
                self.assertTrue(link.samefile(real))
                self.assertEqual(link.is_symlink(), kind == "symlink")
                self.assertEqual(self.ar("p", real), b"firstsecond")
                self.ar("d", link, "a", "c")
                self.assertEqual(real.read_bytes(), b"!<arch>\n")

    def fails(self, *args, script=None):
        run = subprocess.run([Path(os.environ["AR"]).resolve(), *args], cwd=self.root,
                             input=script, capture_output=True)
        self.assertNotEqual(run.returncode, 0)
        return run.stdout, run.stderr

    def test_archive_that_is_cut(self):
        for name in "ab":
            (self.root / name).write_text(name * 3 + "\n")
        self.ar("rc", "l.a", "a", "b")
        whole = (self.root / "l.a").read_bytes()
        # In the second header, and in its data.
        for size, names in ((100, b"a\n"), (134, b"a\nb\n")):
            (self.root / "cut.a").write_bytes(whole[:size])
            with self.subTest(size=size):
                (self.root / "a").unlink()
                self.assertEqual(self.fails("t", "cut.a")[0], names)
                self.assertTrue(self.fails("p", "cut.a")[0].startswith(b"aaa\n"))
                self.assertIn(b"cut.a: ", self.fails("x", "cut.a")[1])
                self.assertEqual((self.root / "a").read_text(), "aaa\n")
                self.assertEqual((self.root / "b").read_text(), "bbb\n")
                # Nothing is written from it.
                self.fails("r", "cut.a", "a")
                self.fails("-M", script=b"CREATE new.a\nADDLIB cut.a\nSAVE\n")
                self.assertEqual((self.root / "cut.a").read_bytes(), whole[:size])
                self.assertFalse((self.root / "new.a").exists())

    @unittest.skipIf(os.geteuid() == 0, "root may write to it")
    def test_archive_that_may_not_be_written_to(self):
        (self.root / "a").write_text("a")
        self.ar("rc", "l.a", "a")
        (self.root / "l.a").chmod(0o444)
        whole = (self.root / "l.a").read_bytes()
        self.assertEqual(self.fails("d", "l.a", "a")[1], b"ar: l.a: Permission denied\n")
        self.assertEqual((self.root / "l.a").read_bytes(), whole)

    def test_script_with_a_thin_archive_whose_files_changed(self):
        # GNU ar cuts a file that has grown, and loses what follows one that has shrunk.
        for size in (0, 1, 3, 6, 7):
            (self.root / "m").write_text("abc")
            (self.root / "n").write_text("next\n")
            (self.root / "t.a").unlink(missing_ok=True)
            self.ar("rcT", "t.a", "m", "n")
            (self.root / "m").write_text("defghij"[:size])
            whole = b"defghij"[:size]
            with self.subTest(size=size):
                self.assertEqual(self.ar("p", "t.a", "m"), whole)
                for script in ("CREATE o.a\nADDLIB t.a\nSAVE\n", "OPEN t.a\nSAVE\n"):
                    run = subprocess.run(
                        [Path(os.environ["AR"]).resolve(), "-M", "--thin"],
                        cwd=self.root, input=script.encode(), capture_output=True,
                    )
                    self.assertEqual((run.returncode, run.stderr), (0, b""))
                    made = script.split()[1]
                    self.assertTrue((self.root / made).read_bytes().startswith(b"!<arch>\n"))
                    self.assertEqual(self.ar("p", made, "m"), whole)
                    self.assertEqual(self.ar("p", made, "n"), b"next\n")

    def test_script_that_stops(self):
        for name in "ab":
            (self.root / name).write_text(name)
        self.ar("rc", "l.a", "a")
        whole = (self.root / "l.a").read_bytes()
        script = b"OPEN l.a\nADDMOD b\nLIST\nADDMOD a list\nSAVE\n"
        out, err = self.fails("-M", script=script)
        self.assertTrue(out.startswith(b"Current open archive is l.a\nb\nrw-r--r-- "))
        self.assertEqual(err, b"ar: Syntax error in archive script, line 4\n")
        self.assertEqual((self.root / "l.a").read_bytes(), whole)
        self.assertEqual(sorted(p.name for p in self.root.iterdir()), ["a", "b", "l.a"])

    def test_large_symbol_tables(self):
        for count, copies in ((5200, 1), (2600, 2)):
            with self.subTest(count=count):
                obj = symbol_object()
                # Extend the fixture's linked string and symbol tables,
                # retaining its original symbols and relocation indices.
                directory, = struct.unpack_from("<Q", obj, 40)
                strings = directory + 64 + 24
                symbols = directory + 4 * 64 + 24
                start, size = struct.unpack_from("<QQ", obj, strings)
                names = obj[start:start + size]
                start, size = struct.unpack_from("<QQ", obj, symbols)
                entries = obj[start:start + size]
                for i in range(count):
                    entries.extend(struct.pack("<IBBHQQ", len(names), 0x10, 0, 2, 0, 0))
                    names.extend(f"{i:01024d}\0".encode())
                struct.pack_into("<QQ", obj, symbols, len(obj), len(entries))
                obj.extend(entries)
                struct.pack_into("<QQ", obj, strings, len(obj), len(names))
                obj.extend(names)
                (self.root / "big.o").write_bytes(obj)
                archive = self.root / f"lib{count}.a"
                self.ar("rcs", archive, *(["big.o"] * copies))
                data = archive.read_bytes()
                total = copies * (count + 2)
                self.assertEqual(struct.unpack_from(">I", data, 68)[0], total)
                last = 68 + int(data[56:66])
                self.assertEqual(data[last-1025:last], names[-1025:])

    def test_large_member_directory(self):
        def header(name, size):
            return f"{name:<16}{'':32}{size:<10}`\n".encode()

        count = 65537
        names = b"".join(f"{i:064d}/\n".encode() for i in range(count))
        archive = self.root / "many.a"
        with archive.open("wb") as out:
            out.write(b"!<arch>\n" + header("//", len(names)) + names)
            for i in range(count):
                out.write(header(f"/{i * 66}", 0))
        self.ar("s", archive)
        self.assertEqual(self.ar("t", archive), names.replace(b"/\n", b"\n"))


if __name__ == "__main__":
    unittest.main()
