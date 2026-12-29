#!/usr/bin/env python3
"""Write docs/compatibility.tsv and docs/compatibility.md: the exact version of the original
that each command is compared with, beside the version in Debian stable, which is the goal.

    python3 scripts/reference-versions.py          # write the two documents
    python3 scripts/reference-versions.py stable   # read Debian stable's versions again first

The versions come from the records that captures keep (userland/COMMAND/suite/golden/ORACLE),
and the names from userland/core.tsv and names.tsv. scripts/reference-projects.tsv holds what those cannot
say. A package that it does not name stops the script, which then says what to add.
scripts/debian-stable.tsv holds Debian stable's versions. `stable` rewrites it from Debian's
package index, read in the Debian image that tools/bcapture/linux.Dockerfile pins, so it
needs Docker and the network.
docs/compatibility.md describes the table's columns.
"""

import json
import re
import subprocess
import sys
import textwrap
from collections import Counter, defaultdict
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
USERLAND = ROOT / "userland"
HAND = ROOT / "scripts/reference-projects.tsv"
STABLE = ROOT / "scripts/debian-stable.tsv"
RENAMED = USERLAND / "renamed.tsv"
COLUMNS = ("program", "project", "version", "package", "cases", "announced", "option_list",
           "own_cases", "systems", "stable_version", "stable_package", "standing")
NONE = ("none", "none", "none")
# The release, the packages, and the files in the directories of commands, from Debian's index.
# It is the arm64 index, as the captures are, whatever machine reads it.
INDEX = r"""set -e
{ apt-get update && apt-get install -y --no-install-recommends apt-file; } >&2
echo '#clear APT::Architectures; APT::Architectures "arm64"; APT::Architecture "arm64";' \
    > /etc/apt/apt.conf.d/99arm64
cd /var/lib/apt/lists
rm -f *_debian*
apt-get update >&2
sed -n 's/^\(Version\|Codename\): //p' *_debian_dists_stable_InRelease
echo ==
apt-cache dumpavail | grep -E '^(Package|Source|Version): |^$'
echo ==
/usr/lib/apt/apt-helper cat-file *Contents* | grep -E '^(usr/)?s?bin/'
"""
HOMEBREW = "unknown (Homebrew)"
SYSTEMS = {"breenix": "Breenix", "freebsd": "FreeBSD", "linux": "Linux", "macos": "macOS", "x86_64": "x86-64"}
MANUAL = re.compile(r"manpages\.debian\.org/\w+/([^/\s]+)/([^/\s]+?)\.\d\w*\.")


def hand_kept():
    """scripts/reference-projects.tsv: each kind of line, by its first field."""
    kept = defaultdict(dict)
    for line in HAND.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        kind, name, *rest = line.split("\t")
        if kind == "absent":
            kept[kind].update(dict.fromkeys(name.split(), rest[0]))
        elif kind == "image":
            for command in rest[0].split():
                kept[kind][name, command] = rest[1]
        elif kind == "project":
            kept[kind][name] = rest[0]
            for package in rest[1].split() if len(rest) > 1 else ():
                kept["package"][package] = name
        elif kind == "own":
            kept[kind][name] = rest[0].split()
        elif kind in ("capture", "data", "system"):
            kept[kind][name] = [*kept[kind].get(name, []), rest]
        else:
            kept[kind][name] = rest[0]
    return kept


def installed_names():
    """(name, package directory) for each name that scripts/install.sh installs, sorted."""
    core = (USERLAND / "core.tsv").read_text(encoding="utf-8").splitlines()
    names = [(name, name) for name in core if name and name[0] != "#" and "/" not in name]
    rows = (USERLAND / "names.tsv").read_text(encoding="utf-8").splitlines()
    return sorted(names + [tuple(row.split("\t")[1:]) for row in rows if row.startswith("link\t")])


def upstream(package):
    """(package name, upstream version) of a Debian, Fedora, or Alpine package version."""
    name, version = package.split(" ", 1)
    version = re.sub(r"^\d+:", "", version)
    if "+really" in version:
        name, version = f"{name}+really", version.split("+really", 1)[1]
    if "-" in version:
        version = version.rsplit("-", 1)[0]
    return name, re.sub(r"\+(?:dfsg|ds|deb)[\du]*$", "", version)


def read_stable(names, kept):
    """Write scripts/debian-stable.tsv: the packages of Debian stable that are built from the
    source of a project's packages, where the hand-kept file names the package, or it has one of
    our commands."""
    dockerfile = (ROOT / "tools/bcapture/linux.Dockerfile").read_text(encoding="utf-8")
    image = re.search(r"^FROM (debian:stable-slim@sha256:\w+)$", dockerfile, re.M)[1]
    index = subprocess.run(["docker", "run", "--rm", image, "sh", "-c", INDEX],
                           check=True, stdout=subprocess.PIPE, text=True).stdout
    release, stanzas, files = index.split("==\n")
    packages, sources, owners, commands = {}, {}, defaultdict(set), defaultdict(list)
    for stanza in stanzas.split("\n\n"):
        if fields := dict(line.split(": ", 1) for line in stanza.splitlines()):
            source = fields.get("Source", fields["Package"]).split()[0]
            packages[fields["Package"]] = fields["Version"], source
    # A package that two projects list, such as login, is the first one's: Debian 13's.
    listed = {}
    for package, project in kept["package"].items():
        listed.setdefault(package.split("+")[0], project)
    for package in listed.keys() & packages.keys():
        sources[packages[package][1]] = listed[package]
    for line in files.splitlines():
        path, places = line.rsplit(None, 1)
        owners[path.rsplit("/", 1)[1]].update(place.rsplit("/", 1)[1] for place in places.split(","))
    rows = [row.split("\t") for row in RENAMED.read_text(encoding="utf-8").splitlines()]
    originals = {row[0]: row[1] for row in rows if not row[0].startswith("#")}
    for ours, _ in names:
        name = originals.get(ours, ours)
        # A command that Debian's alternatives choose is there under a longer name: which.gnu.
        for package in owners.get(name) or [package for path in owners if path.startswith(name + ".")
                                            for package in owners[path]]:
            commands[package].append(ours)
    lines = ["# Debian stable's packages, written by `python3 scripts/reference-versions.py stable`.",
             "# release, its version, its codename, and the day that its package index was read",
             "# package, its project, its name, its version, and which of our commands it has",
             "\t".join(["release", *release.split(), date.today().isoformat()])]
    for package, (version, source) in sorted(packages.items()):
        if source in sources and (package in listed or commands[package]):
            lines.append("\t".join(["package", sources[source], package, version,
                                    " ".join(dict.fromkeys(commands[package]))]))
    STABLE.write_text("\n".join(lines) + "\n", encoding="utf-8")


def stable_packages():
    """(release, rows): a (project, upstream version, exact package) row, as reference() gives,
    by (command, project), by (command, None) for any project, and by the package's name."""
    release, rows = [], {}
    for line in STABLE.read_text(encoding="utf-8").splitlines():
        kind, *fields = line.split("\t")
        if kind == "release":
            release = fields
        elif kind == "package":
            project, name, version, commands = fields
            package = f"{name} {version}"
            row = project, upstream(package)[1], package
            rows[upstream(package)[0]] = row
            for command in commands.split():
                rows.setdefault((command, project), row)
                rows.setdefault((command, None), row)
    return release, rows


def in_stable(name, seen, kept, stable):
    """The row of the Debian stable package that has the original of a command, or None. It is a
    package of a project that the records name, or else of another one, as for crond. The index
    does not show links that a package makes when it is installed, such as vi, or our second
    spellings. Those count as in a package that their records name, if stable has it, so a
    command that such a package lacks needs an absent line in the hand-kept file."""
    for project, _, _ in seen:
        if row := stable.get((name, project)):
            return row
    if name in kept["absent"]:
        return None
    if row := stable.get((name, None)):
        return row
    return next((stable[package] for row in seen if row != NONE
                 for package in upstream(row[2])[:1] if package in stable), None)


def beside(name, row, goal, kept, stable):
    """The version in Debian stable that a row of a command stands beside, or "no package". It
    names the project too where that is not the row's: another project's program is never the
    same, whatever its version, unless it only read our output back."""
    if not goal:
        return "no package"
    if row[0] == goal[0]:
        return goal[1]
    package = upstream(row[2])[0]
    if row[0] == kept["reader"].get(name) and package in stable:
        return stable[package][1]
    return f"{goal[0]} {goal[1]}"


def standing(name, tally, goal, kept, stable):
    """How a command stands against the goal: the last column of compatibility.tsv."""
    if kept["program"].get(name) == "none":
        return "own"
    if not tally:
        return "not compared"
    if not goal:
        return "no package"
    return "same" if all(beside(name, row, goal, kept, stable) == row[1] for row in tally) else "other"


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
    """How many rows of an ORACLE file name each reference, and the cases of the other rows:
    those in own, whose expected output that reference did not give, and those that name none."""
    lines = path.read_text(encoding="utf-8").splitlines() if path.exists() else []
    given, not_given, left = Counter(), defaultdict(list), set(own)
    for line in lines:
        if line.strip() and not line.startswith("#"):
            case, row = line.split("\t")[0], reference(line, kept)
            if row and case not in own:
                given[row] += 1
            else:
                not_given[row or NONE].append(case)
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


# What the words of `breenix-unsupported` in hosts.tsv stand for.
LACKS = {
    "deadline-scheduling": "Deadline scheduling (SCHED_DEADLINE)",
    "ip-tunnels": "IP tunnels, and so the device `tunl0`",
    "noatime-attribute": "The file attribute `A`",
    "sysctl-keys": "Some keys of `/proc/sys`",
}


def not_for_breenix(directories):
    """The cases that need what Breenix lacks on purpose, by the word for it and the program."""
    found = defaultdict(list)
    for directory in directories:
        path = USERLAND / directory / "suite/hosts.tsv"
        for line in path.read_text(encoding="utf-8").splitlines() if path.exists() else ():
            case, field, value = line.split("\t")[:3]
            if field == "breenix-unsupported":
                found[value, directory].append(case)
    return found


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


def listed(names):
    *first, last = map(ticked, zip(names))
    return ", ".join(first) + "," * (len(first) > 1) + " and " * bool(first) + last


def table(heads, rows):
    return ["| " + " | ".join(heads) + " |", "|" + "---|" * len(heads),
            *("| " + " | ".join(str(field) for field in row) + " |" for row in rows)]


def para(text):
    return [*textwrap.wrap(" ".join(text.split()), 90, break_long_words=False,
                           break_on_hyphens=False), ""]


def document(names, tallies, own, systems, options, goals, standings, release, stable, kept):
    """docs/compatibility.md."""
    projects = kept["project"]
    ours = [name for name, _ in names if standings[name] == "own"]
    order = {project: index for index, project in enumerate(projects)}
    unrecorded = [(name, directory) for name, directory in names
                  if not tallies[directory] and name not in ours]
    original = [(name, directory) for name, directory in names
                if tallies[directory] and kept["program"].get(name) != "none"]
    groups = defaultdict(lambda: {"names": [], "packages": set(), "cases": {}})
    for name, directory in original:
        for (project, version, package), count in tallies[directory].items():
            row = project, version, package
            group = groups[project, version, beside(name, row, goals[name], kept, stable)]
            group["names"].append(name)
            group["packages"].add(package)
            group["cases"][directory, package] = count
    directories = dict.fromkeys(directory for _, directory in names)
    other = [(name, directory) for name, directory in original if standings[name] == "other"]
    absent = [(name, directory) for name, directory in original if standings[name] == "no package"]
    stands = Counter(standings.values())
    debian = f"Debian {release[0].split('.')[0]}"
    used = {group[0] for group in groups}
    out = ["<!-- Written by `python3 scripts/reference-versions.py`. Do not edit it by hand. -->", "",
           "# The versions Wonderland is compared with", ""]
    out += para(f"""The goal is for every command to match the version in the current Debian stable,
        which is {debian} ({release[1]}) today, and to follow it as it updates. This page says what
        each command was really compared with, and Wonderland claims no other version. When Debian
        stable moves to a new one, nothing here speaks for it until its output has been captured and
        compared.""")
    out += para(f"""Debian stable's versions are those in its package index, Debian {release[0]} with its
        updates and security updates, on {release[2]}. The original's own version decides, so the
        revision of Debian's package can differ. The {len(names)} installed names stand like this:""")
    out += table(("Names", "Compared with"), [
        (stands["same"], "Debian stable's version, in every recorded case"),
        (stands["other"], "[another version](#commands-on-another-version), or another project's "
                          "program, in some cases or all"),
        (stands["no package"], "[another source's version](#commands-that-debian-stable-does-not-have), "
                               "because no package in Debian stable has the command"),
        (stands["not compared"], "[no original yet](#programs-with-no-original-or-no-record-of-one)"),
        (stands["own"], f"nothing to match: {listed(ours)} are Wonderland's own")])
    out += [""]
    out += para(f"""Each version was read from the records that captures keep, in
        `userland/COMMAND/suite/golden/ORACLE`: a case's row names the original that gave the
        expected output, or that read ours back, and its version. {len(names)} names are
        installed, second spellings such as `mkfs-ext2` for `mkfs.ext2` included. {len(original)} of
        them have such records, from {len(used)} projects, and {len(unrecorded)} have none. Being
        listed does not mean that every option works: see the [status](../README.md#status).""")
    written = sum(len(cases) for directory in directories for cases in own[directory].values())
    out += para(f"""An original gave a case's expected output when its bytes are in it, or its form is,
        where the values are the system's own. Some records name an original that could not do that,
        because it needs a console, for example, or whose answer ours does not follow, such as
        its usage text, and some name none. Those {written} cases are Wonderland's own.
        They count for no version here, and are [listed below](#cases-that-the-original-did-not-give).""")
    out += ["## By project", ""]
    out += para("""A project's name links to where it announces new versions. The cases are the
        recorded cases of these commands' suites. A name without a suite of its own, such as
        `linux32`, which is `setarch`, shares its program's cases, which are counted once. Where
        the version in Debian stable has a project's name before it, the command there is that
        project's, not the one that these cases were run from.""")
    heads = "Project", "Version", debian, "Package it was run from", "Cases", "Commands"
    out += table(heads, [
        (f"[{project}]({projects[project]})", version, "same" if goal == version else goal,
         cell(sorted(group["packages"])), f"{sum(group['cases'].values()):,}",
         ticked(dict.fromkeys(group["names"])))
        for (project, version, goal), group in sorted(
            groups.items(), key=lambda item: (order[item[0][0]], -len(item[1]["names"])))])
    out += [""]
    for name, text in kept["note"].items():
        if name not in dict(unrecorded + other):
            out += para(f"`{name}`: {text}")

    def versions(directory):
        return ", ".join(f"{project} {version} ({count})" for (project, version), count
                         in merge(tallies[directory]).most_common())

    out += ["## Commands on another version", ""]
    out += para("""Some of these commands' cases, or all of them, came from a version that Debian
        stable does not have, or from another project's program than the one that has the name
        there. Those cases are to be captured again from Debian stable's.""")
    out += table(("Program", "Versions, with the cases from each", debian, "Note"), [
        (f"`{name}`", versions(directory), " ".join(goals[name][:2])
         if goals[name][0] not in {row[0] for row in tallies[directory]} else goals[name][1],
         kept["note"].get(name, ""))
        for name, directory in other])
    out += ["", "## Commands that Debian stable does not have", ""]
    out += para("""No package in Debian stable has the original of these commands, so each is compared
        with the named version from another source.""")
    out += table(("Program", "Version, with its cases", "Package", "Source, and why"), [
        (f"`{name}`", versions(directory), cell(sorted(row[2] for row in tallies[directory])),
         kept["absent"].get(name, "")) for name, directory in absent])
    out += ["", "## Cases that differ by system", ""]
    out += para("""These cases have expected output of their own on macOS, FreeBSD, Breenix, Linux, or x86-64, in
        `userland/COMMAND/suite/hosts/`. A new version of that system can change it, whatever the
        original does. Some cases of `dnsdomainname`, `groups`, `hostname`, `logname`, and
        `whoami` are compared with what the system's own tools print when the case runs.""")
    out += table(("Program", "System", "Cases", "Version", "Where the output came from"), [
        (f"`{directory}`", SYSTEMS[system], count, version, origin)
        for directory in directories for system, count, version, origin in systems[directory]])
    apart = not_for_breenix(directories)
    out += ["", "## Cases that are not for Breenix", ""]
    out += para(f"""Breenix's own documents name some things that it does not have.
        {sum(len(group) for group in apart.values())} cases need one of them, so its test runner
        leaves them out and counts them apart. A fault of Breenix is never a reason, and such a case fails there.
        They run on Linux like all others.""")
    out += table(("What Breenix does not have", "Program", "Cases"), [
        (LACKS[word], f"`{directory}`", ticked(sorted(cases)))
        for (word, directory), cases in sorted(apart.items())])
    out += ["", "## Cases that the original did not give", ""]
    out += para("""The row in `ORACLE` for each of these cases names the original, or `none`, and says
        what the original printed instead or why it could not run the case. Their expected output
        was written by hand.""")
    out += table(("Program", "Original that the record names", "Its other cases", "Our own cases"), [
        (f"`{directory}`", cell("none" if row == NONE else f"{row[0]} {row[1]}" for row in own[directory]),
         sum(tallies[directory].values()),
         ticked(case for cases in own[directory].values() for case in cases))
        for directory in directories if own[directory]])
    out += ["", "## Programs with no original, or no record of one", ""]
    for name in ours:
        seen = ", ".join(f"{count} of its cases are compared with {row[0]} {row[1]} ({row[2]})"
                         for row, count in tallies[dict(names)[name]].items())
        out += para(f"`{name}` is Wonderland's own and stands in for no program."
                    + f" {seen}." * bool(seen))
    out += para("No original gave the expected output of a case of the programs below, so they "
                "claim no version. Their cases were written by hand.")
    out += table(("Program", "Project", debian, "Cases", "Note"), [
        (f"`{name}`", f"[{project}]({projects[project]})", goals[name][1] if goals[name] else "no package",
         len(json.loads((USERLAND / directory / "suite/manifest.json").read_text())["cases"]),
         kept["note"].get(name) or kept["absent"].get(name, ""))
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
        show that version for {known} names, below. The lists of {listed(own)}
        are of our own manuals' options, and `psh` has no original manual. For the other
        {unknown} names the version is unknown.""")
    out += table(("Project", "Manual", "Commands"), [
        (project, version, ticked(group)) for (project, version), group in
        sorted(lists.items(), key=lambda item: order[item[0][0]])])
    out += ["", "## Shared suites and batteries", ""]
    out += para("""The commands' shared libraries and the shell batteries have records of their own,
        which the tables above leave out. The goal is the same for them. A battery's row counts
        commands, not cases.""")
    shared = [*sorted(USERLAND.glob("crates/*/suite/golden/ORACLE")),
              *sorted(USERLAND.glob("batteries/*/golden/ORACLE"))]
    out += table(("Records", "Versions, with the rows from each"), [
        (f"`{path.relative_to(USERLAND).parts[1]}`",
         ", ".join(f"{project} {version} ({count})" for (project, version), count in merged))
        for path in shared
        for merged in [sorted(merge(records(path, kept)[0]).items(), key=lambda item: order[item[0][0]])]
        if merged])
    out += ["", "## Data that programs carry", ""]
    out += para("""These programs contain a list that others publish, unchanged. `NOTICE` has its
        terms.""")
    out += table(("Data", "Version", debian, "Programs", "File"), [
        (f"[{project}]({projects[project]})", version, "same" if version == goal else goal,
         ticked(programs.split()), f"`{path}`")
        for project, rows in kept["data"].items() for package, programs, path in rows
        for name, version in [upstream(package)] for goal in [stable[name][1]]])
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
            "  in parentheses the version of the system or package that they came from;",
            "- `stable_version` and `stable_package`: Debian stable's version of the original, which is",
            "  the goal, and the package that has it, or `none`;",
            "- `standing`: `same` for a command whose recorded cases all came from Debian stable's",
            "  version, `other` for one with cases from another version or another project's program,",
            "  `no package` for one that no package in Debian stable has, `not compared` for one with",
            f"  no record, and `own` for {listed(ours)}.", ""]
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
    if sys.argv[1:] not in ([], ["stable"]):
        sys.exit(__doc__)
    kept = hand_kept()
    names = installed_names()
    if sys.argv[1:]:
        read_stable(names, kept)
    release, stable = stable_packages()
    tallies, own = {}, {}
    for _, directory in names:
        tallies[directory], own[directory] = command_records(directory, kept)
    systems = {directory: system_cases(directory, kept) for directory in tallies}
    if missing := [name for name, directory in names if not tallies[directory]
                   and own[directory].keys() <= {NONE} and name not in kept["program"]]:
        sys.exit(f"{HAND.name}: add a program line for {', '.join(missing)}")
    options = option_lists(names, tallies, kept)
    goals, standings = {}, {}
    for name, directory in names:
        seen = [*(row for row, _ in tallies[directory].most_common()), *own[directory]]
        if name in kept["program"]:
            seen.append((kept["program"][name], "none", "none none"))
        goals[name] = in_stable(name, seen, kept, stable)
        standings[name] = standing(name, tallies[directory], goals[name], kept, stable)
    lines = ["\t".join(COLUMNS)]
    for name, directory in names:
        rows = [(*row, str(count), kept["project"][row[0]])
                for row, count in tallies[directory].most_common()]
        if not rows:
            project = project_of(name, own[directory], kept)
            rows = [(project, "none", "none", "0", kept["project"].get(project, "none"))]
        differ = "; ".join(f"{system} {count} ({version})"
                           for system, count, version, _ in systems[directory])
        lines.append("\t".join([name, *("; ".join(column) for column in zip(*rows)), options[name],
                                str(sum(map(len, own[directory].values()))), differ or "none",
                                *(goals[name] or NONE)[1:], standings[name]]))
    (ROOT / "docs/compatibility.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8")
    (ROOT / "docs/compatibility.md").write_text(
        document(names, tallies, own, systems, options, goals, standings, release, stable, kept),
        encoding="utf-8")


if __name__ == "__main__":
    main()
