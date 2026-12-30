#!/usr/bin/env python3
"""Write the table from which bash and psh complete the words of a command.

    python3 scripts/completions.py            # write userland/crates/bu-complete/table.tsv
    python3 scripts/completions.py --check    # say whether it is up to date
    python3 scripts/completions.py --guessed  # list the options that no manual page names

An option, its value, and the kind of that value come from the manual page in userland/man/pages.
The other spellings of an option, and whether it takes a value, come from tools/breplay/options.tsv.
What neither of them says is in userland/crates/bu-complete/own.tsv, whose first lines describe it.

The table has a line for each command, sorted by bytes: NAME, tab, the kinds of its operands, tab, and
its options. The last kind is also the one of all later operands. After another tab come the kinds
that the operands have after some options, as `-e,-f>file`, with semicolons between such groups.
An option ends with a mark if it takes a value, and the kind of the value follows:

    --all       no value
    -f:file     the value is the next word, or the rest of this one
    --file=dir  the same for a long option, and the completion puts the equals sign
    --color?x,y a value is optional, and is a part of this word

A kind is a name of own.tsv, words with commas between them, `-` for a value that no list has, or
nothing if the page does not say. A line `NAME, tab, =OTHER` has all of the line of OTHER. The words
after the first in NAME are commands of the command before them, as in `ip address`. A line `@NAME` has
the words of a kind.
"""

import re
import runpy
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANUAL = ROOT / "userland/man/pages"
CRATE = ROOT / "userland/crates/bu-complete"
TABLE = CRATE / "table.tsv"
PAGES = runpy.run_path(str(ROOT / "scripts/command-pages.py"), run_name="pages")
MARKS = ":=?"
# What stands for something else in the pages, as in kill -SIGNAL.
STANDS = re.compile(r"-SIGNAL|-newerXY|--expand-OPTION")
TOKEN = re.compile(r"([^\s:=?]+|-\?)(?:([:=?])(\S*))?")


def rows(path):
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.strip() and not line.startswith("#"):
            yield line.split("\t")


def terms(blocks):
    for block in blocks:
        if block[0] == "item":
            yield from map(PAGES["plain"], block[1])
            yield from terms(block[2])


def value_of(text):
    """The mark of an option from what follows it in a page, and the name of its value."""
    text = text.strip() if text.startswith(" ") else text
    if not text or re.match(r"(?:through|\.\.\.|[-;(])", text):
        return "", ""
    mark = "?" if text.startswith("[") else "=" if text.startswith("=") else ":"
    return mark, re.sub(r"[\[\]]|\.\.\.$", "", text).strip("= ,")


def options_of_page(name, path):
    """For each option of a page, its mark and the name of its value, and the groups of spellings."""
    found, groups = {}, []
    for title, blocks in PAGES["sections"](path.read_text(encoding="utf-8")):
        if title.startswith("EXAMPLE"):
            continue
        for term in terms(blocks):
            if not re.match(r"--?[^\s-]", term):
                continue
            group = []
            for part in re.split(r",\s+(?=-)|,(?=-)|\s+\|\s+(?=-)|\s(?:and|or)\s+(?=-)", term):
                match = re.fullmatch(r"(--?[^\s=\[,]+)(.*)", part)
                if not match or STANDS.fullmatch(match[1]) or not re.fullmatch(r"-[^-\s]|--?[A-Za-z0-9][\w.+-]*", match[1]):
                    continue
                joined = re.fullmatch(r"(-\w)([A-Z]{4,})", match[1])
                option, rest = joined.groups() if joined else match.groups()
                group.append((option, *value_of(" " + rest if joined else rest)))
            values = {(mark, value) for _, mark, value in group if mark}
            # GNU's way to write it: -n, --lines=N.
            shared = values.pop() if len(values) == 1 else ("", "")
            aliases = sum(option.startswith("--") for option, _, _ in group) <= 1 and len(group) == 2
            for option, mark, value in group:
                if not mark and shared[0] and aliases:
                    mark, value = shared
                    mark = ":" if mark == "=" and not option.startswith("--") else mark
                if option not in found or not found[option][0]:
                    found[option] = (mark, value)
            groups.append([option for option, _, _ in group])
    return found, groups


def commands_of_page(own, path):
    """The commands that a page has as `NAME (SHORT) [-abc] [-t VALUE]`, with their options."""
    for title, blocks in PAGES["sections"](path.read_text(encoding="utf-8")):
        for term in terms(blocks) if title == "COMMANDS" else ():
            names, _, rest = term.partition(" [")
            for name in re.findall(r"(?:^|, )([a-z]+(?:-[a-z]+)+)", names):
                options = {f"-{letter}": "" for letters in re.findall(r"\[-(\w+)\]", f"[{rest}") for letter in letters}
                for option, value in re.findall(r"\[(-\w) ([^\]]+)\]", f"[{rest}"):
                    options[option] = f":{own.kind(value) or ''}"
                yield name, sorted(option + value for option, value in options.items())


def keywords_of_page(path):
    """The keywords of a file, which are the terms with a capital letter."""
    lines = path.read_text(encoding="utf-8").splitlines()
    terms = [match for line, before in zip(lines[1:], lines) if before in (".TP", ".TQ")
             for match in re.findall(r"^\.BR? (.*)", line)]
    return sorted({word for term in terms for word in re.findall(r"\b[A-Z][a-z]\w+", term)})


def known_options():
    """The options of options.tsv: for each command, groups of (spelling, mark)."""
    known = {}
    for row in rows(ROOT / "tools/breplay/options.tsv"):
        groups = []
        for group in (row + ["", ""])[2].split():
            # A command here can take --E for -E, which nobody means.
            spelled = [(option.rstrip(":?") or option, option[len(option.rstrip(":?")):])
                       for option in group.split(",") if re.match(r"-[^-]|--[^:?]{2}", option)]
            if spelled:
                groups.append(spelled)
        for name in row[0].split(","):
            known[name] = groups
    return known


class Own:
    """own.tsv: the kinds that the names of values have, and what the pages do not say."""

    def __init__(self):
        self.values, self.commands, self.kinds, self.lists, self.without = {}, {}, set(), {}, set()
        self.after = {}
        for row in rows(CRATE / "own.tsv"):
            what, names, *rest = row
            if what == "kind":
                self.kinds.update(names.split())
            elif what == "value":
                for name in names.split():
                    self.values[name] = rest[0]
            elif what == "list":
                named = re.fullmatch(r"(\w+)\.5", rest[0])
                words = "=,".join([*keywords_of_page(MANUAL / "man5" / rest[0]), ""])[:-1] if named else rest[0]
                self.lists[names] = words
                self.kinds.add(names)
            elif what == "without":
                self.without.update((name, option) for name in names.split(",") for option in rest[0].split())
            elif what == "with":
                for name in names.split(","):
                    self.after.setdefault(name, []).append((rest[0].split(","), rest[1]))
            elif what == "command":
                operands, options = (rest + ["", ""])[:2]
                for name in names.split(","):
                    old = self.commands.get(name, ["", []])
                    self.commands[name] = [operands or old[0], old[1] + options.split()]
            else:
                raise SystemExit(f"own.tsv: unknown line {row}")

    def kind(self, value):
        """The kind of a value that a page calls so, or None if own.tsv does not know it."""
        if re.fullmatch(r"[\w-]+(?:[|][\w-]+)+", value) and value.lower() == value:
            return value.replace("|", ",")
        for name in (value, value.upper(), re.split(r"[\[ ,|:=]", value.upper())[0]):
            if name in self.values:
                return self.values[name]
        return None


def table(guessed=None):
    own, known = Own(), known_options()
    pages, links = {}, {}
    for path in sorted(MANUAL.glob("man[18]/*")):
        name = path.name.rsplit(".", 1)[0]
        source = path.read_text(encoding="utf-8")
        if source.startswith(".so"):
            links[name] = Path(source.split()[1]).name.rsplit(".", 1)[0]
        else:
            pages[name] = path
    for kind, name, program, *_ in (row + [""] for row in rows(ROOT / "userland/names.tsv")):
        if kind in ("link", "original") and program and name not in pages:
            links.setdefault(name, program)
    for name in sorted(set(links) & set(own.commands)):
        pages[name] = pages[links.pop(name)]
    result = {}
    for name in sorted({*pages, *own.commands} - set(links)):
        if name in result:
            continue
        found, groups = options_of_page(name, pages[name]) if name in pages else ({}, [])
        spaced = sum(mark == ":" for option, (mark, _) in found.items() if option.startswith("--"))
        equals = sum(mark == "=" for option, (mark, _) in found.items() if option.startswith("--"))
        long = ":" if spaced > equals else "="
        options = dict(found)
        for group in [*known.get(name, []), [("--help", "")], [("--version", "")]]:
            if name not in pages:
                break
            spellings = {option for option, _ in group}
            near = [found[option] for option, _ in group if option in found]
            near += [found[option] for other in groups if spellings & set(other)
                     for option in other if option in found]
            value = next((value for mark, value in near if mark), "")
            for option, mark in group:
                if option not in found and guessed is not None:
                    guessed.append((name, option))
                if mark == ":" and option.startswith("--"):
                    mark = found.get(option, ("",))[0].strip("?") or long
                its, own_value = found.get(option, ("", ""))
                options[option] = (mark, (own_value if its else value) if mark else "")
        for option in [option for option in options if (name, option) in own.without or STANDS.fullmatch(option)]:
            own.without.discard((name, option))
            del options[option]
        words = {}
        for option, (mark, value) in options.items():
            words[option] = mark + (own.kind(value) or "" if mark else "")
        operands, more = own.commands.get(name, ["", []])
        if "@commands" in more:
            for command, its in commands_of_page(own, pages[name]):
                own_operands, own_more = own.commands.pop(f"{name} {command}", ["-", []])
                result[f"{name} {command}"] = "\t".join([own_operands, " ".join([*its, *own_more])])
            more = [token for token in more if token != "@commands"]
        for token in more:
            if token.startswith("!"):
                if words.pop(token[1:], None) is None:
                    raise SystemExit(f"own.tsv: {name} has no {token[1:]}")
                continue
            option, mark, kind = TOKEN.fullmatch(token).groups()
            words[option] = (mark or "") + (kind or "")
        order = sorted(words, key=lambda option: (option.lstrip("-").lower(), option))
        after = own.after.pop(name, [])
        for option in (option for options, _ in after for option in options):
            if option not in words:
                raise SystemExit(f"own.tsv: {name} has no {option}")
        others = [kind for _, kinds in after for kind in kinds.split()]
        for kind in [*operands.split(), *others, *(word.lstrip(MARKS) for word in words.values())]:
            for part in kind.split("|"):
                if part and "," not in part and part != "-" and part.lstrip("+") not in own.kinds:
                    raise SystemExit(f"{name}: unknown kind {part}")
        after = ";".join(f"{','.join(options)}>{kinds}" for options, kinds in after)
        result[name] = f"{operands}\t{' '.join(option + words[option] for option in order)}\t{after}"
    if own.without:
        raise SystemExit(f"own.tsv: no such options: {sorted(own.without)}")
    if own.after:
        raise SystemExit(f"own.tsv: no such commands: {sorted(own.after)}")
    result.update({f"@{name}": f"{words}\t" for name, words in own.lists.items()})
    for name, program in links.items():
        while program in links:
            program = links[program]
        if program in result:
            result[name] = result[program]
    first = {}
    for name in sorted(result, key=lambda name: (name in links, name)):
        text = result[name]
        if len(text) >= 24 and first.setdefault(text, name) != name and " " not in name:
            result[name] = f"={first[text]}"
    names = sorted(result, key=lambda name: name.encode())
    return "".join(f"{name}\t{result[name]}".rstrip("\t") + "\n" for name in names)


def main():
    if sys.argv[1:] == ["--guessed"]:
        guessed = []
        table(guessed)
        print("\n".join(f"{name}\t{option}" for name, option in guessed))
        return
    text = table()
    if sys.argv[1:] == ["--check"]:
        if TABLE.read_text(encoding="utf-8") != text:
            raise SystemExit(f"{TABLE.relative_to(ROOT)} is out of date: run scripts/completions.py")
    elif sys.argv[1:]:
        raise SystemExit(__doc__)
    else:
        TABLE.write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
