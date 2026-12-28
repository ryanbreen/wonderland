#!/usr/bin/env python3
"""What a recorded case cannot hold of sort, shuf, and split: memory, signals, and large input.

Run by itself, this file is also the compressor that sort starts in one of the tests.
"""
import os
from pathlib import Path
import platform
import shlex
import signal
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
# Linux has one kind of program, which is static.
STATIC = f"{platform.machine()}-unknown-linux-musl" if sys.platform == "linux" else ""
TARGET = ["--target", STATIC, "--config", ROOT / ".cargo/static.toml"] if STATIC else []
binary = ROOT / "userland/target" / STATIC / "debug"
# Cargo starts programs with this command where it is set: some Macs run them in a machine of their own.
RUNNER = shlex.split(os.environ.get("CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER", "")) if sys.platform == "darwin" else []


def setUpModule():
    if "STREAM_TESTS_BUILT" in os.environ:
        return
    subprocess.run(
        ["cargo", "build", "--manifest-path", ROOT / "userland/Cargo.toml", "--locked",
         "--quiet", "--target-dir", ROOT / "userland/target", *TARGET, "-p", "sort", "-p", "shuf", "-p", "split"],
        check=True, timeout=600)


class InRunner(unittest.TestCase):
    """These tests watch the programs' memory and signals, so the tests go to the runner with them."""

    def test_all(self):
        done = subprocess.run([*RUNNER, "python3", __file__], env={**os.environ, "STREAM_TESTS_BUILT": "1"})
        self.assertEqual(done.returncode, 0)


def load_tests(loader, tests, pattern):
    return loader.loadTestsFromTestCase(InRunner if RUNNER else StreamTests)


class StreamTests(unittest.TestCase):
    def test_redirected_chunk_uses_remaining_file_length(self):
        with tempfile.TemporaryFile() as source:
            source.write(b"skip")
            source.truncate(4 + 64 * 1024 * 1024)
            source.seek(4)
            with subprocess.Popen(
                [binary / "split", "-n1/4", "-"], stdin=source, stdout=subprocess.PIPE,
            ) as child:
                size = sum(len(block) for block in iter(lambda: child.stdout.read(65536), b""))
                _, status, usage = os.wait4(child.pid, 0)
                child.returncode = os.waitstatus_to_exitcode(status)
                self.assertEqual(child.returncode, 0)
                self.assertEqual(size, 16 * 1024 * 1024)
                rss = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
                self.assertLess(rss, 32 * 1024 * 1024)

    def test_round_robin_stops_after_last_filter(self):
        # Keep stdin open. Both filters exit after one line and the remaining
        # data exceeds the pipe buffers, forcing a write to each closed pipe.
        with subprocess.Popen(
            [binary / "split", "-n", "r/2", "--filter=head -n1"],
            env=dict(os.environ, SHELL="/bin/sh"),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        ) as child:
            try:
                child.stdin.write(b"a\nb\n" + b"x\n" * 524288)
                child.stdin.flush()
            except BrokenPipeError:
                pass
            try:
                self.assertEqual(child.wait(timeout=3), 0)
            finally:
                child.stdin.close()
            self.assertEqual(sorted(child.stdout.readlines()), [b"a\n", b"b\n"])

    def test_ignored_hangup_during_spill(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            os.mkfifo(root / "release")
            compressor = root / "compress"
            # The first run that sort compresses waits for the release.
            compressor.write_text(
                '#!/bin/sh\n[ "$#" = 0 ] && mkdir first 2>/dev/null && '
                '{ echo ready >&2; cat release >/dev/null; }\ncat\n'
            )
            compressor.chmod(0o700)
            with subprocess.Popen(
                [binary / "sort", "-S1b", "-T.", f"--compress-program={compressor}"],
                cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                preexec_fn=lambda: signal.signal(signal.SIGHUP, signal.SIG_IGN),
            ) as child:
                child.stdin.write(b"b\na\n")
                child.stdin.close()
                self.assertEqual(child.stderr.readline(), b"ready\n")
                with (root / "release").open("wb"):
                    child.send_signal(signal.SIGHUP)
                self.assertEqual(child.wait(), 0)
                self.assertEqual(child.stdout.read(), b"a\nb\n")
                self.assertEqual(list(root.glob("sort-*")), [])

    def test_signal_during_second_spill(self):
        for sig in (signal.SIGTERM, signal.SIGQUIT, signal.SIGALRM, signal.SIGXCPU, signal.SIGXFSZ):
            with self.subTest(signal=sig):
                self.signal_during_spill(sig)

    def signal_during_spill(self, sig):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            os.mkfifo(root / "release")
            with subprocess.Popen(
                [binary / "sort", "-S1b", "-T.", f"--compress-program={Path(__file__).resolve()}"],
                cwd=root, stdin=subprocess.PIPE, stderr=subprocess.PIPE,
                env={**os.environ, "SPILL_COMPRESSOR": "1"},
                # The background jobs of a shell ignore some signals, and hand that on.
                preexec_fn=lambda: signal.signal(sig, signal.SIG_DFL),
            ) as child:
                child.stdin.write(b"b\na\n")
                child.stdin.close()
                self.assertEqual(child.stderr.readline(), b"spilling\n")
                with (root / "release").open("wb"):
                    child.send_signal(sig)
                    self.assertEqual(child.wait(), -sig)
                self.assertEqual(list(root.glob("sort-*")), [])

    def test_failed_draw_preserves_input(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            data = b"a\nb\nc\n"
            (root / "data").write_bytes(data)
            (root / "seed").write_bytes(b"")
            result = subprocess.run([binary / "shuf", "--random-source=seed", "-o", "data", "data"],
                                    cwd=root, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual((root / "data").read_bytes(), data)

    def test_missing_compressor_is_an_error(self):
        with tempfile.TemporaryDirectory() as directory:
            result = subprocess.run([binary / "sort", "-S1b", "-T.", "--compress-program=./missing"],
                                    cwd=directory, input=b"b\na\n", capture_output=True)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertEqual(result.stdout, b"")
            self.assertIn(b"missing", result.stderr)
            self.assertEqual(list(Path(directory).iterdir()), [])

    def test_short_seed_for_regular_file(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "seed").write_bytes(bytes(16))
            (root / "data").write_bytes(b"".join(f"{i}\n".encode() for i in range(1000)))
            result = subprocess.check_output(
                [binary / "shuf", "-n5", "--random-source=seed", "data"], cwd=root,
            )
            self.assertEqual(result, b"0\n1\n2\n3\n4\n")

    def test_three_from_stream(self):
        # 64 MiB through a pipe. Each input record identifies its position.
        with subprocess.Popen(
            [binary / "shuf", "-n", "3", "--random-source=/dev/zero"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        ) as child:
            for i in range(65536):
                child.stdin.write(f"{i:01023d}\n".encode())
            child.stdin.close()
            output = child.stdout.read()
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
            self.assertEqual(child.returncode, 0)
            rss = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
            self.assertLess(rss, 32 * 1024 * 1024)
            self.assertEqual(list(map(int, output.splitlines())), [65535, 1, 2])


if __name__ == "__main__":
    if os.environ.get("SPILL_COMPRESSOR") == "1":
        # As sort's compressor, hold the second run open until the test reaps sort.
        if len(list(Path.cwd().glob("sort-*"))) == 2:
            print("spilling", file=sys.stderr, flush=True)
            with open("release", "rb") as gate:
                gate.read()
        else:
            sys.stdout.buffer.write(sys.stdin.buffer.read())
    else:
        unittest.main()
