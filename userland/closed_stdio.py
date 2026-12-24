"""Run against a directory of built commands. Expected bytes from bcapture
(diffutils 3.8 and the pinned coreutils release), closing the fd just before exec.
The suite's stdout_closed pipe still has an open fd, so cannot test startup.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


FIND = (b"find: 'standard output': Bad file descriptor\n"
        b"find: write error: Bad file descriptor\n")


def archive(name, data):
    """A ustar archive of one file."""
    fields = [name.ljust(100, b"\0"), b"0000644\0", b"0000000\0", b"0000000\0",
              b"%011o\0" % len(data), b"%011o\0" % 0, b" " * 8, b"0", b"\0" * 100,
              b"ustar\00000"]
    header = bytearray(b"".join(fields).ljust(512, b"\0"))
    header[148:156] = b"%06o\0 " % sum(header)
    return bytes(header) + data.ljust(512, b"\0") + b"\0" * 1024


def check(root, binaries):
    (root / "a").write_bytes(b"1\n")
    (root / "b").write_bytes(b"2\n")
    (root / "sum").write_bytes(b"1+1\n")
    (root / "archive").write_bytes(archive(b"a", b"1\n"))
    cases = [
        (["cmp", "a", "b"], 1, 1, b""),
        (["diff", "a", "b"], 1, 2, b"diff: standard output: Bad file descriptor\n"),
        (["cat", "a"], 1, 1, b"cat: standard output: Bad file descriptor\n"),
        (["echo", "x"], 1, 1, b"echo: write error: Bad file descriptor\n"),
        (["env", binaries / "echo", "x"], 1, 1, b"echo: write error: Bad file descriptor\n"),
        (["sort", "a"], 1, 2,
         b"sort: fflush failed: 'standard output': Bad file descriptor\nsort: write error\n"),
        (["cat"], 0, 1,
         b"cat: -: Bad file descriptor\ncat: closing standard input: Bad file descriptor\n"),
        (["m4", "a"], 1, 1, b"m4: write error: Bad file descriptor\n"),
        (["find", "a"], 1, 1, FIND),
        (["find", "a", "-printf", "x"], 1, 1, FIND),
        (["bc", "sum"], 1, 1, b"dc: could not write output file: Bad file descriptor\n"),
        (["dc", "-e", "1p"], 1, 1, b"dc: error writing to stdout: Bad file descriptor\n"),
        (["dc", "-e", "[a]P"], 1, 1, b"dc: could not write output file: Bad file descriptor\n"),
        (["diff3", "a", "b", "a"], 1, 2, b"diff3: standard output: Bad file descriptor\n"),
        (["head", "a"], 1, 1, b"head: write error: Bad file descriptor\n"),
        (["iconv", "a"], 1, 1, b"iconv: conversion stopped due to problem in writing the output: "
         b"Bad file descriptor\n"),
        (["yes"], 1, 1, b"yes: standard output: Bad file descriptor\n"),
        (["tar", "-tf", "archive"], 1, 2, b"tar: stdout: write error\n"),
    ]
    failures = 0
    for argv, fd, status, error in cases:
        env = dict(os.environ, LC_ALL="C")
        result = subprocess.run([binaries / argv[0], *argv[1:]], cwd=root, env=env,
                                capture_output=True, preexec_fn=lambda: os.close(fd))
        actual = result.returncode, result.stdout, result.stderr
        print(argv, "closed", fd, actual)
        failures += actual != (status, b"", error)
    return failures


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        sys.exit(check(Path(work), Path(sys.argv[1]).resolve()))
