#!/usr/bin/env python3
"""The repository's one check runner. Run it before a merge.

    python3 scripts/check.py                  # the policy checks, then the Python tests
    python3 scripts/check.py policy           # the policy checks only
    python3 scripts/check.py tests            # the Python tests only
    python3 scripts/check.py goldens --write  # rewrite the golden counts in the documents
    python3 scripts/check.py unsafe --write   # rewrite the claims in docs/UNSAFE.md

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
- claims: in bu-sys, each use of unsafe has a comment of its own that names claims of
  docs/unsafe-claims.toml, each claim answers for every system that compiles the use, each C
  function that bu-sys declares belongs to a claim that the uses with a call of it name, every
  claim is used, and what it names is there. The systems are macOS, Linux, FreeBSD, and Breenix,
  on both processors, whichever this machine is. `unsafe --write` writes the claims and their
  counts to docs/UNSAFE.md;
- printing: the same files print with bu_sys::println!, eprintln!, and their like, and not
  with std's, which panic when nobody can read the message (src/bin/bu-*.rs and tests.rs
  are not covered);
- private paths: no absolute home-directory path (a name under the macOS or Linux
  home directory root) in the repository's root files, .github/, or scripts/;
- goldens: each row of the suites' ORACLE files (userland/COMMAND/suite/golden/ORACLE)
  names its reference in a form this script knows, each case in the suites' manifests
  has a source, and the counts in README.md and CLEAN-ROOM.md between their `goldens`
  markers are the counts the manifests and rows give now. `goldens --write` rewrites
  the text between the markers;
- manual pages: userland/man/install.py stages every page and the whatis index.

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


# The uses of unsafe in bu-sys, and the claims that each one rests on: docs/UNSAFE.md.
SYS = ROOT / "userland/crates/bu-sys"
CLAIMS = ROOT / "docs/unsafe-claims.toml"
CLAIMS_TEXT = ROOT / "docs/UNSAFE.md"
CLAIMS_BEGIN = "<!-- claims: written by `python3 scripts/check.py unsafe --write` -->"
CLAIMS_END = "<!-- claims: end -->"
SYSTEMS = {"macos": "macOS", "linux": "Linux", "freebsd": "FreeBSD", "breenix": "Breenix"}
# What bu-sys is built for. The source is read with the conditions of each build, so the check sees
# code that this machine never compiles.
BUILDS = [(system, {"target_os": system, "target_arch": arch, "target_env": env, "test": test,
                    "kani": test, "target_vendor": "apple" if system == "macos" else "unknown"})
          for system, env in (("macos", ""), ("linux", "musl"), ("linux", "gnu"),
                              ("freebsd", ""), ("breenix", ""))
          for arch in ("aarch64", "x86_64") for test in (False, True)]
LITERAL = re.compile(r"""//[^\n]*|/\*.*?\*/|\bb?r(\#*)".*?"\1|"(?:\\.|[^"\\])*"
                         |'(?:\\(?:x..|u\{[^}]*\}|.)|[^'\\\n])'""", re.S | re.X)
USE = re.compile(r"\bunsafe\s*\{|\bunsafe\s+(?:impl|extern\s+\{)|\bunsafe\s+(?:extern\s+)?fn\s+\w"
                 r"|\blink_section\b|\bglobal_asm!")
REASON = re.compile(r"// SAFETY:(.*(?:\n[ \t]*//.*)*)")
TAGS = re.compile(r"\s*\[((?:local|caller|[AIP]\d+)(?:\s(?:caller|[AIP]\d+))*)\]\s*[\w`]")


def holds(condition, build):
    """Whether a cfg condition holds in a build."""
    name, _, inside = condition.strip().partition("(")
    if inside:
        parts, depth = [""], 0
        for c in inside[:inside.rindex(")")]:
            depth += (c == "(") - (c == ")")
            if c == "," and not depth:
                parts.append("")
            else:
                parts[-1] += c
        found = [holds(part, build) for part in parts if part.strip()]
        return {"all": all, "any": any, "not": lambda one: not one[0]}[name](found)
    key, _, value = (part.strip(' "') for part in condition.partition("="))
    if key == "target_feature":  # Rust links the C library in for musl, and not for glibc.
        return value in ("sse2", "neon") or value == "crt-static" and build["target_env"] == "musl"
    return build["test"] if key == "feature" else build.get(key, False) == (value or True)


def closing(code, at):
    """The place after the bracket that closes the one at `at`."""
    depth = 0
    for at in range(at, len(code)):
        depth += (code[at] in "([{") - (code[at] in ")]}")
        if not depth:
            break
    return at + 1


def extent(code, at):
    """Where the item, statement, or argument ends that starts at `at`."""
    word = re.compile(r"\s*(?:pub\b(?:\([^)]*\))?\s*)?((?:const\s+(?=fn|unsafe))?\w*)").match(code, at)
    plain = word[1] in ("let", "static", "const", "use", "type")
    item = plain or re.match(r"const\s|(?:fn|unsafe|extern|impl|struct|enum|mod|trait)$", word[1])
    while at < len(code):
        c = code[at]
        if c in "([{":
            at = closing(code, at)
            if c == "{" and not plain and not re.compile(r"\s*(?:else\b|[.?])").match(code, at):
                return at
            continue
        if c in ")]}":
            return at
        at += 1
        if c == ";" or c == "," and not item:
            return at
    return at


def conditions(text, code):
    """Each cfg condition, or cfg_attr's, with the part of the file that it governs."""
    for found in re.finditer(r"#(!?)\[(cfg|cfg_attr|test)\b\(?", code):
        end = closing(code, found.end() - 1) if found[2] != "test" else found.end()
        condition = text[found.end():end - 1] if found[2] != "test" else "test"
        start = code.index("]", end) + 1 if found[2] == "test" else end + 1
        while more := re.compile(r"\s*#\[").match(code, start):
            start = closing(code, more.end() - 1)
        if found[2] == "cfg_attr":
            first = closing(condition, condition.index("(")) if re.match(r"\s*\w+\(", condition) \
                else condition.index(",")
            yield condition[:first], (found.start(), end)
        else:
            yield condition, (0, len(code)) if found[1] else (found.start(), extent(code, start))


def sources():
    """Each source file of bu-sys: its text, the text without comments and strings, its conditions
    as (condition, area), and the ways that lead to it, each a list of conditions."""
    files = {}
    todo = [(SYS / "src/lib.rs", SYS / "src", [])]
    todo += [(path, path.parent, ["test"]) for path in sorted(SYS.glob("tests/*.rs"))]
    while todo:
        path, folder, way = todo.pop()
        if path not in files:
            text = path.read_text(encoding="utf-8")
            code = LITERAL.sub(lambda m: re.sub(r"[^\n]", " ", m[0]), text)
            files[path] = (text, code, list(conditions(text, code)), [])
        text, code, areas, ways = files[path]
        ways.append(way)
        for found in re.finditer(r"include!\(", code):
            here = way + [c for c, (a, b) in areas if a <= found.start() < b]
            name = re.compile(r'"([^"]+)"').match(text, found.end())[1]
            todo.append((path.parent / name, folder, here))
        for found in re.finditer(r"((?:#\[[^\]]*\]\s*)*)(?:pub\b(?:\([^)]*\))?\s*)?\bmod (\w+);", code):
            at = found.start(2)
            here = way + [c for c, (a, b) in areas if a <= at < b]
            named = re.findall(r'(?:cfg_attr\((.*), )?path = "([^"]+)"', text[found.start():at])
            for condition, name in named:
                child = path.parent / name
                todo.append((child, child.parent, here + ([condition] if condition else [])))
            if all(condition for condition, _ in named):
                below = folder / found[2]
                child = below.with_suffix(".rs")
                child = child if child.exists() else below / "mod.rs"
                if child.exists():
                    todo.append((child, below, here + [f"not({c})" for c, _ in named]))
    return files


def compiled(file, at, build):
    """Whether a build has what is at a place in a file."""
    here = [c for c, (a, b) in file[2] if a <= at < b]
    return any(all(holds(c, build) for c in way + here) for way in file[3])


def unsafe_uses(problems, files):
    """Each use of unsafe: where it is, the systems that compile it, those that do so only for a
    test, its tags, and its code. A function that asks something of its callers has no tags: its
    `# Safety` section says what."""
    for path, file in sorted(files.items()):
        text, code = file[:2]
        reasons, last, end = list(REASON.finditer(text)), [], 0
        for found in USE.finditer(code):
            at = found.start()
            where = f"{path.relative_to(ROOT)}:{text.count(chr(10), 0, at) + 1}"
            plain, tests = ({system for system, build in BUILDS
                             if build["test"] == test and compiled(file, at, build)}
                            for test in (False, True))
            if not tests:
                problems.append(f"{where}: no system compiles this use of unsafe")
            tags, body = None, ""
            if not re.match(r"unsafe\s+(?:extern\s+)?fn", found[0]):
                own = [r.start() for r in reasons if r.start() < at][-1:]
                # One comment serves one statement, which may have several attributes.
                new = own != last or not re.search(r"[;{}]", code[end:at])
                said = new and TAGS.match(text, own[0] + len("// SAFETY:")) if own else None
                if not said:
                    problems.append(f"{where}: no SAFETY comment of its own that begins with claims")
                tags, last, end = said[1].split() if said else [], own, at
                if "{" in found[0] and "extern" not in found[0]:
                    body = LITERAL.sub(" ", text[at:closing(code, found.end() - 1)])
            yield where, plain, tests - plain, tags, body


def claim_answers(name, claims, system):
    """How a claim is backed on a system, or [] if it says nothing there. The name of another claim
    in place of an answer stands for that one."""
    claim, out = claims[name], []
    if name[0] != "A":
        return [(None, claim["backed"])] if name[0] == "I" or system == "breenix" else []
    for key, answer in claim["on"].items():
        if isinstance(answer, str):
            out += claim_answers(answer, claims, system) if key == system else []
        elif system in answer.get("covers", [key]):
            backed = answer["backed"]
            out.append((answer["from"], backed if isinstance(backed, str) else backed[system]))
    return out


def claim_calls(claim, system):
    """The functions of which a claim speaks on a system. Breenix has those of Linux."""
    if isinstance(claim.get("on", {}).get("breenix"), str) and system == "breenix":
        system = "linux"
    return {call.partition("(")[0] for key, answer in claim.get("on", {}).items()
            if not isinstance(answer, str) and system in answer.get("covers", [key])
            for call in answer.get("calls", [])}


def named_places(claim):
    """What a claim names: (a file or None for any, a name)."""
    for backed in [claim.get("backed", "")] + [
            line for answer in claim.get("on", {}).values() if not isinstance(answer, str)
            for line in (answer["backed"].values() if isinstance(answer["backed"], dict)
                         else [answer["backed"]])]:
        found = re.fullmatch(r"argued.*|(?:tested|proved)(?: by \w+)?: ([\w/]+(?:\.py|(?:::\w+)*))(?:, .*)?",
                             backed)
        if backed and not found:
            yield None, backed
        elif found and found[1]:
            yield (found[1], "") if found[1].endswith(".py") else (None, found[1].split("::")[-1])
    for place in claim.get("breakers", []) + [claim[key] for key in ("owner",) if key in claim]:
        for one in place.removeprefix("callers of ").split(" and "):
            path, _, name = one.rpartition("::")
            yield (path or name, name if path else "")


def check_callers(name, claim, problems):
    """The files that a claim names are those whose code has its pattern, tests aside."""
    found = set()
    for path in tracked("userland/*.rs"):
        inside = path.relative_to(ROOT).as_posix()
        if "/tests/" in inside or path.name == "tests.rs" or not path.is_file():
            continue
        if re.search(claim["callers"], LITERAL.sub(" ", path.read_text(encoding="utf-8"))):
            found.add(inside.removeprefix("userland/crates/bu-sys/src/"))
    found -= set(re.findall(r"([\w/]+\.rs)::", claim["owner"]))
    named = {place for place in claim["breakers"] if "::" not in place}
    for place in sorted(found ^ named):
        problems.append(f"{CLAIMS.name}: {name} " + (f"does not name {place}, which calls it"
                        if place in found else f"names {place}, which does not call it"))


def check_claims(problems):
    """Every use of unsafe in bu-sys names claims that answer for each system that compiles it, every
    claim is used, and what a claim names is there. Returns the claims and the counts."""
    claims = {name: claim for name, claim in tomllib.loads(CLAIMS.read_text(encoding="utf-8")).items()
              if re.fullmatch(r"[AIP]\d+", name)}
    files = sources()
    everything = "\n".join(file[1] for file in files.values())
    used, tally = set(), {system: Counter() for system in SYSTEMS}
    calls = {system: defaultdict(set) for system in SYSTEMS}
    for name, claim in claims.items():
        for system in SYSTEMS:
            for call in claim_calls(claim, system):
                calls[system][call].add(name)
        if "callers" in claim:
            check_callers(name, claim, problems)
        for path, item in named_places(claim):
            there = everything if path is None else next(
                (LITERAL.sub(" ", p.read_text(encoding="utf-8")) for p in (SYS / "src" / path, ROOT / path)
                 if p.is_file()), "")
            if not there or not re.search(rf"\b{re.escape(item)}\b" if item else "", there):
                problems.append(f"{CLAIMS.name}: {name} names {path or ''} {item}, which is not there")
    guard = files[SYS / "tests/guard.rs"]
    guarded = {system: {found[1] for found in re.finditer(r"\b(\w+)\(", guard[1])
                        if any(build["test"] and one == system and compiled(guard, found.start(), build)
                               for one, build in BUILDS)} for system in SYSTEMS}
    for path, file in files.items():
        for block in re.finditer(r"\bextern\s+\{", file[1]) if SYS / "src" in path.parents else ():
            area = range(block.end(), closing(file[1], block.end() - 1))
            for found in re.compile(r"\bfn (\w+)").finditer(file[1], area.start, area.stop):
                item = file[0][file[1].rfind(";", area.start - 1, found.start()) + 1:found.start()]
                links = re.findall(r'(?:cfg_attr\((.*?),\s*)?link_name = "(\w+)', item, re.S)
                names = {(([link for condition, link in links if not condition
                            or holds(condition, build)] or [found[1]])[0], system)
                         for system, build in BUILDS if compiled(file, found.start(), build)}
                for name, system in sorted(names):
                    if name != "syscall" and name not in calls[system]:
                        problems.append(f"{path.relative_to(ROOT)}: no claim has {name} "
                                        f"for {SYSTEMS[system]}")
    for where, plain, tests, tags, body in unsafe_uses(problems, files):
        for tag in set(tags or []) - {"local", "caller"} - set(claims):
            problems.append(f"{where}: no claim {tag}")
        known = [tag for tag in tags or [] if tag in claims]
        used.update(known)
        made = [] if "/tests/" in where else re.findall(r"(?<![.\w:])(?:(?:c|bsd|numbers)::)?(\w+)\s*\(", body)
        for system in plain | tests:
            count = tally[system]
            if tags is None:
                count["duties"] += 1
                continue
            count["uses"] += 1
            count["tests"] += system in tests
            backed = []
            for tag in known:
                answers = claim_answers(tag, claims, system)
                if not answers:
                    problems.append(f"{where}: {tag} says nothing of {SYSTEMS[system]}")
                # A claim about many calls is tested only for those that the test makes.
                backed += ["argued" if "for what" in way or way.endswith("for some of these calls") and not set(made)
                           & guarded[system] & claim_calls(claims[tag], system) else way
                           for _, way in answers]
                count[tag] = 1
            for call in made:
                claimed = set().union(*(calls[one].get(call, ()) for one in SYSTEMS))
                if claimed and not claimed & set(known):
                    problems.append(f"{where}: {call} belongs to {' or '.join(sorted(claimed))}")
            count["local" if not backed else "argued" if any(b.startswith("argued") for b in backed)
                  else "proved" if any(b.startswith("proved") for b in backed) else "tested"] += 1
    for name in claims:
        if name not in used and not any(name in claim.get("on", {}).values() and other in used
                                        for other, claim in claims.items()):
            problems.append(f"{CLAIMS.name}: no use of unsafe names {name}")
    return claims, tally


def claims_text(claims, tally):
    """The counts and the claims, for docs/UNSAFE.md."""
    out = ["", "| | " + " | ".join(SYSTEMS.values()) + " |", "|---|" + "---:|" * len(SYSTEMS)]
    for label, key in (("Uses of unsafe", "uses"), ("of these, only in tests and proofs", "tests"),
                       ("Uses with a local reason only", "local"),
                       ("Uses whose claims are all tested", "tested"),
                       ("Uses whose claims are all tested, and one at least proved", "proved"),
                       ("Uses with a claim that is only argued", "argued")):
        out.append(f"| {label} | " + " | ".join(str(tally[s][key]) for s in SYSTEMS) + " |")
    for label, letter in (("Axioms used", "A"), ("Invariants used", "I")):
        out.append(f"| {label} | " + " | ".join(
            str(sum(key[0] == letter and key[1:].isdigit() for key in tally[s])) for s in SYSTEMS) + " |")
    out.append("| Functions that ask something of their callers | "
               + " | ".join(str(tally[s]["duties"]) for s in SYSTEMS) + " |")
    for title, letter in (("Axioms", "A"), ("Promises that Breenix must keep", "P"),
                          ("Invariants", "I")):
        out += ["", f"### {title}", ""]
        for name, claim in claims.items():
            if name[0] != letter:
                continue
            out.append(f"**{name}.** {claim['say']}")
            lines, same = [], defaultdict(list)
            for system in SYSTEMS if name[0] == "A" else ():
                if isinstance(answer := claim["on"].get(system), str):
                    same[f"see {answer}."].append(SYSTEMS[system])
                    continue
                for source, way in dict.fromkeys(claim_answers(name, claims, system)):
                    same[f"{source}. *{way[0].upper() + way[1:]}.*"].append(SYSTEMS[system])
            lines += [f"{series(systems)}: {line}" for line, systems in same.items()]
            if letter == "P":
                lines.append("Kept in " + series([f"`{place}`" for place in claim["kept"]]) + ".")
            if letter == "I":
                lines.append(f"Kept by {claim['owner']}. State: "
                             + series([f"`{state}`" for state in claim["state"]]) + ".")
                lines.append("What could break it: "
                             + series([f"`{place}`" for place in claim["breakers"]]) + "."
                             + " The check finds these callers itself." * ("callers" in claim))
            if "backed" in claim:
                lines.append(f"*{claim['backed'][0].upper() + claim['backed'][1:]}.*")
            out += [textwrap.fill(line, 95, initial_indent="- ", subsequent_indent="  ",
                                  break_long_words=False, break_on_hyphens=False)
                    for line in lines] + [""]
            out[-len(lines) - 2] = textwrap.fill(out[-len(lines) - 2], 95, break_long_words=False,
                                                 break_on_hyphens=False)
            out.insert(-len(lines) - 1, "")
    return "\n".join(out).rstrip().replace("\n\n\n", "\n\n") + "\n"


def check_unsafe_claims(problems, write=False):
    """The claims in docs/UNSAFE.md are those of docs/unsafe-claims.toml, and hold together."""
    claims, tally = check_claims(problems)
    text = CLAIMS_TEXT.read_text(encoding="utf-8")
    before, begin, rest = text.partition(CLAIMS_BEGIN)
    new = f"{before}{begin}\n{claims_text(claims, tally)}{CLAIMS_END}{rest.partition(CLAIMS_END)[2]}"
    if write:
        CLAIMS_TEXT.write_text(new, encoding="utf-8")
    elif new != text:
        problems.append("docs/UNSAFE.md differs from docs/unsafe-claims.toml and the source "
                        "(python3 scripts/check.py unsafe --write)")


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


def policy():
    problems = []
    for check in (check_licenses, check_crates, check_libbreenix, check_unsafe,
                  check_unsafe_claims, check_private_paths, check_goldens, check_manual_pages):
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
    if sys.argv[1:] == ["unsafe", "--write"]:
        problems = []
        check_unsafe_claims(problems, write=True)
        sys.exit("\n".join(f"check: {problem}" for problem in problems) or 0)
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
