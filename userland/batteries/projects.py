#!/usr/bin/env python3
"""Build small projects twice, with the system's commands and with ours, and compare what comes out.

    python3 userland/batteries/projects.py COMMANDS [--archives FOLDER] [--work FOLDER] [NAME...]

COMMANDS is what `sh scripts/install.sh --privileged --object-tools --original-names COMMANDS` made. Run this on
Linux, as an ordinary user, in a container with a C compiler: it runs the scripts of other projects. Each tree is
unpacked at the same place, and the commands stand in one folder in front of PATH, so that only the commands differ.
An archive that is missing in FOLDER (./archives) is fetched from its project, and its checksum has to agree.

The work is done in a new folder below the one of --work (./projects-work), and nothing else there is touched. It is
removed at the end. If something differs, the logs stay beside it, and the last line says where.

The exit status is 1 if a build, a test, or an installed file differs: its name, kind, mode, links, or content.
"""
import argparse
import hashlib
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

# The address of each archive, its SHA-256, and the lines that configure, build, install, and test it.
SET = "./configure --prefix=/usr/local"
PROJECTS = {
    "zlib-1.4": (
        "https://zlib.net/zlib-1.4.tar.xz",
        "4f11c512053d7bab8d9e9b89bde3575add3e4c50a383b42ef6cb837035fc5a7c",
        (SET, "make -j4", 'make install DESTDIR="$D"', "make check")),
    "expat-2.11.0": (
        "https://github.com/libexpat/libexpat/releases/download/R_2_11_0/expat-2.11.0.tar.xz",
        "61e7614b602201c28a189dafee78f5bceaee192bbde46a930752ff09cf5542fa",
        (SET, "make -j4", 'make install-strip DESTDIR="$D"', "make check")),
    "popt-1.19": (
        "https://ftp.osuosl.org/pub/rpm/popt/releases/popt-1.x/popt-1.19.tar.gz",
        "c25a4838fc8e4c1c8aacb8bd620edb3084a3d63bf8987fdad3ca2758c63240f9",
        (SET, "make -j4", 'make install DESTDIR="$D"', "make check")),
    "lua-5.5.0": (
        "https://www.lua.org/ftp/lua-5.5.0.tar.gz",
        "57ccc32bbbd005cab75bcc52444052535af691789dba2b9016d5c50640d68b3d",
        ("true", "make -j4 linux", 'make install INSTALL_TOP="$D/usr/local"', "make test")),
}
PHASES = ("configure", "build", "install", "test")
LIMIT = 900


def archive(folder, address, digest):
    path = folder / address.rsplit("/", 1)[1]
    if not path.exists():
        folder.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(address, timeout=60) as answer:
            path.write_bytes(answer.read())
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        sys.exit(f"projects.py: {path}: the checksum is not the one of {address}")
    return path


def empty(folder):
    """A folder of this run, as new."""
    if folder.exists():
        shutil.rmtree(folder)
    folder.mkdir()


def fill(folder, commands, ours):
    """Put links to ours in the folder, or to the system's programs of the same names. sh is dash in both."""
    empty(folder)
    for program in commands.iterdir():
        other = shutil.which(program.name, path="/usr/bin:/bin:/usr/sbin:/sbin")
        # A program that the system lacks would change what a script finds.
        if other and program.name != "sh" and os.access(program, os.X_OK) and not program.is_dir():
            (folder / program.name).symlink_to(program if ours else other)
    (folder / "sh").symlink_to(folder / "dash")


def installed(top):
    found = {}
    for path in sorted(top.rglob("*")):
        info = path.lstat()
        if stat.S_ISLNK(info.st_mode):
            what = "-> " + os.readlink(path)
        elif stat.S_ISREG(info.st_mode):
            what = f"{info.st_nlink} {hashlib.sha256(path.read_bytes()).hexdigest()}"
        else:
            what = "folder"
        found[str(path.relative_to(top))] = f"{stat.filemode(info.st_mode)} {what}"
    return found


def build(name, lines, packed, side, work):
    """The exit status and time of each phase, and the installed files."""
    top, stage, logs = work / "tree", work / "stage", work / "logs"
    for folder in (top, stage):
        empty(folder)
    logs.mkdir(exist_ok=True)
    shell = str(work / "bin/sh")
    env = {"PATH": f"{work}/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin", "HOME": str(work), "LC_ALL": "C.UTF-8",
           "CONFIG_SHELL": shell, "SHELL": shell, "MAKEFLAGS": f"SHELL={shell}", "D": str(stage),
           "SOURCE_DATE_EPOCH": "1767225600"}
    subprocess.run([work / "bin/tar", "-xf", packed], cwd=top, env=env, check=True)
    ends = []
    for phase, line in zip(PHASES, lines):
        begin = time.monotonic()
        with open(logs / f"{name}.{side}.{phase}", "wb") as log:
            try:
                status = subprocess.run([shell, "-c", line], cwd=top / name, env=env, stdin=subprocess.DEVNULL,
                                        stdout=log, stderr=subprocess.STDOUT, timeout=LIMIT, check=False).returncode
            except subprocess.TimeoutExpired:
                status = "time limit"
        ends.append((status, time.monotonic() - begin))
        if status != 0 and phase != "test":
            break
    return ends, installed(stage)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("commands", type=Path)
    parser.add_argument("names", nargs="*", metavar="NAME", help=", ".join(PROJECTS))
    parser.add_argument("--archives", type=Path, default=Path("archives"))
    parser.add_argument("--work", type=Path, default=Path("projects-work"))
    args = parser.parse_args()
    if unknown := set(args.names) - set(PROJECTS):
        parser.error(f"no such project: {', '.join(sorted(unknown))}")
    args.work.mkdir(parents=True, exist_ok=True)
    # Everything happens in this folder, and its path is the same for both sides.
    work, bad = Path(tempfile.mkdtemp(prefix="run-", dir=args.work.resolve())), 1
    logs = work / "logs"
    try:
        bad = compare(args, work)
    finally:
        if bad and logs.exists():
            kept = args.work.resolve() / f"logs-{work.name}"
            logs.rename(kept)
        shutil.rmtree(work)
    print(f"{bad} of {len(args.names or PROJECTS)} projects differ." + (f" The logs are in {kept}" if bad else ""))
    return 1 if bad else 0


def compare(args, work):
    """Build each project on both sides, and print what differs. The number of those that do."""
    bad = 0
    for name in args.names or PROJECTS:
        address, digest, lines = PROJECTS[name]
        packed = archive(args.archives, address, digest).resolve()
        results = []
        for side in ("system", "ours"):
            fill(work / "bin", args.commands.resolve(), side == "ours")
            results.append(build(name, lines, packed, side, work))
        (one, files), (two, others) = results
        same = [status for status, _ in one] == [status for status, _ in two] and files == others
        print(f"{name}: {'the same' if same else 'DIFFERENT'}, {len(files)} files")
        for phase, a, b in zip(PHASES, one, two):
            print(f"  {phase:9}  exit {a[0]} {b[0]}  seconds {a[1]:.1f} {b[1]:.1f}")
        for path in sorted(files.keys() | others.keys()):
            if files.get(path) != others.get(path):
                print(f"  {path}: {files.get(path, 'missing')} | {others.get(path, 'missing')}")
        bad += not same
    return bad


if __name__ == "__main__":
    sys.exit(main())
