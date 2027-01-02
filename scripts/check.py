#!/usr/bin/env python3
"""The repository's one check runner. Run it before a merge.

    python3 scripts/check.py                  # the policy checks, then the Python tests
    python3 scripts/check.py policy           # the policy checks only
    python3 scripts/check.py tests            # the Python tests only
    python3 scripts/check.py goldens --write  # rewrite the golden counts in the documents

The policy checks:

- licenses: every package manifest declares license = "MIT OR Apache-2.0", and the
  root LICENSE-MIT and LICENSE-APACHE equal userland's copies;
- crates: userland/Cargo.lock lists path packages only, so no command reaches a
  third-party crate;
- libbreenix: every dependency on libbreenix in a userland or libs manifest is gated to
  cfg(target_os = "breenix"), and the placeholder in libs/libbreenix declares every
  feature those dependencies request;
- unsafe: no unsafe block, function, impl, trait, or extern block in the src/ files of
  the packages under userland/ and libs/, except userland/crates/bu-sys (tools/ and
  the packages' tests/ directories are not covered);
- printing: the same files print with bu_sys::println!, eprintln!, and their like, and not
  with std's, which panic when nobody can read the message (src/bin/bu-*.rs and tests.rs
  are not covered);
- private paths: no absolute home-directory path (a name under the macOS or Linux
  home directory root) in the repository's root files, .github/, or scripts/;
- kept scripts: no file of another project below userland/batteries or a real-world folder says that
  it is under the GPL, the LGPL, or the AGPL. Its header counts, not only the project's LICENSE;
- goldens: each row of the suites' ORACLE files (userland/COMMAND/suite/golden/ORACLE)
  names its reference in a form this script knows, each case in the suites' manifests
  has a source, and the counts in README.md and CLEAN-ROOM.md between their `goldens`
  markers are the counts the manifests and rows give now. `goldens --write` rewrites
  the text between the markers;
- manual pages: userland/man/install.py stages every page and the whatis index;
- completions: scripts/completions.py makes the table with which bash and psh complete the
  options and operands of commands from the manual pages as it is now;
- command pages: scripts/command-pages.py makes docs/commands from the manual pages as it is now;
- help text: scripts/help-text.py makes what :help shows in vi from the manual pages as they are;
- translations: no translation of a message has other parts than the message. It names the messages
  that a language lacks, which is no failure. No command with translations writes an error as text, which
  can have a message inside (scripts/translations.py);
- container: the Debian image in container/ has a place for every command
  (scripts/container.py says how to give it one);
- stripped: each program with release settings of its own in userland/Cargo.toml asks for
  strip there too, because Cargo does not take that from [profile.release] for it;
- compiles: `cargo check` accepts every package of userland/ for this system, because a change
  to a crate can break a command that nobody built with it.

The Python tests are tests/*_test.py and userland/batteries/*_test.py.
"""

import json
import re
import subprocess
import sys
import tempfile
import textwrap
from collections import Counter, defaultdict
from pathlib import Path

if sys.version_info < (3, 11):
    sys.exit("scripts/check.py needs Python 3.11 or later, and this is Python "
             + sys.version.split()[0])

import tomllib  # Python 3.11 added it.

ROOT = Path(__file__).resolve().parents[1]
LICENSE = "MIT OR Apache-2.0"
BREENIX_GATE = 'cfg(target_os = "breenix")'
# A word unsafe that opens code; the lookbehind skips one that starts a string literal.
UNSAFE = re.compile(r"(?<![\"\w])unsafe\s*(?:\{|fn\b|impl\b|trait\b|extern\b)")
# A macro of std that prints.
PANICS = re.compile(r"(?<!bu_sys::)\be?print(?:ln)?!")
# The src/ directory of a package: userland/NAME, userland/crates/NAME, or libs/NAME.
PACKAGE_SOURCE = re.compile(r"^(?:userland/(?:crates/)?[^/]+|libs/[^/]+)/src/")
HOME_PATH = re.compile(r"/(?:Users|home)/[A-Za-z0-9._-]+")
TEST_DIRS = ["tests", "userland/batteries"]
ORACLE = re.compile(r"^userland/([^/]+)/suite/golden/ORACLE$")
MANIFEST = re.compile(r"^userland/([^/]+)/suite/manifest\.json$")
IMAGE_ID = re.compile(r"sha256:[0-9a-f]{64} ")
IMAGE_DIGEST = re.compile(r"[a-z0-9._/-]+(?::[A-Za-z0-9._-]+)?@sha256:[0-9a-f]{64} ")
COPYLEFT = re.compile(r"GNU\W+(?:\w+\W+)?General\W+Public|\b[AL]?GPL-?v?\d|under\s+the\s+[AL]?GPL", re.I)
GOLDENS_BEGIN = "<!-- goldens: written by `python3 scripts/check.py goldens --write` -->"
GOLDENS_END = "<!-- goldens: end -->"
DEPENDENCY_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def tracked(*patterns):
    out = subprocess.run(["git", "ls-files", "-z", "--", *patterns], cwd=ROOT, check=True,
                         stdout=subprocess.PIPE).stdout.decode()
    return [ROOT / name for name in out.split("\0") if name]


def manifests():
    """Every tracked Cargo.toml that declares a package, outside test fixtures."""
    found = []
    for path in tracked("*Cargo.toml"):
        relative = path.relative_to(ROOT).as_posix()
        if relative.startswith("tests/fixtures/"):
            continue
        data = tomllib.loads(path.read_text(encoding="utf-8"))
        if "package" in data:
            found.append((relative, data))
    return found


def check_licenses(problems):
    for relative, data in manifests():
        if data["package"].get("license") != LICENSE:
            problems.append(f"{relative}: license is not \"{LICENSE}\"")
    for name in ("LICENSE-MIT", "LICENSE-APACHE"):
        if (ROOT / name).read_bytes() != (ROOT / "userland" / name).read_bytes():
            problems.append(f"{name} differs from userland/{name}")


def check_crates(problems):
    lock = tomllib.loads((ROOT / "userland/Cargo.lock").read_text(encoding="utf-8"))
    for package in lock.get("package", []):
        if "source" in package or "checksum" in package:
            problems.append(f"userland/Cargo.lock: {package['name']} is not a path package")


def dependency_specs(data):
    """(target, table, name, spec) for every dependency a manifest declares."""
    tables = [(None, data)] + [(target, body) for target, body in data.get("target", {}).items()]
    for target, body in tables:
        for table in DEPENDENCY_TABLES:
            for name, spec in body.get(table, {}).items():
                yield target, table, name, spec


def check_libbreenix(problems):
    placeholder = tomllib.loads((ROOT / "libs/libbreenix/Cargo.toml").read_text(encoding="utf-8"))
    declared = set(placeholder.get("features", {}))
    workspace = tomllib.loads((ROOT / "userland/Cargo.toml").read_text(encoding="utf-8"))
    requested = set(workspace["workspace"].get("dependencies", {}).get("libbreenix", {})
                    .get("features", []))
    for relative, data in manifests():
        if not relative.startswith(("userland/", "libs/")) or relative.startswith("libs/libbreenix/"):
            continue
        for target, table, name, spec in dependency_specs(data):
            package = spec.get("package", name) if isinstance(spec, dict) else name
            if package != "libbreenix":
                continue
            if target != BREENIX_GATE:
                problems.append(f"{relative}: [{table}] libbreenix is not gated to {BREENIX_GATE}")
            if isinstance(spec, dict):
                requested.update(spec.get("features", []))
    for feature in sorted(requested - declared):
        problems.append(f"libs/libbreenix/Cargo.toml: the placeholder lacks feature {feature}")


def check_unsafe(problems):
    for path in tracked("userland/*.rs", "libs/*.rs"):
        relative = path.relative_to(ROOT).as_posix()
        if not PACKAGE_SOURCE.match(relative) or relative.startswith("userland/crates/bu-sys/"):
            continue
        for number, line in enumerate(path.read_text(encoding="utf-8", errors="replace")
                                      .splitlines(), 1):
            code = line.split("//", 1)[0]
            if UNSAFE.search(code):
                problems.append(f"{relative}:{number}: unsafe code outside bu-sys")
            if PANICS.search(code) and not re.search(r"/src/bin/bu-|tests\.rs$", relative):
                problems.append(f"{relative}:{number}: a macro of std that panics, not bu_sys's")


def check_kept_scripts(problems):
    for path in tracked("userland/batteries", "userland/*/real-world/*"):
        if path.suffix == ".tsv" or not path.exists():
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        # Some other licenses name the GPL far below their title.
        match = COPYLEFT.search(text[:200] if path.name == "LICENSE" else text)
        if match:
            line = text.count("\n", 0, match.start()) + 1
            problems.append(f"{path.relative_to(ROOT)}:{line}: a license that asks more than a notice")


def check_private_paths(problems):
    paths = [p for p in tracked() if "/" not in p.relative_to(ROOT).as_posix()]
    paths += tracked(".github", "scripts")
    for path in paths:
        text = path.read_text(encoding="utf-8", errors="replace")
        for number, line in enumerate(text.splitlines(), 1):
            match = HOME_PATH.search(line)
            if match:
                relative = path.relative_to(ROOT).as_posix()
                problems.append(f"{relative}:{number}: home-directory path {match.group(0)}")


def series(items):
    """Items as an English list with an Oxford comma."""
    items = list(items)
    if len(items) < 3:
        return " and ".join(items)
    return ", ".join(items[:-1]) + f", and {items[-1]}"


def reference_kind(fields):
    """What an ORACLE row names as the reference of its golden, or None."""
    reference = fields[1]
    if reference == "none" or reference.startswith("none "):
        return "none"
    if reference.startswith("Breenix ") and len(fields) == 4 and fields[2].startswith("decoded by "):
        return "ours"
    if IMAGE_ID.match(reference):
        return "image"
    if IMAGE_DIGEST.match(reference):
        return "digest"
    if reference.startswith("breenix-"):
        return "tag"
    if reference.startswith("Homebrew "):
        return "homebrew"
    return None


def oracle_tally(problems):
    """Counts of the ORACLE rows by the kind of reference each names."""
    rows, commands, manual, names = Counter(), defaultdict(set), Counter(), defaultdict(set)
    ids = defaultdict(set)
    for path in tracked("userland/*/suite/golden/ORACLE"):
        relative = path.relative_to(ROOT).as_posix()
        match = ORACLE.match(relative)
        if not match:
            continue
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if not line.strip() or line.startswith("#"):
                continue
            fields = line.split("\t")
            kind = reference_kind(fields) if len(fields) >= 3 else None
            if kind is None:
                problems.append(f"{relative}:{number}: unknown reference form")
                continue
            ids[match.group(1)].add(fields[0])
            rows[kind] += 1
            commands[kind].add(match.group(1))
            if any("manual:" in field for field in fields[1:]):
                manual[kind] += 1
            if kind == "tag":
                names[kind].add(fields[1].split()[0])
            elif kind == "digest":
                names[kind].add(fields[1].split("@", 1)[0])
    return rows, commands, manual, names, ids


def case_tally(problems, ids):
    """Counts of the manifests' cases by source, and of those without an ORACLE row."""
    sources, unrowed = Counter(), Counter()
    for path in tracked("userland/*/suite/manifest.json"):
        relative = path.relative_to(ROOT).as_posix()
        match = MANIFEST.match(relative)
        if not match:
            continue
        try:
            cases = json.loads(path.read_text(encoding="utf-8")).get("cases", [])
        except (ValueError, AttributeError):
            problems.append(f"{relative}: not a suite manifest")
            continue
        rows = ids[match.group(1)]
        for case in cases:
            source = case.get("source") if isinstance(case, dict) else None
            if not isinstance(source, str):
                problems.append(f"{relative}: a case without a source")
                continue
            sources[source] += 1
            # A fuzz case's rows are its ID with -0, -1, and so on appended.
            if case.get("id") not in rows and f"{case.get('id')}-0" not in rows:
                unrowed[source] += 1
    return sources, unrowed


def goldens_text(problems):
    """The generated text for each `goldens` marker, from the manifests and ORACLE rows."""
    rows, commands, manual, names, ids = oracle_tally(problems)
    sources, unrowed = case_tally(problems, ids)
    if set(sources) - {"gnu", "manual"}:
        problems.append(f"suite manifests: unknown case source "
                        f"{', '.join(sorted(set(sources) - {'gnu', 'manual'}))}")
    captured = ("image", "digest", "tag", "homebrew")
    total = sum(rows.values())
    reference = sum(rows[k] for k in captured)
    every_command = set().union(*commands.values()) if commands else set()

    def fill(text, first="", rest=""):
        return textwrap.fill(text, 86, initial_indent=first, subsequent_indent=rest,
                             break_long_words=False, break_on_hyphens=False)

    def quoted(kind, suffix=""):
        return series(f"`{name}{suffix}`" for name in sorted(names[kind]))

    cases = (f"The suites' manifests hold {sum(sources.values()):,} cases. bcapture records "
             f"the {sources['gnu']:,} marked `\"source\":\"gnu\"`, and the "
             f"{sources['manual']:,} marked `\"source\":\"manual\"` are written by hand.")
    unrowed_text = (f"{sum(unrowed.values()):,} of {sum(sources.values()):,} cases have no "
                    "ORACLE row (" + series(f"{n:,} of the {sources[s]:,} marked `{s}`"
                                            for s, n in sorted(unrowed.items())) + ")."
                    if unrowed else "Each case has an ORACLE row.")
    noted = sum(manual[k] for k in captured)
    opening = (f"The ORACLE files hold {total:,} rows, for {len(every_command)} commands.")
    summary = fill(
        f"{cases} {opening.removesuffix('.')}: {reference:,} name a pinned reference program "
        f"({noted:,} of them with a `manual:` note, for a case bcapture did not record), "
        f"{rows['ours']:,} record our own build's output checked by decoding it with the "
        f"reference, and {rows['none']:,} name no reference (`none`): Breenix-only cases "
        f"with no reference golden. {unrowed_text}")
    named = [f"{rows[kind]:,} by {form}" for kind, form in (
        ("image", "a container image's SHA-256 ID (`sha256:...`)"),
        ("digest", f"a base image's digest ({quoted('digest', '@sha256:...')})"),
        ("tag", f"a local image tag ({quoted('tag')})"),
        ("homebrew", "a Homebrew package")) if rows[kind]]
    forms = "\n".join(fill(form + (";" if form != named[-1] else "."), "  - ", "    ")
                      for form in named)
    detail = "\n".join([
        fill(cases),
        "",
        fill(opening),
        "",
        fill(f"{reference:,} rows name a pinned reference program:", "- ", "  "),
        forms,
        "",
        fill(f"{noted:,} of these rows carry a `manual:` note: bcapture did not record the "
             "case, and the note says why. The other "
             f"{reference - noted:,} name the reference without a note.", "  ", "  "),
        fill(f"{rows['ours']:,} rows, in {len(commands['ours'])} commands, record our own "
             "build's output (`Breenix PROGRAM TARGET`), checked by decoding it with the "
             "reference that the row names after `decoded by`.", "- ", "  "),
        fill(f"{rows['none']:,} of {total:,} rows, in {len(commands['none'])} commands "
             f"({series(f'`{c}`' for c in sorted(commands['none']))}), name the reference "
             "`none`. They are Breenix-only cases with no reference golden, so their goldens "
             f"are not a reference's output. {manual['none']} of {rows['none']} say why after "
             "`manual:`.", "- ", "  "),
        "",
        fill(unrowed_text),
    ])
    return {"README.md": summary, "CLEAN-ROOM.md": detail}


def marked(text):
    """(before, inside, after) around a document's `goldens` markers, or None."""
    start, end = text.find(GOLDENS_BEGIN), text.find(GOLDENS_END)
    if start < 0 or end < start:
        return None
    inside_start = start + len(GOLDENS_BEGIN)
    return text[:inside_start], text[inside_start:end], text[end:]


def check_goldens(problems):
    for name, generated in goldens_text(problems).items():
        parts = marked((ROOT / name).read_text(encoding="utf-8"))
        if parts is None:
            problems.append(f"{name}: no goldens markers")
        elif parts[1] != f"\n{generated}\n":
            problems.append(f"{name}: the golden counts differ from the ORACLE rows "
                            "(python3 scripts/check.py goldens --write)")


def write_goldens():
    problems = []
    for name, generated in goldens_text(problems).items():
        path = ROOT / name
        parts = marked(path.read_text(encoding="utf-8"))
        if parts is None:
            problems.append(f"{name}: no goldens markers")
            continue
        path.write_text(f"{parts[0]}\n{generated}\n{parts[2]}", encoding="utf-8")
    for problem in problems:
        print(f"check: {problem}", file=sys.stderr)
    return not problems


def check_manual_pages(problems):
    with tempfile.TemporaryDirectory() as folder:
        run = subprocess.run([sys.executable, ROOT / "userland/man/install.py", folder],
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if run.returncode:
        last = (run.stdout.strip().splitlines() or ["no message"])[-1]
        problems.append(f"userland/man/install.py: {last}")


def check_completions(problems):
    run = subprocess.run([sys.executable, ROOT / "scripts/completions.py", "--check"],
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if run.returncode:
        problems.append((run.stdout.strip().splitlines() or ["scripts/completions.py failed"])[-1])


def check_command_pages(problems):
    run = subprocess.run([sys.executable, ROOT / "scripts/command-pages.py", "--check"],
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if run.returncode:
        problems.append((run.stdout.strip().splitlines() or ["scripts/command-pages.py failed"])[-1])


def check_help_text(problems):
    run = subprocess.run([sys.executable, ROOT / "scripts/help-text.py", "--check"],
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if run.returncode:
        problems.append((run.stdout.strip().splitlines() or ["scripts/help-text.py failed"])[-1])


def check_translations(problems):
    run = subprocess.run([sys.executable, ROOT / "scripts/translations.py"],
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if run.returncode:
        problems.extend(run.stdout.strip().splitlines() or ["scripts/translations.py failed"])
    else:
        print(run.stdout, end="")


def check_container(problems):
    run = subprocess.run([sys.executable, ROOT / "scripts/container.py", "check"],
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if run.returncode:
        problems.extend(line.removeprefix("container: ") for line in run.stdout.strip().splitlines())


def check_stripped(problems):
    release = tomllib.loads((ROOT / "userland/Cargo.toml").read_text(encoding="utf-8"))["profile"]["release"]
    programs = {data["package"]["name"] for relative, data in manifests()
                if "bin" in data or (ROOT / relative).with_name("src").joinpath("main.rs").exists()}
    for name, settings in {"": release, **release["package"]}.items():
        if (not name or name in programs) and settings.get("strip") != "symbols":
            section = f"profile.release.package.{name}" if name else "profile.release"
            problems.append(f"userland/Cargo.toml: [{section}] lacks strip = \"symbols\"")


def check_compiles(problems):
    run = subprocess.run(["cargo", "check", "--workspace", "--locked", "--quiet", "--keep-going",
                          "--message-format=short"], cwd=ROOT / "userland",
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if run.returncode:
        errors = [line for line in run.stdout.splitlines() if re.search(r"\berror\b.*:", line)]
        problems.extend(f"cargo check: {line}" for line in errors or [run.stdout.strip()])


def policy():
    problems = []
    for check in (check_licenses, check_crates, check_libbreenix, check_unsafe,
                  check_kept_scripts, check_private_paths, check_goldens, check_manual_pages, check_completions,
                  check_command_pages, check_help_text, check_translations, check_container,
                  check_stripped, check_compiles):
        before = len(problems)
        check(problems)
        print(f"check: {check.__name__.removeprefix('check_')}: "
              f"{'ok' if len(problems) == before else 'FAILED'}")
    for problem in problems:
        print(f"check: {problem}", file=sys.stderr)
    return not problems


def tests():
    ok = True
    for directory in TEST_DIRS:
        result = subprocess.run([sys.executable, "-m", "unittest", "discover", "-s", directory,
                                 "-p", "*_test.py"], cwd=ROOT)
        print(f"check: tests in {directory}: {'ok' if result.returncode == 0 else 'FAILED'}")
        ok = ok and result.returncode == 0
    return ok


def main():
    if sys.argv[1:] == ["goldens", "--write"]:
        sys.exit(0 if write_goldens() else 1)
    mode = sys.argv[1] if len(sys.argv) > 1 else "all"
    if mode not in ("all", "policy", "tests") or len(sys.argv) > 2:
        sys.exit(__doc__)
    ok = True
    if mode in ("all", "policy"):
        ok = policy() and ok
    if mode in ("all", "tests"):
        ok = tests() and ok
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
