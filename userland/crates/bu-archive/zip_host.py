"""Run with the path to the workspace unzip. Build independent APPNOTE records."""
import json
import os
from pathlib import Path
import pty
from struct import pack
import subprocess
import sys
import tempfile
import unittest
import zlib

BIN = Path(sys.argv.pop(1)).resolve()
SUITE = Path(__file__).resolve().parents[2] / 'unzip/suite'


def crc(data):
    # RFC 1952 section 8, reflected IEEE CRC-32.
    value = 0xffffffff
    for byte in data:
        value ^= byte
        for _ in range(8):
            value = (value >> 1) ^ (0xedb88320 if value & 1 else 0)
    return value ^ 0xffffffff


def archive(*members, wide=False, duplicate=False):
    # APPNOTE 4.3.7–16, 4.4, and 4.5.3. Fixed DOS date 2000-01-01.
    body = central = b''
    for name, data, mode in members:
        extra = pack('<HHQQ', 1, 16, len(data), len(data)) if wide else b''
        size = 0xffffffff if wide else len(data)
        fields = pack('<5H3I2H', 45 if wide else 20, 0, 0, 0, 0x2821,
                      crc(data), size, size, len(name), len(extra))
        central += b'PK\1\2\x1e\3' + fields + pack('<3H2I', 0, 0, 0, mode << 16,
                                                   len(body)) + name + extra
        body += b'PK\3\4' + fields + name + extra + data
    if duplicate:
        central *= 2
    count = len(members) + int(duplicate)
    end = b''
    if wide:
        end = b'PK\6\6' + pack('<Q2H2I4Q', 44, 45, 45, 0, 0, count, count, len(central), len(body))
        end += b'PK\6\7' + pack('<IQI', 0, len(body) + len(central), 1)
        count = 0xffff
    return body + central + end + b'PK\5\6' + pack(
        '<4H2IH', 0, 0, count, count, 0xffffffff if wide else len(central),
        0xffffffff if wide else len(body), 0)


def index(members, comment=b''):
    """An archive of deflated members (name, mode, data, size to claim)."""
    body, central = bytearray(), bytearray()
    for name, mode, data, size in members:
        packer = zlib.compressobj(wbits=-15)
        packed = packer.compress(data) + packer.flush()
        fields = pack('<5H3I2H', 20, 0, 8, 0, 0x2821, crc(data) if len(data) < 9 else 0,
                      len(packed), size, len(name), 0)
        central += b'PK\1\2\x1e\3' + fields + pack('<3H2I', len(comment), 0, 0, mode << 16,
                                                   len(body)) + name + comment
        body += b'PK\3\4' + fields + name + packed
    count = len(members) & 0xffff
    return bytes(body + central) + b'PK\5\6' + pack(
        '<4H2IH', 0, 0, count, count, len(central), len(body), 0)


def example(name):
    entry = json.loads((SUITE / f'fixtures/{name}.json').read_text())['entries'][0]
    return bytes.fromhex(entry['hex'])


class Zip(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / 'out'
        self.root.mkdir()
        self.guard = self.root.parent / 'guard'
        self.guard.write_bytes(b'keep')

    def run_zip(self, data, *args, after=(), status=2, reason=None):
        name = b'input.zip'
        (self.root / os.fsdecode(name)).write_bytes(data)
        p = subprocess.run([BIN, *args, name, *after], cwd=self.root, input=b'',
                           capture_output=True, timeout=5)
        self.assertEqual(self.guard.read_bytes(), b'keep')
        self.assertEqual(p.returncode, status, (args, p.stderr))
        if reason:
            self.assertIn(reason, p.stderr)
        return p.stdout

    def test_exclusion_is_not_a_selection(self):
        keep = self.root / 'keep.txt'
        keep.write_bytes(b'local edits')
        data = archive((b'keep.txt', b'archived', 0o100644),
                       (b'-x', b'literal', 0o100644))
        self.run_zip(data, '-o', after=('-x', 'keep.txt'), status=0)
        self.assertEqual(keep.read_bytes(), b'local edits')
        self.assertEqual((self.root / '-x').read_bytes(), b'literal')
        self.run_zip(data, after=('-d', 'out', '--', '-x'), status=0)
        self.assertEqual((self.root / 'out/-x').read_bytes(), b'literal')
        self.assertFalse((self.root / 'out/keep.txt').exists())

    def test_zip64_and_bytes(self):
        data = archive((b'd/a\xff', b'\0\xff', 0o106755), wide=True)
        self.assertEqual(self.run_zip(data, '-p', status=0), b'\0\xff')
        self.assertIn(b'd/a\xff', self.run_zip(data, '-l', status=0))
        # APFS rejects non-UTF-8 paths. The native tree case runs on Breenix.
        data = archive((b'd/a', b'\0\xff', 0o106755), wide=True)
        self.run_zip(data, '-q', status=0)
        leaf = self.root / 'd/a'
        self.assertEqual(leaf.read_bytes(), b'\0\xff')
        self.assertEqual(leaf.stat().st_mode & 0o7777, 0o755)
        self.run_zip(data[:-98] + data[-97:], '-l')

    def test_paths_and_links(self):
        for name, status in [(b'../guard', 0), (os.fsencode(self.guard), 1),
                             (b'd/../../guard', 0), (b'bad\0name', 0)]:
            self.run_zip(archive((name, b'bad', 0o100600)), '-qo', status=status)
        self.assertEqual((self.root / 'd/guard').read_bytes(), b'bad')
        self.assertEqual((self.root / 'bad').read_bytes(), b'bad')
        self.run_zip(archive((b'via', b'..', 0o120777),
                             (b'via/guard', b'bad', 0o100600)), '-qo',
                     reason=b'exists but is not directory')
        self.assertEqual(os.readlink(self.root / 'via'), '..')
        # One that was there before is the user's own.
        (self.root / 'mine').symlink_to('d')
        self.run_zip(archive((b'mine/file', b'new', 0o100600)), '-qo', status=0)
        self.assertEqual((self.root / 'd/file').read_bytes(), b'new')
        self.run_zip(archive((b'normal', b'text', 0o100644),
                             (b'link', b'normal', 0o120777)), '-q', status=0)
        self.assertEqual(os.readlink(self.root / 'link'), 'normal')

    def test_broken_link_leaves_the_rest(self):
        # Both headers of the first link say deflate, and its data is not.
        data = bytearray(archive((b'broken', b'\xff' * 4, 0o120777),
                                 (b'file', b'text', 0o100644),
                                 (b'link', b'file', 0o120777)))
        data[8] = data[data.index(b'PK\1\2') + 10] = 8
        for quiet in [(), ('-q',)]:
            out = self.root / f'out{len(quiet)}'
            self.run_zip(data, *quiet, after=('-d', out.name),
                         reason=b'invalid compressed data to inflate')
            self.assertEqual((out / 'file').read_bytes(), b'text')
            self.assertEqual(os.readlink(out / 'link'), 'file')
            self.assertFalse(os.path.lexists(out / 'broken'))

    def test_replace_is_atomic(self):
        file = self.root / 'file'
        os.link(self.guard, file)
        good = archive((b'file', b'new', 0o100644))
        self.run_zip(good, '-q', status=1, reason=b'replace file?')
        bad = good.replace(b'new', b'old')
        self.run_zip(bad, '-qo', reason=b'CRC')
        self.assertTrue(file.samefile(self.guard))
        self.assertEqual(len(list(self.root.iterdir())), 2)
        self.run_zip(good, '-qo', status=0)
        self.assertEqual(file.read_bytes(), b'new')
        file.unlink()
        file.symlink_to('../guard')
        self.run_zip(good, '-qo', status=0)
        self.assertFalse(file.is_symlink())

    def test_overlap_and_disagreement(self):
        file = (b'entry', b'text', 0o100644)
        self.run_zip(archive(file, duplicate=True), '-qo', status=12, reason=b'overlap')
        data = archive(file)
        # The name in the directory counts.
        self.run_zip(data.replace(b'entry', b'other', 1), '-qo', status=1, reason=b'other')
        self.assertTrue((self.root / 'entry').exists())
        self.assertFalse((self.root / 'other').exists())

    def test_limits(self):
        text = [(b'%d' % i, 0o100644, b'', 0) for i in range(131073)]
        self.run_zip(index(text), '-l', reason=b'over 131072 members')
        self.run_zip(index(text[:300], bytes(60000)), '-l', reason=b'over 16 MiB')
        # Five sizes of nearly 4 GiB are too much, but four of them are not.
        bomb = index([(b'%d' % i, 0o100644, b'x', 0xfffffff0) for i in range(5)])
        self.run_zip(bomb, '-l', status=0)
        self.run_zip(bomb, '-qo', reason=b'over 16 GiB')
        self.assertFalse((self.root / '0').exists())
        self.run_zip(bomb, '-qo', after=['-x', '4'], reason=b'as the archive says')
        # No system makes links to names this long, so there are only messages.
        target = b'./' * 2048
        links = [(b'%d' % i, 0o120777, target, len(target)) for i in range(16385)]
        self.run_zip(index(links), '-q', status=50, reason=b'links have over 64 MiB')

    def test_names_send_no_commands(self):
        data = archive((b'entry\xc2\x9b2J', b'text', 0o100644))
        (self.root / 'input.zip').write_bytes(data.replace(b'entry', b'other', 1))
        ours, theirs = pty.openpty()
        subprocess.run([BIN, '-p', 'input.zip'], cwd=self.root, stdout=subprocess.DEVNULL,
                       stderr=theirs, timeout=5)
        told = os.read(ours, 4096)
        os.close(theirs)
        os.close(ours)
        self.assertIn(b'mismatching', told)
        self.assertNotIn(b'\xc2\x9b', told)

    def test_descriptors_and_bounds(self):
        data = example('zip64')
        pos = data.index(b'PK\7\10')
        # Omit the optional signature and adjust the EOCD directory offset.
        unsigned = data[:pos] + data[pos+4:-6] + pack('<I', data.index(b'PK\1\2') - 4) + b'\0\0'
        self.assertEqual(self.run_zip(unsigned, '-p', status=0), b'Breenix\0\xff\n' * 64)
        # The directory has the checksum too, and that is the one that counts.
        self.run_zip(data[:pos+4] + bytes(4) + data[pos+8:], '-p', status=0)
        for declared in (1, 641):
            altered = bytearray(data)
            altered[pos+16:pos+24] = pack('<Q', declared)
            start = data.index(b'PK\1\2') + 24
            altered[start:start+4] = pack('<I', declared)
            self.run_zip(altered, '-qo', reason=b'bytes, as the archive says')
        self.assertFalse((self.root / '-').exists())
        wide = archive((b'a', b'x', 0o100600), wide=True)
        self.run_zip(wide.replace(pack('<QQ', 1, 1), pack('<QQ', 1 << 62, 1 << 62)), '-p', status=12)


if __name__ == '__main__':
    unittest.main()
