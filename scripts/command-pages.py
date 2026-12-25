#!/usr/bin/env python3
"""Write docs/commands: a page for each command, and README.md, their index.

    python3 scripts/command-pages.py          # write every page and the index
    python3 scripts/command-pages.py ls cp    # write the pages of ls and cp, and the index

A page is made from the manual page in userland/man/pages, which is the only place to change
its text. The line of facts at its top comes from docs/compatibility.tsv, the command's suite,
and the table "Where a command works" in README.md. The index has the groups of the tables
under "Every command" there. This script stops at a macro or an escape of man(7) that it does
not know, and then says which.
"""

import json
import re
import runpy
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANUAL = ROOT / "userland/man/pages"
PAGES = ROOT / "docs/commands"
ESCAPES = {"-": "-", "&": "", "e": "\\", "\\": "\\", " ": " ", "|": "", "t": "\t"}
SPECIALS = {"bu": "•", "aq": "'", "ga": "`", "dq": '"', "lq": "“", "rq": "”", "oq": "‘", "cq": "’",
            "Eu": "€", "'a": "á", "ss": "ß", ":u": "ü", ":a": "ä", ",c": "ç"}
ESCAPE = re.compile(r"\\(?:f(.)|\*?\((..)|(.))")
# The headings that differ from the manual's, which are in capitals there.
TITLES = {"EXAMPLE": "Examples", "SYNOPSIS": "Usage", "SEE ALSO": "Related"}
SPELLINGS = {word.upper(): word for word in (
    "ACL AIX Asian East FTP IPv6 Kerberos MQTT RTMP RTSP SCP SFTP SMB SNTP TCP TLS VRF WebSocket").split()}
LIMITS = ("LIMITS", "LIMITATIONS", "BUGS", "DIFFERENCES")
# As many words of limits as can stand before the options without hiding them.
SHORT = 150
REFERENCE = re.compile(r"(?<![\w.+-])(\[|\w[\w.+-]*)\((\d)\w*\)")
# What is code wherever it stands: an option, a variable, NAME=VALUE, a path, a hidden file, a URL,
# an address, @FILE, and a word with an underscore.
CODE = re.compile(r"""(?<![\w/.$@=+~%\]-])(?:
    --?[A-Za-z0-9?\#][\w-]*(?:\[?=[^\s,;)]*)?
  | \$(?:\w+\$?|[@*\#?!$-]|\{[^\s}]+\}|\([^\s)]+\))
  | \w[\w.-]*=[^\s,;)"]+
  | @[A-Za-z0-9][\w-]*
  | \w+://[^\s,;)"]+
  | [\w.+-]+@[\w-]+\.[\w.-]+
  | ~?/(?:bin|boot|dev|etc|home|lib|proc|root|run|sbin|sys|tmp|usr|var)\b(?:/[\w.+@%*-]*)*
  | (?<!\[)(?:~/)?\.[a-z][\w./-]+
  | ~/[\w./-]+
  | \w*_(?:[\w.@-]*\w)?
)""", re.X)


# ---- Reading a manual page. Its text is a list of (character, font) pairs, with font B, I, or R.

def styled(text, font="R"):
    """The text of a line with its escapes resolved."""
    result, previous, start = [], font, 0
    for match in ESCAPE.finditer(text):
        result += [(char, font) for char in text[start:match.start()]]
        start = match.end()
        if match[1]:
            font, previous = (previous if match[1] == "P" else match[1]), font
        else:
            known, name = (SPECIALS, match[2]) if match[2] else (ESCAPES, match[3])
            if name not in known:
                raise ValueError(f"unknown escape {match[0]}")
            result += [(char, font) for char in known[name]]
    return result + [(char, font) for char in text[start:]]


def arguments(text):
    """The words of a macro's line, where double quotes hold a word together."""
    return [quoted.replace('""', '"') if quoted or not bare else bare
            for quoted, bare in re.findall(r'"((?:[^"]|"")*)"?|([^\s"]\S*)', text)]


def line_text(line):
    """The styled text of a line of text or of a macro that sets fonts."""
    if not line.startswith("."):
        return styled(line)
    macro, _, rest = line[1:].partition(" ")
    words = arguments(rest.strip())
    if macro in ("B", "I"):
        return styled(" ".join(words), macro)
    if re.fullmatch("[BIR]{2}", macro):
        return [pair for at, word in enumerate(words) for pair in styled(word, macro[at % 2])]
    raise ValueError(f"unknown macro .{macro}")


def plain(text):
    return "".join(char for char, _ in text)


def sections(source):
    """[title, blocks] for each section. A block is ("text", styled text), ("code", lines),
    ("heading", title), or ("item", terms, blocks), where a bullet is an item with no terms."""
    result, blocks, outer = [], None, []
    lines = iter(source.splitlines())
    for line in lines:
        macro, _, rest = line[1:].partition(" ") if line.startswith(".") else ("", "", "")
        if macro == "TH" or macro == "in":
            continue
        if macro in ("SH", "SS"):
            title = plain(styled(" ".join(arguments(rest))))
            if macro == "SH":
                result.append([title, []])
            outer = [result[-1][1]]
            blocks = outer[-1]
            if macro == "SS":
                blocks.append(("heading", title))
        elif macro == "PP":
            blocks = outer[-1]
            blocks.append(("text", []))
        elif macro == "sp":
            blocks.append(("text", []))
        elif macro == "TP" or macro == "IP" and rest.strip() and arguments(rest)[0]:
            term = line_text(next(lines)) if macro == "TP" else styled(arguments(rest)[0], "B")
            outer[-1].append(("item", [] if plain(term) == "•" else [term], []))
            blocks = outer[-1][-1][2]
        elif macro == "TQ":
            outer[-1][-1][1].append(line_text(next(lines)))
        elif macro == "IP" or macro == "RE":
            if macro == "RE":
                outer.pop()
            blocks = outer[-1][-1][2] if outer[-1] and outer[-1][-1][0] == "item" else outer[-1]
            blocks.append(("text", []))
        elif macro == "RS":
            outer.append(blocks)
        elif macro in ("EX", "nf"):
            code = []
            for inner in lines:
                if inner in (".EE", ".fi"):
                    break
                if inner not in (".EX", ".nf", ".PP"):
                    code.append(plain(line_text(inner)))
            blocks.append(("code", code))
        else:
            text = [("\n", "R")] if macro == "br" else line_text(line)
            if not blocks or blocks[-1][0] != "text":
                blocks.append(("text", []))
            words = blocks[-1][1]
            if words and words[-1][0] != "\n" and macro != "br":
                words.append((" ", "R"))
            words += text
    return result


# ---- Writing Markdown.

def escaped(text):
    return re.sub(r"[\\`*_\[<~$]|&(?=#|\w+;)", r"\\\g<0>", text)


def code(text):
    """A code span, with more backticks around it than there are inside."""
    fence = "`" * (1 + max(map(len, re.findall("`+", text)), default=0))
    space = " " if text.startswith("`") or text.endswith("`") else ""
    return f"{fence}{space}{text}{space}{fence}"


def anchor(title, seen):
    """The link to a heading. GitHub numbers the second one with the same title, and later ones."""
    link = "#" + re.sub(r"[^\w -]", "", title.lower()).replace(" ", "-")
    seen[link] += 1
    return f"{link}-{seen[link] - 1}" if seen[link] > 1 else link


def file_name(name, section):
    """`[` is a poor name for a file, so its page has the command's other spelling."""
    return ("bracket" if name == "[" else name) + (".5.md" if section == "5" else ".md")


class Page:
    """The manual page of one command, and its page in docs/commands."""

    known = {}  # the file name of each page, by name and section

    def __init__(self, path):
        self.path = path
        self.name, self.section = path.name.rsplit(".", 1)
        self.file = file_name(self.name, self.section)
        self.sections = [["EXAMPLE" if title == "EXAMPLES" else title, blocks]
                         for title, blocks in sections(path.read_text(encoding="utf-8"))]
        summary = " ".join(plain(self.blocks("NAME")[0][1]).split(" - ", 1)[1].split())
        self.summary = summary[0].upper() + summary[1:]
        self.titles = {title: self.title(title) for title, _ in self.sections}
        # A title in the text is a link, unless it can be another word there, such as FTP.
        named = [re.escape(title) for title in sorted(self.titles, key=len, reverse=True)
                 if title not in ("NAME", "SYNOPSIS", "DESCRIPTION", "OPTIONS", "COMMANDS", "EDITOR",
                                  "SECURITY", *SPELLINGS)]
        self.named = re.compile(rf"\b(?:{'|'.join(named) or '(?!)'})\b")
        self.order = self.in_order()
        self.links, seen = {}, Counter()
        anchor(self.name, seen)
        for title in self.order:
            self.links[title] = f"[{self.titles[title]}]({anchor(self.titles[title], seen)})"
            for block in self.blocks(title, "DESCRIPTION" if title == "SYNOPSIS" else title):
                if block[0] == "heading":
                    anchor(block[1], seen)

    def in_order(self):
        """The titles of the page's sections, in its order: examples and usage first, then limits,
        if they are short, and what the manual has, in its order."""
        first = ["EXAMPLE", "SYNOPSIS" if "SYNOPSIS" in self.titles else "DESCRIPTION"]
        rest = [title for title in self.titles if title not in (
            *first, "NAME", "DESCRIPTION", "SECURITY", "SEE ALSO")]
        limits = [title for title in rest if title in LIMITS]
        if len(self.words(*limits).split()) <= SHORT:
            rest.sort(key=lambda title: title not in limits)
        return [title for title in (*first, *rest, "SEE ALSO") if title in self.titles]

    def blocks(self, *titles):
        return [block for title, blocks in self.sections if title in titles for block in blocks]

    def title(self, title):
        """The heading of a section, in sentence case."""
        if title in TITLES:
            return TITLES[title]
        if title == "HOSTS" and re.search("macOS|FreeBSD|Breenix", self.words("HOSTS")):
            return "Where it works"
        text = re.sub(r"\w+", lambda word: SPELLINGS.get(word[0], word[0].lower()), title)
        return text[0].upper() + text[1:]

    def words(self, *titles):
        def text(blocks):
            for block in blocks:
                if block[0] == "text":
                    yield plain(block[1])
                elif block[0] == "item":
                    yield from text(block[2])
        return "\n".join(text(self.blocks(*titles)))

    def link(self, name, section):
        """The page of a command, if there is one and it is not this one. The original can have
        the page of a command in section 8 where ours is in section 1, or the other way round."""
        for place in ("1", "8") if section in "18" else (section,):
            file = self.known.get((name, place))
            if file and file != self.file:
                return file
        return None

    def inline(self, styled_text):
        """Markdown for the text of a paragraph."""
        text, result, at = plain(styled_text), "", 0
        while at < len(text):
            char, font = styled_text[at]
            if match := REFERENCE.match(text, at):
                # What macOS has under such a name is not ours.
                file = None if text[:at].endswith("Apple's ") else self.link(match[1], match[2])
                label = escaped(match[0])
                result += f"[{label}]({file})" if file else label
                at = match.end()
            elif match := self.named.match(text, at):
                result += self.links[match[0]]
                at = match.end()
            elif font != "R" and not char.isspace():
                end = at
                while end < len(text) and styled_text[end][1] == font and (
                        end == at or not REFERENCE.match(text, end)):
                    end += 1
                run = text[at:end].rstrip()
                if font == "I" and not re.search(r"[/_.~]", run):
                    result += f"*{escaped(run)}*"
                elif re.fullmatch(r"[A-Z][a-z ]+:", run):
                    result += f"**{run}**"
                else:
                    result += code(run)
                at += len(run)
            elif font == "R" and (match := CODE.match(text, at)):
                run = re.sub(r"(?<!\$)[.:?!'”]+$", "", match[0]) or match[0]
                result += code(run)
                at += len(run)
            else:
                result += "\\\n" if char == "\n" else escaped(char)
                at += 1
        return re.sub(r"^([-+#>=]|\d+(?=[.)]))", r"\\\1" if not text[:1].isdigit() else r"\1\\",
                      result.strip())

    def terms(self, term):
        """The terms of an item, each as code, or in bold when they are words."""
        text = plain(term)
        if term[0][1] == "R" and " " in text:
            return f"**{self.inline(term)}**"
        parts = re.findall(r"(?:^|, )((?:\(\w[^)]*\)|(?!, ).)+)", text)
        return ", ".join(f"**{code(part.strip())}**" for part in parts)

    def markdown(self, blocks):
        """The lines of blocks, with an empty line between two of them."""
        lines, before = [], None
        for block in blocks:
            if block[0] == "text":
                new = self.inline(block[1]).splitlines()
            elif block[0] == "heading":
                new = [f"### {escaped(block[1])}"]
            elif block[0] == "code":
                word = block[1][0].split(" ")[0]
                shell = (word, "1") in self.known or (word, "8") in self.known
                new = ["```" + "sh" * shell, *block[1], "```"]
            else:
                inner = self.markdown(block[2])
                if block[1]:
                    head = [", ".join(map(self.terms, block[1]))]
                    if inner and block[2][0][0] == "code":
                        head.append("")
                    elif inner:
                        head[0] += "\\"
                    inner = head + inner
                new = ["- " + inner[0], *("  " + line if line else "" for line in inner[1:])]
            if not new:
                continue
            tight = before == block[0] == "item" and not block[1]
            lines += ["", *new] if lines and not tight else new
            before = block[0]
        return lines

    def usage(self):
        """The synopsis, one line for each form, and those that are long folded between words."""
        lines = []
        for form in plain(self.blocks("SYNOPSIS")[0][1]).split("\n"):
            line, depth = "", 0
            for word in form.split():
                if len(line) + len(word) > 78 and depth == 0:
                    lines.append(line)
                    line = " " * (len(self.name) + 1) + word
                else:
                    line += " " * bool(line) + word
                depth += word.count("[") - word.count("]")
            lines.append(line)
        return ["```", *lines, "```"]

    def examples(self):
        """An item is a command and what it does. Here the words come first."""
        blocks = []
        for block in self.blocks("EXAMPLE"):
            if block[0] == "item" and block[1] and block[1][0][0][1] == "B":
                blocks += [*block[2], ("code", [plain(term) for term in block[1]])]
            else:
                blocks.append(block)
        return self.markdown(blocks)

    def write(self, compared, works):
        lines = [f"<!-- Written by `python3 scripts/command-pages.py` from "
                 f"{self.path.relative_to(ROOT)}. Do not edit it by hand. -->", "",
                 f"# {escaped(self.name)}", "", self.inline(styled(self.summary)) + ".", ""]
        if compared:
            lines += [compared, ""]
        where = self.links["HOSTS"] if self.titles.get("HOSTS") == "Where it works" else ""
        if works:
            lines += [f"**{where or 'Where it works'}:** {works}", ""]
        elif where:
            lines += [f"{where} says how the systems differ.", ""]
        if limits := " and ".join(self.links[title] for title in self.order if title in LIMITS):
            lines += ["> [!NOTE]", f"> See {limits} for what is missing or different.", ""]
        if security := self.blocks("SECURITY"):
            lines += ["> [!WARNING]", *(f"> {line}".rstrip() for line in self.markdown(security)), ""]
        if len(self.order) > 6:
            lines += ["**On this page:** " + " · ".join(self.links.values()), ""]
        for title in self.order:
            lines += [f"## {escaped(self.titles[title])}", ""]
            if title == "EXAMPLE":
                lines += self.examples()
            elif title == "SYNOPSIS":
                lines += [*self.usage(), "", *self.markdown(self.blocks("DESCRIPTION"))]
            else:
                lines += self.markdown(self.blocks(title))
            lines.append("")
        manual = Path("../..") / self.path.relative_to(ROOT)
        lines += [f"[Manual page]({manual}) · [All commands](README.md)"]
        (PAGES / self.file).write_text("\n".join(lines) + "\n", encoding="utf-8")


def compared(name, rows, directory, release):
    """What the records say of the command: its original, and how many of its cases came from it."""
    suite = ROOT / "userland" / directory / "suite"
    if name not in rows or not (suite / "manifest.json").exists():
        return None
    manifest = json.loads((suite / "manifest.json").read_text(encoding="utf-8"))
    total = len(manifest["cases"] if isinstance(manifest, dict) else manifest)
    tests = f"[{total:,} test case{'s' * (total != 1)}](../../userland/{directory}/suite)"
    row = rows[name]
    counts = [int(count) for count in row["cases"].split("; ")]
    if not sum(counts):
        return f"Not compared with an original yet. It has {tests}."
    originals = Counter()
    for project, version, count in zip(row["project"].split("; "), row["version"].split("; "), counts):
        originals[f"**{project} {version}**"] += count
    in_debian = f", the version in Debian {release}," if row["standing"] == "same" else ""
    parts = [f"{original}{in_debian} in {'all' if count == total else format(count, ',')}"
             for original, count in originals.items()]
    return f"Compared with {' and with '.join(parts)} of its {tests}."


def readme_tables():
    """From README.md: the groups of "Every command", as (heading, [(package, names)]), and what
    "Where a command works" says of each command there."""
    text = (ROOT / "README.md").read_text(encoding="utf-8")
    listed = text.split("\n## Every command\n")[1].split("\n## ")[0]
    groups = []
    for part in listed.split("\n### ")[1:]:
        rows = re.findall(r"^\| (\*\*.+) \| \d+ \| `(.+)` \|$", part, re.M)
        groups.append((part.split("\n")[0], [(package, names.split()) for package, names in rows]))
    table = text.split("\n### Where a command works\n")[1].split("\n## ")[0]
    header, _, *rows = [[cell.strip() for cell in line.strip("|").split("|")]
                        for line in table.splitlines() if line.startswith("|")]
    works = {name: " · ".join(f"{system}: {answer}" for system, answer in zip(header[1:], row[1:]))
             for row in rows for name in re.findall("`([^`]+)`", row[0])}
    return groups, works


def index(pages, groups, directories):
    """README.md: every command with its sentence. A name with no manual page of its own, such as
    linux32, has the page of the program that it is a name of."""
    commands = {page.name: page for page in pages if page.section != "5"}
    ours, files = "Wonderland's own tools", "Files that the commands read"
    lines = ["<!-- Written by `python3 scripts/command-pages.py`. Do not edit it by hand. -->", "",
             "# Commands", "",
             "Each command has a page with its options, and with examples and what it lacks where its "
             "[manual page](../../userland/man/pages) has them.", "",
             "**On this page:** " + " · ".join(
                 f"[{heading}]({anchor(heading, Counter())})"
                 for heading in [*(heading for heading, _ in groups), ours, files]), ""]
    listed = set()

    def row(label, page):
        lines.append(f"| [{code(label)}]({page.file}) | "
                     + page.inline(styled(page.summary)).replace("|", "\\|") + " |")

    for heading, packages in groups:
        lines += [f"## {heading}", "", "| Command | What it does |", "|:--|:--|"]
        for package, names in packages:
            lines.append("| " + package.replace("<br>", " | ") + " |" * (2 - package.count("<br>")))
            for name in names:
                listed.add(name)
                row(name, commands.get(name) or commands[directories[name]])
        lines.append("")
    rest = {ours: [page for page in commands.values() if page.name not in listed],
            files: [page for page in pages if page.section == "5"]}
    for heading, others in rest.items():
        lines += [f"## {heading}", "", "| Name | What it is |", "|:--|:--|"]
        for page in others:
            row(page.name, page)
        lines.append("")
    (PAGES / "README.md").write_text("\n".join(lines).rstrip() + "\n", encoding="utf-8")


def main(names):
    pages = []
    for path in sorted(MANUAL.glob("man*/*")):
        try:
            pages.append(Page(path))
        except ValueError as error:
            sys.exit(f"{path.relative_to(ROOT)}: {error}")
    Page.known = {(page.name, page.section): page.file for page in pages}
    if missing := set(names) - {page.name for page in pages}:
        sys.exit(f"no manual page: {' '.join(sorted(missing))}")
    versions = runpy.run_path(str(ROOT / "scripts/reference-versions.py"))
    directories = dict(versions["installed_names"]())
    header, *lines = (ROOT / "docs/compatibility.tsv").read_text(encoding="utf-8").splitlines()
    rows = {line.split("\t")[0]: dict(zip(header.split("\t"), line.split("\t"))) for line in lines}
    release = re.search(r"^release\t(\d+)", versions["STABLE"].read_text(encoding="utf-8"), re.M)[1]
    groups, works = readme_tables()
    PAGES.mkdir(exist_ok=True)
    if not names:
        for path in PAGES.glob("*.md"):
            path.unlink()
    for page in pages:
        if names and page.name not in names:
            continue
        if page.section == "5":
            page.write(None, None)
        else:
            page.write(compared(page.name, rows, directories.get(page.name, page.name), release),
                       works.get(page.name))
    index(pages, groups, directories)


if __name__ == "__main__":
    if "--help" in sys.argv[1:]:
        print(__doc__)
        sys.exit()
    main(sys.argv[1:])
