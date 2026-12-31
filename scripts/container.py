#!/usr/bin/env python3
"""The Debian container with every command: what it lacks, and a trial of it.

    python3 scripts/container.py check            # which commands container/ does not place
    python3 scripts/container.py names NAME...    # find out what debian-NAME needs, and write it down
    python3 scripts/container.py trial [FOLDER]   # build the image, and run each demo once

`check` takes a moment and needs no Docker, and scripts/check.py runs it too. A new command needs a
row in container/starters.tsv. `names` tries Debian's program in a container with the originals, and
writes the row. If Debian has no such program, container/names.py has to say why. Without a NAME, it
tries all of them again, which takes minutes.

`trial` builds the image as wonderland-debian:trial, or as --tag says. FOLDER is what
`sh scripts/install.sh --privileged --original-names FOLDER` made for Linux, and without it the
commands are compiled in Docker.
"""

import argparse
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "container"))
sys.dont_write_bytecode = True

import install  # noqa: E402

TABLE = ROOT / "container/starters.tsv"
KINDS = ("link", "name", "path", "fixed", "none")
HEAD = """\
# Every command of the image, and how debian-NAME starts Debian's. `python3 scripts/container.py names NAME` writes it.
# NAME, what it needs, and what showed it: link (a link is enough), name, path (which is both), fixed (it starts
# others by their full path, which no starter helps), or none (Debian has no such program, and why)
"""
DEMOS = ("squeeze", "fetch", "fetch nginx", "steps", "search", "terminal", "hosts")


def names():
    return install.commands(ROOT / "README.md", ROOT / "userland/names.tsv")


def check(problems):
    """Add a line to `problems` for each command that the recipe of the image does not know, and for a wrong count."""
    rows, known = install.starters(TABLE), set(names())
    second = [line.split("\t") for line in (ROOT / "userland/names.tsv").read_text(encoding="utf-8").splitlines()]
    behind = {row[2] for row in second if row[0] in ("link", "original")}
    programs = [line for line in (ROOT / "userland/core.tsv").read_text(encoding="utf-8").splitlines()
                if line and "/" not in line and not line.startswith("#")]
    for name in programs:
        if name not in known | behind:
            problems.append(f"README.md: the tables of commands lack {name}")
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    listed = set(re.findall(r"\[`([^`]+)`\]\(docs/commands/", readme.split("\n## Every command\n")[1].split("\n## ")[0]))
    count = int(re.search(r"\*\*(\d+) commands\.\*\*", readme)[1])
    if len(listed) != count:
        problems.append(f"README.md: it says {count} commands, and its tables have {len(listed)}")
    for name in sorted(known - set(rows) - set(install.LEFT_OUT)):
        problems.append(f"container/starters.tsv: no row for {name} (python3 scripts/container.py names {name})")
    for name in sorted(set(rows) - known | set(rows) & set(install.LEFT_OUT)):
        problems.append(f"container/starters.tsv: {name} is no command of the image")
    for name, kind in rows.items():
        if kind not in KINDS:
            problems.append(f"container/starters.tsv: {name} says {kind}")


def docker(*words, **options):
    return subprocess.run(["docker", *words], **options)


def write_names(chosen):
    """Run names.py where the originals are, and put its rows in the table."""
    image = "wonderland-debian-originals"
    docker("build", "--target", "originals", "-t", image, "-f", "container/Dockerfile", ".", cwd=ROOT, check=True)
    line = ("ln -s /src/README.md /src/userland/names.tsv /build/ && ln -s /src/userland/man/pages /build/man && "
            "exec python3 -B /src/container/names.py \"$@\"")
    ran = docker("run", "--rm", "--init", "-v", f"{ROOT}:/src:ro", image, "sh", "-c", line, "names", *chosen,
                 stdout=subprocess.PIPE, text=True)
    old = [row for row in TABLE.read_text(encoding="utf-8").splitlines() if row and not row.startswith("#")]
    rows = {row.split("\t")[0]: row for row in old if chosen}
    rows.update((row.split("\t")[0], row) for row in ran.stdout.splitlines())
    if ran.returncode:
        sys.exit(ran.returncode)
    TABLE.write_text(HEAD + "".join(f"{rows[name]}\n" for name in sorted(rows)), encoding="utf-8")


def trial(folder, tag):
    """Build the image, and run every demo once. Returns whether all went well."""
    context = ["--build-context", f"wonderland={folder}"] if folder else []
    started = time.monotonic()
    docker("build", *context, "-t", tag, "-f", "container/Dockerfile", ".", cwd=ROOT, check=True)
    print(f"container: built {tag} in {time.monotonic() - started:.0f} seconds")
    failed = []

    def ran(name, words, **options):
        started = time.monotonic()
        with tempfile.TemporaryFile("w+") as said:
            status = docker(*words, stdin=subprocess.DEVNULL, stdout=said, stderr=subprocess.STDOUT, **options).returncode
            print(f"container: {name}: {'ok' if status == 0 else f'FAILED ({status})'}, "
                  f"{time.monotonic() - started:.0f} seconds", flush=True)
            if status:
                failed.append(name)
                said.seek(0)
                print(said.read())

    for demo in DEMOS:
        ran(demo, ["run", "--rm", tag, *demo.split()])
    compose = ["compose", "-f", str(ROOT / "container/demos/compose.yaml")]
    environment = {**os.environ, "IMAGE": tag}
    ran("hosts in four containers", [*compose, "run", "--rm", "desk"], env=environment)
    docker(*compose, "down", "--volumes", env=environment, capture_output=True)
    docker("run", "--rm", tag, "du", "-shc", "/usr/lib/wonderland/bin", "/usr/lib/debian", "/usr")
    return not failed


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    jobs = parser.add_subparsers(dest="job", required=True)
    jobs.add_parser("check")
    jobs.add_parser("names").add_argument("name", nargs="*")
    job = jobs.add_parser("trial")
    job.add_argument("folder", nargs="?", type=Path)
    job.add_argument("--tag", default="wonderland-debian:trial")
    given = parser.parse_args()
    if given.job == "names":
        write_names(given.name)
    elif given.job == "trial":
        sys.exit(0 if trial(given.folder and given.folder.resolve(), given.tag) else 1)
    else:
        problems = []
        check(problems)
        for problem in problems:
            print(f"container: {problem}", file=sys.stderr)
        sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
