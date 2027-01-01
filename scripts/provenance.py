#!/usr/bin/env python3
"""Write PROVENANCE.md from the history of the Breenix repository.

    python3 scripts/provenance.py BREENIX S > PROVENANCE.md
    python3 scripts/provenance.py --check BREENIX S

BREENIX is a clone of https://github.com/ryanbreen/breenix that holds commit S, the
Breenix commit this repository's first commit was taken from. The rows are the command
packages and shared crates of userland/Cargo.toml at this repository's first commit,
then libs/libvt, tools/breplay, and tools/bcapture. For each row the script reads

    git log --no-merges --full-history --no-renames S -- PATH

in BREENIX. The first commit is the last one that log lists, and the latest commit is
the first one it lists. A commit's pull request is N when it is reachable from the
second parent, and not the first, of a merge commit on S's first-parent line whose
subject begins `Merge pull request #N`. Commits that no such merge brought in are
counted as other commits.

The script also compares this repository's first commit with S, file by file (mode and
blob), and writes which files differ. For userland/Cargo.toml it names the workspace
members and tables that S's copy has and the first commit's lacks. With --check, the
output is compared with PROVENANCE.md and the script exits 1 when they differ.

The last section, on the pieces older than the clean-room rule, was written by hand. It
is in scripts/older-pieces.md, and the script copies it.
"""

import re
import subprocess
import sys
import textwrap
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BREENIX_URL = "https://github.com/ryanbreen/breenix"
OVERLAY = "userland/Cargo.breenix.toml"
OTHER_PATHS = ["libs/libvt", "tools/breplay", "tools/bcapture"]
OLDER_PIECES = ROOT / "scripts/older-pieces.md"
MERGE = re.compile(r"Merge pull request #(\d+)\b")


def git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], check=True,
                          stdout=subprocess.PIPE).stdout.decode()


def first_commit():
    roots = git(ROOT, "rev-list", "--max-parents=0", "HEAD").split()
    if len(roots) != 1:
        sys.exit(f"provenance: expected one root commit, found {len(roots)}")
    return roots[0]


def tree_entries(repo, commit):
    """{path: (mode, blob)} for every file in a commit."""
    out = git(repo, "ls-tree", "-r", "-z", "--full-tree", commit)
    entries = {}
    for record in out.split("\0"):
        if record:
            meta, path = record.split("\t", 1)
            mode, _, blob = meta.split()
            entries[path] = (mode, blob)
    return entries


def table_names(data, prefix=""):
    """The dotted name of every table in a parsed TOML document."""
    names = set()
    for key, value in data.items():
        if isinstance(value, dict):
            name = f"{prefix}{key}"
            names.add(name)
            names |= table_names(value, f"{name}.")
    return names


def comparison(breenix, s):
    """Sentences comparing the first commit with S, from their trees."""
    root = first_commit()
    ours, theirs = tree_entries(ROOT, root), tree_entries(breenix, s)
    differing = sorted(path for path, entry in ours.items() if theirs.get(path) != entry)
    text = [f"This repository's first commit holds {len(ours):,} files."]
    if not differing:
        return text + ["Each is the file at the same path in Breenix at that commit."]
    text.append(f"{len(ours) - len(differing):,} of them are the files at the same paths "
                "in Breenix at that commit, with the same modes and contents.")
    for path in differing:
        if path not in theirs:
            text.append(f"`{path}` is not in Breenix at that commit.")
            continue
        if path != "userland/Cargo.toml":
            text.append(f"`{path}` differs from Breenix's.")
            continue
        mine = tomllib.loads(git(ROOT, "show", f"{root}:{path}"))
        breenix_manifest = tomllib.loads(git(breenix, "show", f"{s}:{path}"))
        kept = set(mine["workspace"]["members"])
        dropped = sorted(set(breenix_manifest["workspace"]["members"]) - kept)
        tables = table_names(breenix_manifest) - table_names(mine)
        # Name only the outermost tables that the first commit lacks.
        outer = sorted(t for t in tables if not any(t.startswith(f"{o}.") for o in tables))
        what = (f"{len(dropped)} workspace members ({series(dropped)}) and "
                f"{len(outer)} tables ({series(f'[{t}]' for t in outer)})")
        overlay = tomllib.loads(git(breenix, "show", f"{s}:{OVERLAY}"))
        # The overlay accounts for the difference when it adds exactly the missing members
        # and holds each missing table.
        if sorted(overlay["workspace"]["members"]) == dropped and tables <= table_names(overlay):
            text.append(f"`{path}` keeps only Wonderland's workspace members and tables. It "
                        f"lacks what Breenix's overlay, `{OVERLAY}`, adds to Breenix's copy: "
                        f"{what}. They stay in Breenix.")
        else:
            text.append(f"`{path}` lacks {what}, which Breenix's copy has.")
    return text


def series(items):
    """Items in backquotes, as an English list with an Oxford comma."""
    quoted = [f"`{item}`" for item in items]
    if len(quoted) < 3:
        return " and ".join(quoted)
    return ", ".join(quoted[:-1]) + f", and {quoted[-1]}"


def rows_at_first_commit():
    """(section, path) for every row, from userland/Cargo.toml at the first commit."""
    manifest = tomllib.loads(git(ROOT, "show", f"{first_commit()}:userland/Cargo.toml"))
    members = manifest["workspace"]["members"]
    rows = [("Commands", f"userland/{m}") for m in sorted(members) if not m.startswith("crates/")]
    rows += [("Shared crates", f"userland/{m}") for m in sorted(members) if m.startswith("crates/")]
    rows += [("Library and tools", path) for path in OTHER_PATHS]
    return rows


def pull_requests(breenix, s):
    """Map each commit a `Merge pull request #N` merge brought in to N."""
    found = {}
    log = git(breenix, "log", "--first-parent", "--merges", "--format=%H%x09%P%x09%s", s)
    for line in log.splitlines():
        _, parents, subject = line.split("\t", 2)
        match = MERGE.match(subject)
        if not match:
            continue
        first, second = parents.split()[:2]
        for commit in git(breenix, "rev-list", second, f"^{first}").split():
            found[commit] = int(match.group(1))
    return found


def touches(breenix, s, paths):
    """For each path, the commits that touched it, newest first, with their dates."""
    out = git(breenix, "log", "--no-merges", "--full-history", "--no-renames",
              "--format=%x00%H %cs", "--name-only", s, "--", *paths)
    prefixes = {f"{path}/": path for path in paths}
    by_path = {path: [] for path in paths}
    for record in out.split("\0")[1:]:
        lines = record.strip("\n").splitlines()
        commit, date = lines[0].split()
        hit = set()
        for name in lines[1:]:
            parts = name.split("/")
            # Each row is two or three path components deep (userland/NAME,
            # userland/crates/NAME, libs/libvt, tools/NAME).
            for depth in (2, 3):
                prefix = "/".join(parts[:depth]) + "/"
                if prefix in prefixes:
                    hit.add(prefixes[prefix])
        for path in hit:
            by_path[path].append((commit, date))
    return by_path


def render(breenix, s):
    rows = rows_at_first_commit()
    paths = [path for _, path in rows]
    prs = pull_requests(breenix, s)
    commits = touches(breenix, s, paths)

    def pr(commit):
        return f"#{prs[commit]}" if commit in prs else "other"

    date = git(breenix, "log", "-1", "--format=%cs", s).strip()
    out = [
        "# Provenance",
        "",
        *textwrap.wrap(f"Wonderland was developed in the Breenix repository, "
                       f"{BREENIX_URL}, up to commit `{s}`, made on {date}. This repository "
                       "starts from that commit, with no earlier history.", 80),
        "",
        *textwrap.wrap(" ".join(comparison(breenix, s)), 80, break_long_words=False,
                       break_on_hyphens=False),
        "",
        "Each row below names, for one command, shared crate, library, or tool, the",
        "Breenix commits and pull requests that changed it in Breenix.",
        "",
        "`scripts/provenance.py` writes this file from Breenix's `git log`, except for the",
        "last section, which it copies from `scripts/older-pieces.md`. To check it, clone",
        "Breenix and run, from this repository's root:",
        "",
        "```sh",
        f"git clone {BREENIX_URL} BREENIX",
        f"python3 scripts/provenance.py --check BREENIX {s}",
        "```",
        "",
        "For each path, the script reads",
        f"`git log --no-merges --full-history --no-renames {s[:12]} -- PATH`.",
        "**First** is the last commit that log lists, and **Latest** the first. A",
        "commit's pull request is the Breenix pull request whose merge commit, on the",
        "first-parent line of main, has the subject `Merge pull request #N` and brought",
        "the commit in. **Other** counts commits that no such merge brought in (direct",
        "commits, and merges with other subjects). The path's history starts where the",
        "path was created; code that moved into it from another Breenix path keeps its",
        "earlier history at that path. Pull request N is",
        f"`{BREENIX_URL}/pull/N`, and commit C is `{BREENIX_URL}/commit/C`.",
    ]
    section = None
    for name, path in rows:
        if name != section:
            section = name
            out += ["", f"## {name}", "",
                    "| Path | First | Latest | Commits | Other | Pull requests |",
                    "|---|---|---|---|---|---|"]
        history = commits[path]
        if not history:
            out.append(f"| `{path}` | none | none | 0 | 0 | none |")
            continue
        first, latest = history[-1], history[0]
        numbers = sorted({prs[c] for c, _ in history if c in prs})
        other = sum(1 for c, _ in history if c not in prs)
        listed = ", ".join(f"#{n}" for n in numbers) or "none"
        out.append(f"| `{path}` | `{first[0][:12]}` {first[1]} ({pr(first[0])}) "
                   f"| `{latest[0][:12]}` {latest[1]} ({pr(latest[0])}) "
                   f"| {len(history)} | {other} | {listed} |")
    return "\n".join(out) + "\n\n" + OLDER_PIECES.read_text(encoding="utf-8")


def main():
    args = sys.argv[1:]
    check = args[:1] == ["--check"]
    if check:
        args = args[1:]
    if len(args) != 2:
        sys.exit(__doc__)
    breenix, s = args
    s = git(breenix, "rev-parse", "--verify", f"{s}^{{commit}}").strip()
    text = render(breenix, s)
    if not check:
        sys.stdout.write(text)
        return
    current = (ROOT / "PROVENANCE.md").read_text(encoding="utf-8")
    if current != text:
        sys.exit("provenance: PROVENANCE.md differs from the history it describes")
    print("provenance: PROVENANCE.md matches")


if __name__ == "__main__":
    main()
