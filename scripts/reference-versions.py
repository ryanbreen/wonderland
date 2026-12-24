#!/usr/bin/env python3
"""Write docs/compatibility.tsv and docs/compatibility.md: the exact version of the original
that each command is compared with.

    python3 scripts/reference-versions.py

The versions come from the records that captures keep (userland/COMMAND/suite/golden/ORACLE),
and the names from bu's command table. scripts/reference-projects.tsv holds what those cannot
say. A package that it does not name stops the script, which then says what to add.
docs/compatibility.md describes the table's columns.
"""

import json
import re
import sys
import textwrap
import tomllib
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
USERLAND = ROOT / "userland"
HAND = ROOT / "scripts/reference-projects.tsv"
COLUMNS = ("program", "project", "version", "package", "cases", "announced", "option_list",
           "own_cases", "systems")
HOMEBREW = "unknown (Homebrew)"
SYSTEMS = {"freebsd": "FreeBSD", "linux": "Linux", "macos": "macOS", "x86_64": "x86-64"}
MANUAL = re.compile(r"manpages\.debian\.org/\w+/([^/\s]+)/([^/\s]+?)\.\d\w*\.")


def hand_kept():
    """scripts/reference-projects.tsv: each kind of line, by its first field."""
    kept = defaultdict(dict)
    for line in HAND.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        kind, name, *rest = line.split("\t")
        if kind == "image":
            for command in rest[0].split():
                kept[kind][name, command] = rest[1]
        elif kind == "project":
            kept[kind][name] = rest[0]
            for package in rest[1].split() if len(rest) > 1 else ():
                kept["package"][package] = name
        elif kind == "own":
            kept[kind][name] = rest[0].split()
        elif kind in ("capture", "system"):
            kept[kind][name] = [*kept[kind].get(name, []), rest]
        else:
            kept[kind][name] = rest[0]
    return kept


def installed_names():
    """(name, package directory) for each name that bu installs, in its order."""
    directories = {}
    for path in USERLAND.glob("*/Cargo.toml"):
        data = tomllib.loads(path.read_text(encoding="utf-8"))
        library = data.get("lib", {}).get("name", data["package"]["name"].replace("-", "_"))
        directories[library] = path.parent.name
    table = (USERLAND / "crates/bu/src/table.rs").read_text(encoding="utf-8")
    return [(name, directories[library]) for name, library in
            re.findall(r'^    \("([^"]+)", .*, (?:r#)?(\w+)::main\),$', table, re.M)]


def upstream(package):
    """(package name, upstream version) of a Debian, Fedora, or Alpine package version."""
    name, version = package.split(" ", 1)
    version = re.sub(r"^\d+:", "", version)
    if "+really" in version:
        name, version = f"{name}+really", version.split("+really", 1)[1]
    if "-" in version:
        version = version.rsplit("-", 1)[0]
    return name, re.sub(r"\+(?:dfsg|ds|deb)[\du]*$", "", version)


def reference(line, kept):
    """(project, upstream version, exact package) that an ORACLE row names, or None."""
    fields = line.split("\t")
    source, said = fields[1], fields[-1].split(";", 1)[0]
    if source == "none" or source.startswith("none "):
        return None
    image, command = source.split()[:2]
    for (prefix, name), package in kept["image"].items():
        if name == command and image.startswith(prefix):
            said = package
    if image == "Homebrew":
        # The command's own version line. GNU bc's dc gives its own version, then bc's, and
        # ncurses adds the date of the release.
        name, package = command, HOMEBREW
        found = re.search(r"\(GNU \w+ ([\d.]+)\)$", said) or re.search(r"(\d+(?:\.\d+)+)", said)
        version = re.sub(r"\.20\d{6}$", "", found[1])
    elif re.fullmatch(r"\S+ \S+", said):
        package = said
        name, version = upstream(said)
    else:
        sys.exit(f"{HAND.name}: add an image line for {image} {command} ({said})")
    if name not in kept["package"]:
        sys.exit(f"{HAND.name}: no project has the package {name} ({said})")
    return kept["package"][name], version, package


def records(path, kept, own=()):
    """How many rows of an ORACLE file name each reference, and the same for the rows of the
    cases in own, whose expected output that reference did not give."""
    lines = path.read_text(encoding="utf-8").splitlines() if path.exists() else []
    given, not_given, left = Counter(), Counter(), set(own)
    for line in lines:
        if line.strip() and not line.startswith("#") and (row := reference(line, kept)):
            case = line.split("\t")[0]
            (not_given if case in own else given)[row] += 1
            if "manual:" in line:
                left.discard(case)
    if left:
        sys.exit(f"{HAND.name}: {path.relative_to(ROOT)} has no manual row for {', '.join(left)}")
    return given, not_given


def command_records(directory, kept):
    """records() of a command's suite, with the captures that only its notes name."""
    given, not_given = records(USERLAND / directory / "suite/golden/ORACLE", kept,
                               kept["own"].get(directory, ()))
    for package, count in kept["capture"].get(directory, ()):
        name, version = upstream(package)
        given[kept["package"][name], version, package] += int(count)
    return given, not_given


def system_cases(directory, kept):
    """[system, cases, version, origin] for each system with expected output of its own."""
    path = USERLAND / directory / "suite/hosts.tsv"
    cases = defaultdict(set)
    for line in path.read_text(encoding="utf-8").splitlines() if path.exists() else ():
        case, field, value = line.split("\t")[:3]
        if field in ("stdout", "stderr", "stty", "golden"):
            cases[value].add(case)
    known = {system: rest for system, *rest in kept["system"].get(directory, ())}
    return [[system, len(cases[system]), *known.get(system, ("unknown", "No record says."))]
            for system in sorted(cases)]


def option_lists(names, tallies, kept):
    """The version of the manual behind each program's row in options.tsv, where it is shown."""
    shown = dict(kept["options"])
    for directory, tally in tallies.items():
        for path in sorted((USERLAND / directory / "suite").glob("*.md")):
            for package, page in MANUAL.findall(path.read_text(encoding="utf-8")):
                for _, version, exact in tally:
                    if page == directory and exact.split()[0] == package:
                        shown[directory] = version
    # Names that share a row share its list, when they come from one project.
    projects = {name: {row[0] for row in tallies[directory]} for name, directory in names}
    for line in (ROOT / "tools/breplay/options.tsv").read_text(encoding="utf-8").splitlines():
        row = [] if line.startswith("#") else line.split("\t")[0].split(",")
        for source in [name for name in row if name in shown]:
            for name in row:
                if projects.get(name) == projects.get(source):
                    shown.setdefault(name, shown[source])
    return {name: shown.get(name, shown.get(directory, "unknown")) for name, directory in names}


def cell(items):
    return ", ".join(dict.fromkeys(items))


def ticked(names):
    return "`" + " ".join(names) + "`"


def table(heads, rows):
    return ["| " + " | ".join(heads) + " |", "|" + "---|" * len(heads),
            *("| " + " | ".join(str(field) for field in row) + " |" for row in rows)]


def para(text):
    return [*textwrap.wrap(" ".join(text.split()), 90, break_long_words=False,
                           break_on_hyphens=False), ""]


def document(names, tallies, own, systems, options, kept):
    """docs/compatibility.md."""
    projects = kept["project"]
    order = {project: index for index, project in enumerate(projects)}
    unrecorded = [(name, directory) for name, directory in names if not tallies[directory]]
    original = [(name, directory) for name, directory in names
                if tallies[directory] and kept["program"].get(name) != "none"]
    groups = defaultdict(lambda: {"names": [], "packages": set(), "cases": {}})
    for name, directory in original:
        for (project, version, package), count in tallies[directory].items():
            group = groups[project, version]
            group["names"].append(name)
            group["packages"].add(package)
            group["cases"][directory, package] = count
    directories = dict.fromkeys(directory for _, directory in names)
    several = [(name, directory) for name, directory in original
               if len({row[:2] for row in tallies[directory]}) > 1]
    used = {project for project, _ in groups}
    out = ["<!-- Written by `python3 scripts/reference-versions.py`. Do not edit it by hand. -->", "",
           "# The versions Wonderland is compared with", ""]
    out += para(f"""Wonderland claims compatibility with the versions named here, not with whatever is
        newest. When a project releases a new version, nothing here speaks for it until its
        output has been captured and compared.""")
    out += para(f"""Each version was read from the records that captures keep, in
        `userland/COMMAND/suite/golden/ORACLE`: a case's row names the original that gave the
        expected output, or that read ours back, and its version. {len(names)} names are
        installed, second spellings such as `mkfs-ext2` for `mkfs.ext2` included. {len(original)} of
        them have such records, from {len(used)} projects, and {len(unrecorded)} have none. Being
        listed does not mean that every option works: see the [status](../README.md#status).""")
    out += para(f"""An original gave a case's expected output when its bytes are in it, or its form is,
        where the values are the system's own. Some records name an original that could not do that,
        because it needs a console, for example, or whose answer ours does not follow, such as
        its usage text. Those {sum(sum(own[directory].values()) for directory in directories)} cases are Wonderland's own.
        They count for no version here, and are [listed below](#cases-that-the-original-did-not-give).""")
    out += ["## By project", ""]
    out += para("""A project's name links to where it announces new versions. The cases are the
        recorded cases of these commands' suites. A name without a suite of its own, such as
        `linux32`, which is `setarch`, shares its program's cases, which are counted once.""")
    out += table(("Project", "Version", "Package it was run from", "Cases", "Commands"), [
        (f"[{project}]({projects[project]})", version, cell(sorted(group["packages"])),
         f"{sum(group['cases'].values()):,}", ticked(dict.fromkeys(group["names"])))
        for (project, version), group in sorted(
            groups.items(), key=lambda item: (order[item[0][0]], -len(item[1]["names"])))])
    out += [""]
    for name, text in kept["note"].items():
        if name not in dict(unrecorded + several):
            out += para(f"`{name}`: {text}")
    out += ["## Programs measured against more than one version", ""]
    out += para("""Where these are versions of one project, the program should settle on one of them,
        with its other cases captured again. A program can also have different expected output on
        one system: see [the next section](#cases-that-differ-by-system).""")
    out += table(("Program", "Versions, with the cases from each", "Note"), [
        (f"`{name}`", ", ".join(f"{project} {version} ({count})" for (project, version, _), count
                                in tallies[directory].most_common()), kept["note"].get(name, ""))
        for name, directory in several])
    out += ["", "## Cases that differ by system", ""]
    out += para("""These cases have expected output of their own on macOS, FreeBSD, Linux, or x86-64, in
        `userland/COMMAND/suite/hosts/`. A new version of that system can change it, whatever the
        original does. Some cases of `dnsdomainname`, `groups`, `hostname`, `logname`, and
        `whoami` are compared with what the system's own tools print when the case runs.""")
    out += table(("Program", "System", "Cases", "Version", "Where the output came from"), [
        (f"`{directory}`", SYSTEMS[system], count, version, origin)
        for directory in directories for system, count, version, origin in systems[directory]])
    out += ["", "## Cases that the original did not give", ""]
    out += para("""The row in `ORACLE` for each of these cases names the original, and says what it
        printed instead or why it could not run the case. Their expected output was written by
        hand.""")
    out += table(("Program", "Original that the record names", "Its other cases", "Our own cases"), [
        (f"`{directory}`", cell(f"{project} {version}" for project, version, _ in own[directory]),
         sum(tallies[directory].values()), ticked(kept["own"][directory]))
        for directory in directories if own[directory]])
    out += ["", "## Programs with no original, or no record of one", ""]
    for name, project in kept["program"].items():
        if project == "none":
            seen = ", ".join(f"{count} of its cases are compared with {row[0]} {row[1]} ({row[2]})"
                             for row, count in tallies[dict(names)[name]].items())
            out += para(f"`{name}` is Wonderland's own and stands in for no program. {seen}.")
    out += para("No original gave the expected output of a case of the programs below, so they "
                "claim no version. Their cases were written by hand.")
    out += table(("Program", "Project", "Cases", "Note"), [
        (f"`{name}`", f"[{project}]({projects[project]})",
         len(json.loads((USERLAND / directory / "suite/manifest.json").read_text())["cases"]),
         kept["note"].get(name, ""))
        for name, directory in unrecorded for project in [project_of(name, own[directory], kept)]])
    lists = defaultdict(list)
    for name, directory in names:
        if options[name] not in ("unknown", "own", "none"):
            lists[tallies[directory].most_common(1)[0][0][0], options[name]].append(name)
    known = sum(len(group) for group in lists.values())
    own = [name for name, _ in names if options[name] == "own"]
    unknown = sum(option == "unknown" for option in options.values())
    out += ["", "## Where the option lists came from", ""]
    out += para(f"""[`tools/breplay/options.tsv`](../tools/breplay/options.tsv) lists each program's
        options, but not the version of the manual that the list was made from. A suite's notes
        show that version for {known} names, below. The lists of {' and '.join(map(ticked, zip(own)))}
        are of our own manuals' options, and `psh` has no original manual. For the other
        {unknown} names the version is unknown.""")
    out += table(("Project", "Manual", "Commands"), [
        (project, version, ticked(group)) for (project, version), group in
        sorted(lists.items(), key=lambda item: order[item[0][0]])])
    out += ["", "## Shared suites and batteries", ""]
    out += para("""The commands' shared libraries and the shell batteries have records of their own,
        which the tables above leave out. A battery's row counts commands, not cases.""")
    shared = [*sorted(USERLAND.glob("crates/*/suite/golden/ORACLE")),
              *sorted(USERLAND.glob("batteries/*/golden/ORACLE"))]
    out += table(("Records", "Versions, with the rows from each"), [
        (f"`{path.relative_to(USERLAND).parts[1]}`",
         ", ".join(f"{project} {version} ({count})" for (project, version), count in merged))
        for path in shared
        for merged in [sorted(merge(records(path, kept)[0]).items(), key=lambda item: order[item[0][0]])]
        if merged])
    out += ["", "## For machines", ""]
    out += para("""[`compatibility.tsv`](compatibility.tsv) holds the same facts, tab-separated, with
        a row for each installed name:""")
    out += ["- `program`: the installed name;",
            "- `project`, `version`, and `package`: the original's project, its upstream version, and",
            "  the exact package it was run from;",
            "- `cases`: how many recorded cases came from that package, where one that was captured from",
            "  two packages, for two systems, counts for each;",
            "- `announced`: where the project announces new versions;",
            "- `option_list`: the version of the manual that the option list came from, or `own` for",
            "  our own manual;",
            "- `own_cases`: how many recorded cases the original did not give;",
            "- `systems`: each system with expected output of its own, the number of those cases, and",
            "  in parentheses the version of the system or package that they came from.", ""]
    out += para("""A program measured against several packages has a list in each of `project`,
        `version`, `package`, `cases`, and `announced`, separated by a semicolon and a space, in
        one order: the package with the most cases first. `systems` is a list of the same form, in
        an order of its own. `none` means that there is nothing to name, and `unknown` that no
        record says. Homebrew's records give a version but not the package's revision.""")
    return "\n".join(out).rstrip() + "\n"


def project_of(name, not_given, kept):
    """The project of a program that no original gave a case for."""
    return kept["program"].get(name) or next(iter(not_given))[0]


def merge(tally):
    """A tally by project and version, whichever package they came from."""
    merged = Counter()
    for (project, version, _), count in tally.items():
        merged[project, version] += count
    return merged


def main():
    if len(sys.argv) > 1:
        sys.exit(__doc__)
    kept = hand_kept()
    names = installed_names()
    tallies, own = {}, {}
    for _, directory in names:
        tallies[directory], own[directory] = command_records(directory, kept)
    systems = {directory: system_cases(directory, kept) for directory in tallies}
    if missing := [name for name, directory in names if not tallies[directory]
                   and not own[directory] and name not in kept["program"]]:
        sys.exit(f"{HAND.name}: add a program line for {', '.join(missing)}")
    options = option_lists(names, tallies, kept)
    lines = ["\t".join(COLUMNS)]
    for name, directory in names:
        rows = [(*row, str(count), kept["project"][row[0]])
                for row, count in tallies[directory].most_common()]
        if not rows:
            project = project_of(name, own[directory], kept)
            rows = [(project, "none", "none", "0", kept["project"][project])]
        differ = "; ".join(f"{system} {count} ({version})"
                           for system, count, version, _ in systems[directory])
        lines.append("\t".join([name, *("; ".join(column) for column in zip(*rows)), options[name],
                                str(sum(own[directory].values())), differ or "none"]))
    (ROOT / "docs/compatibility.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8")
    (ROOT / "docs/compatibility.md").write_text(
        document(names, tallies, own, systems, options, kept), encoding="utf-8")


if __name__ == "__main__":
    main()
