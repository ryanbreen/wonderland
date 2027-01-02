#!/usr/bin/env python3
"""Write what :help shows in vi: userland/vi/src/help/{vi,ex,vimscript,index}.txt.

    python3 scripts/help-text.py          # write the files
    python3 scripts/help-text.py --check  # write nothing, and say which files would change

The text is that of the manual pages vi(1), ex(1), and vimscript(5), which are the only place to
change it. This script gives each key, command, option, function, and section the names that :help
finds it by. help.txt, the first page, is written by hand.
"""

import re
import runpy
import sys
import textwrap
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANUAL = ROOT / "userland/man/pages"
ENGINE = ROOT / "userland/crates/bu-lines/src"
HELP = ROOT / "userland/vi/src/help"
WIDTH = 78
PAGES = {"vi": 1, "ex": 1, "vimscript": 5}
READER = runpy.run_path(str(ROOT / "scripts/command-pages.py"), run_name="command_pages")
sections, plain = READER["sections"], READER["plain"]


def command_names():
    """The whole name of each command by each way to shorten it."""
    known = {}
    for name in (ENGINE / "syntax/commands.txt").read_text(encoding="utf-8").split():
        short, _, rest = name.partition(":")
        for end in range(len(rest) + 1):
            known.setdefault(short + rest[:end], (short, short + rest))
    return known


def option_names():
    """The whole and the short name of each option by both of them."""
    source = (ENGINE / "settings.rs").read_text(encoding="utf-8")
    names = {}
    for name, short in re.findall(r'^    \(\s*"(\w+)",\s*"(\w*)",\s', source, re.M):
        names[name] = names[short or name] = tuple(filter(None, (name, short)))
    return names


def event_names():
    """Each event, also by its other name."""
    source = (ENGINE / "events.rs").read_text(encoding="utf-8")
    table = source[source.index("const EVENTS"):]
    return {name for pair in re.findall(r'^    \("(\w+)", "(\w*)"\)', table[:table.index("];")], re.M)
            for name in pair if name}


def function_names():
    return set(re.findall(r'^        \("(\w+)", \d', (ENGINE / "known.rs").read_text(encoding="utf-8"), re.M))


COMMANDS, OPTIONS, EVENTS, FUNCTIONS = command_names(), option_names(), event_names(), function_names()
WHOLE = {whole for _, whole in COMMANDS.values()}

# The commands that are another way to write one that the pages have.
SAME = {
    "ls": ["buffers", "files"], "xit": ["exit"], "qall": ["quitall"], "registers": ["display"],
    "cc": ["ll"], "cpfile": ["cNfile"], "cNfile": ["cpfile"], "all": ["sall"], "cd": ["chdir"], "lcd": ["lchdir"], "tcd": ["tchdir"], "next": ["Next", "previous"], "Next": ["previous"],
    "edit": ["ex"], "wNext": ["wprevious"], "sNext": ["sprevious"], "split": ["horizontal"],
    "aboveleft": ["leftabove"], "belowright": ["rightbelow"], "make": ["lmake"], "helpgrep": ["lhelpgrep"],
    "redraw": ["redrawstatus", "redrawtabline"], "new": ["sunhide"], "sall": ["sunhide"],
}
# The keys that are another way to type one, and the parts of a pattern that are made alike.
KEYS = {
    "CTRL-W_h": ["CTRL-W_<Left>"], "CTRL-W_j": ["CTRL-W_<Down>"], "CTRL-W_k": ["CTRL-W_<Up>"], "CTRL-W_l": ["CTRL-W_<Right>"],
    "j": ["CTRL-J", "CTRL-N", "<Down>"], "k": ["CTRL-P", "<Up>"], "h": ["<BS>", "<Left>"], "l": ["<Right>"],
    "+": ["CTRL-M"], "CTRL-6": ["CTRL-^"], "<F2>": [f"<F{key}>" for key in range(3, 13)], "0": ["<Home>"], "$": ["<End>"],
    "/\\{N,M}": ["/\\{"], "/\\(...\\)": ["/\\("], "/\\%(...\\)": ["/\\%("], "/\\%[abc]": ["/\\%[]"],
}
# What belongs to one item with the whole family, whose names all are made alike.
FAMILIES = {
    "map": r"[nvxsoilct]?(nore|un)?map|[nvxsoilct]?mapclear|[nvxsoilct]?noremap",
    "abbreviate": r"[ic]?noreabbrev|[ic]?(un)?abbrev|[ic]?abclear",
    "menu": r"([anvxsoic]|tl)?(nore|un)?menu",
}


def twins(tag):
    """The other commands that the text about one is for too: :lnext for :cnext, :bNext for :bprevious."""
    name = tag.removeprefix(":")
    if match := re.fullmatch(r"CTRL-W_([bdfhijklnopqrstvwxz\]^_])", tag):
        # The second key is the same with Ctrl held down.
        return [f"CTRL-W_CTRL-{match[1].upper()}", *KEYS.get(tag, [])]
    if tag in KEYS:
        return KEYS[tag]
    if tag == name or name not in WHOLE:
        return []
    names = SAME.get(name, []) + [other for other in sorted(WHOLE) if re.fullmatch(FAMILIES.get(name, "-"), other)]
    for end, other in (("previous", "Next"), ("first", "rewind")):
        if name.endswith(end):
            names.append(name.removesuffix(end) + other)
    for one in [name, *names]:
        names += ["l" + one[1:]] * (one[0] == "c") + ["l" + one] * ("grep" in one)
    return [":" + other for other in dict.fromkeys(names)
            if other in WHOLE or other in SAME.get(name, [])]


def key_name(key):
    """The name of keys in the help, as Vim's helphelp.txt has them: CTRL-W_s, i_CTRL-V, quote."""
    parts = key.split(" ")
    names = []
    for part in parts:
        if match := re.fullmatch(r"Ctrl-(.+)", part):
            names.append("CTRL-" + match[1])
        else:
            special = {"Return": "<CR>", "Tab": "<Tab>", "Escape": "<Esc>"}
            names.append(special.get(part) or part.replace('"', "quote").replace("|", "bar").replace("*", "star"))
    name = names[0]
    for before, after in zip(names, names[1:]):
        name += ("_" if "CTRL-" in before + after else "") + after
    return name


def command_tags(text):
    """The names of the command that a term starts with."""
    text = re.sub(r"^:\[?(RANGE|COUNT)\]?!?", ":", text)
    match = re.match(r":((?:[A-Za-z0-9]|\[[a-zA-Z]+\])+|[!&<>=#@~*])", text)
    if not match:
        return []
    name = match[1]
    if name.isupper() and re.match(r":[A-Z]+ [a-z]", text) or name.isupper() and len(name) > 1:
        return []
    if not name[0].isalnum():
        return [":" + name]
    if "[" in name:
        short, whole = name.split("[")[0], re.sub(r"[\[\]]", "", name)
        return [":" + short, ":" + whole] if short != whole else [":" + whole]
    short, whole = COMMANDS.get(name, (name, name))
    names = dict.fromkeys([":" + name, ":" + short, ":" + whole])
    return list(names)


def term_tags(page, section, text):
    """The names for the terms of an item, which are between commas."""
    tags, lead = [], ""
    if page == "vimscript" and section == "FUNCTIONS":
        # The names in a dictionary are common words, and wrap means the option.
        return tags
    for part in re.split(r", (?=\S)", text.rstrip(",") if text.startswith(":") else text):
        part = part.strip()
        if not part:
            continue
        if part.startswith(":"):
            tags += command_tags(part)
        elif page == "ex" and section == "COMMANDS":
            tags += command_tags(":" + part)
        elif section == "OPTIONS":
            if part.startswith("-"):
                tags.append(re.split(r"[ \[=]", part)[0])
        elif section == "STATUS LINE":
            tags.append("stl-" + part)
        elif section == "VARIABLES":
            tags.append(re.sub(r"(NAME|OPTION|\{EXPRESSION\})$", "", part) or part)
        elif section == "EXPRESSIONS":
            if match := re.fullmatch(r"(?:A )?([^\w\s]+|is|isnot)(?: ?[AB])?|A\[N\]|A(\(|->).*", part):
                tags.append("expr-" + key_name((match[1] or match[2] or "[]").removesuffix("A")))
        elif section == "PATTERNS":
            tags.append("/" + key_name(part))
        elif section == "VALUES":
            tags += [part] if part.startswith("v:") else []
        elif section in ("FILES", "EXAMPLES", "LIMITS", "EXIT STATUS", "VALUES", "SETTINGS"):
            if section == "FILES" and " " not in part:
                tags.append(part)
        elif " to " in part:
            tags.append(key_name(part.split(" to ")[0]))
        elif re.match(r"[A-Z][a-z]+ [a-z]|[A-Z][a-z]{3,}$", part) and part not in ("Return",):
            continue
        else:
            # "Ctrl-W s, v" are two keys after Ctrl-W.
            if lead and " " not in part and not part.startswith("Ctrl-"):
                part = lead + part
            elif match := re.match(r"Ctrl-W (?=\S+$)", part):
                lead = match[0]
            tags.append(key_name(part))
    return [tag for tag in dict.fromkeys(tags) if tag and not re.search(r"[\s*|]", tag)]


def bold(styled):
    """The words in bold of a text."""
    words, word, last = [], "", "R"
    for char, font in [*styled, (" ", "R")]:
        if font == "B" and not char.isspace():
            word += char
        elif word:
            words.append(word)
            word = ""
        last = font
    return words


def mentions(page, text):
    """The names of a kind that a text has in its midst, kind by kind."""
    yield [f":{COMMANDS[name][1]}" for name in re.findall(r"(?<![\w:<]):(\w+)", text) if name in COMMANDS]
    yield [name for name in re.findall(r"\b[A-Z]\w+", text) if name in EVENTS]
    yield re.findall(r"(?<!\S)<[A-Za-z][\w-]*>", text)
    yield re.findall(r"\$(?:MYVIMRC|MYVIMDIR|VIMRUNTIME|VIM|HOME)\b", text)
    yield [f"'{name}'" for word in re.findall(r"\w+\b(?!=)", text) if len(word) > 3 for name in OPTIONS.get(word, ())]
    if page == "vimscript":
        yield [f"{name}()" for name in re.findall(r"(\w+)\(", text) if name in FUNCTIONS]


class Writer:
    def __init__(self, given=None):
        """GIVEN are the names that a first writer gave. The second one gives those of the mentions too."""
        self.given = given
        self.used = {"index.txt"}  # the names that are given
        self.index = {"keys": [], "commands": []}
        self.titles = {}
        for page, section in PAGES.items():
            source = (MANUAL / f"man{section}/{page}.{section}").read_text(encoding="utf-8")
            self.titles[page] = [[title, blocks] for title, blocks in sections(source)
                                 if title not in ("NAME", "SEE ALSO")]
        self.wanted = self.options()
        self.owned = {tag for page in PAGES for title, blocks in self.titles[page]
                      for tag in self.item_tags(page, title, blocks)}
        self.mentioned = self.mentions() if given else {}

    def mentions(self):
        """In which block a name is given that nothing starts with: the one that has the most of its kind."""
        places = {}

        def walk(page, title, blocks):
            for block in blocks:
                if block[0] == "item":
                    walk(page, title, block[2])
                elif block[0] == "text":
                    for names in mentions(page, plain(block[1])):
                        rank = -len(set(names)) if names and names[0][0] not in ":'" else 0
                        rank += 50 * (title in ("SYNOPSIS", "DESCRIPTION", "OPTIONS", "EXAMPLES", "LIMITS"))
                        for name in names:
                            if name not in self.given and rank < places.get(name, (99,))[0]:
                                places[name] = (rank, id(block))

        for page in PAGES:
            for title, blocks in self.titles[page]:
                walk(page, title, blocks)
        found = {}
        for name, (_, block) in places.items():
            found.setdefault(block, []).append(name)
        return found

    def item_tags(self, page, title, blocks):
        """The names that items get for their terms, which no other text gets."""
        for block in blocks:
            if block[0] == "item":
                for term in block[1]:
                    yield from term_tags(page, title, plain(term))
                yield from self.item_tags(page, title, block[2])

    def options(self):
        """In which block each option gets its name: the first one that starts with it, or else the
        first one that has more to say than its name."""
        places = {}

        def take(name, rank, block):
            for option in OPTIONS.get(name, ())[:1]:
                if option not in places or rank < places[option][0]:
                    places[option] = (rank, id(block))

        def walk(title, blocks):
            for block in blocks:
                if block[0] == "item":
                    if title == "SETTINGS" and block[1]:
                        for name in re.findall(r"\w+", " ".join(plain(b[1]) for b in block[2] if b[0] == "text")):
                            take(name, 6, block[2][0])
                    walk(title, block[2])
                elif block[0] == "text":
                    text = plain(block[1])
                    names = [re.sub(r"\W.*", "", word) for word in bold(block[1])]
                    is_list = len(re.findall(r"\(\w+\)", text)) > 3 or len(names) > 12
                    for at, name in enumerate(names):
                        here = title in ("SETTINGS", "FOLDS", "STATUS LINE")
                        first = at == 0 and block[1][0][1] == "B"
                        take(name, 5 if title in ("SYNOPSIS", "DESCRIPTION", "OPTIONS", "EXAMPLES", "LIMITS")
                             else 0 if first and here and not is_list else 1 if first and not is_list
                             else 2 if here and not is_list else 3 if is_list and here else 4, block)

        for page in ("vi", "ex"):
            for title, blocks in self.titles[page]:
                walk(title, blocks)
        wanted = {}
        for option, (_, block) in places.items():
            wanted.setdefault(block, []).append(option)
        return wanted

    def tag_lines(self, tags):
        """Lines with those names that are not given yet, at the right end."""
        if self.given:
            tags = [name for tag in tags for name in (tag, *(t for t in twins(tag) if t not in self.given))]
        new = [tag for tag in dict.fromkeys(tags) if tag not in self.used]
        self.used.update(new)
        lines = []
        for tag in new:
            word = f"*{tag}*"
            if lines and len(lines[-1]) + 1 + len(word) <= WIDTH - 24:
                lines[-1] += " " + word
            else:
                lines.append(word)
        return [line.rjust(WIDTH) for line in lines]

    def links(self, page, text):
        """The text with the titles and the pages that it names as links."""
        text = re.sub(r"\b(vi|ex|vimscript)\([15]\)", r"|\1|", text)
        titles = [title for title, _ in self.titles[page] if title not in (
            "DESCRIPTION", "OPTIONS", "COMMANDS", "SYNOPSIS", "FILES", "FOLDS", "SETTINGS")]
        for title in sorted(titles, key=len, reverse=True):
            text = re.sub(rf"(?<![\w|-]){re.escape(title)}(?![\w|-])", f"|{section_tag(page, title)}|", text)
        return text

    def paragraph(self, page, styled, indent):
        lines = []
        for part in plain(styled).split("\n"):
            part = " ".join(self.links(page, part).split())
            lines += textwrap.wrap(part, WIDTH, initial_indent=indent, subsequent_indent=indent,
                                   break_long_words=False, break_on_hyphens=False)
        return lines

    def blocks(self, page, title, blocks, indent=""):
        lines, last = [], None
        for block in blocks:
            kind = block[0]
            if kind == "heading":
                lines += ["", *self.tag_lines([section_tag(page, block[1])]), f"{block[1]} ~"]
                heading = block[1]
                last = None
                continue
            tags = []
            if kind == "text":
                if not block[1]:
                    continue
                tags += self.option_tags(block)
                tags += self.variables(title, block)
                if page == "vimscript" and title == "FUNCTIONS":
                    names = [name for name in re.findall(r"\w+", plain(block[1]).split(".")[0]) if name != "and"]
                    tags += [f"{name}()" for name in names] if set(names) <= FUNCTIONS else []
                tags += [tag for word in bold(block[1]) if word.startswith(":") and title != "LIMITS"
                         for tag in command_tags(word) if tag not in self.owned]
                if tags or last:
                    lines += [""] if lines else []
                lines += self.tag_lines(tags)
                lines += self.paragraph(page, block[1], indent)
            elif kind == "code":
                lines += ["", *(f"{indent}    {line}".rstrip() for line in block[1]), ""]
            elif not block[1]:
                inner = self.blocks(page, title, block[2], indent + "  ")
                at = next(at for at, line in enumerate(inner) if line.startswith(indent + "  ") and not
                          line.rstrip().endswith("*") or not line.startswith(" " * 20) and line)
                inner[at] = f"{indent}- {inner[at].lstrip()}"
                lines += ["", *inner] if lines else inner
            else:
                terms = [plain(term) for term in block[1]]
                for term in terms:
                    tags += term_tags(page, title, term)
                options = [tag for inner in block[2] if inner[0] == "text"
                           for tag in self.option_tags(inner) + self.variables(title, inner)]
                given = self.tag_lines(tags + options)
                inner = self.blocks(page, title, block[2], indent + "    ")
                about = " ".join(plain(b[1]) for b in block[2] if b[0] == "text")
                self.note(title, page, tags, terms, about)
                lines += [""] if lines else []
                lines += [*given, *(indent + term for term in terms), *inner]
            last = kind
        return lines

    def variables(self, title, block):
        return re.findall(r"\bv:\w+", plain(block[1])) if title in ("VARIABLES", "VALUES") else []

    def option_tags(self, block):
        return [f"'{name}'" for option in self.wanted.get(id(block), []) for name in OPTIONS[option]] \
            + self.mentioned.get(id(block), [])

    def note(self, title, page, tags, terms, about):
        """Keep what the lists of keys and commands say of an item."""
        if not tags or title in ("OPTIONS", "STATUS LINE", "FILES", "EXAMPLES", "LIMITS", "EXIT STATUS", "SETTINGS"):
            return
        kind = "commands" if all(tag.startswith(":") for tag in tags) else "keys"
        first = re.split(r"(?<=[.:]) ", " ".join(about.split()))[0]
        self.index[kind].append((tags, ", ".join(terms), first))

    def page(self, name):
        section = PAGES[name]
        source = (MANUAL / f"man{section}/{name}.{section}").read_text(encoding="utf-8")
        about = plain(sections(source)[0][1][0][1]).split(" - ", 1)[1]
        lines = [f"*{name}.txt*  {about[0].upper()}{about[1:]}", ""]
        self.used.add(f"{name}.txt")
        lines += self.tag_lines([name])
        lines += ["The parts of this page:", ""]
        for title, _ in self.titles[name]:
            lines.append(f"    |{section_tag(name, title)}|")
        for title, blocks in self.titles[name]:
            tag = section_tag(name, title)
            self.used.add(tag)
            lines += ["", "=" * WIDTH, title + f"*{tag}*".rjust(WIDTH - len(title)), ""]
            lines += self.blocks(name, title, blocks)
        return lines

    def lists(self):
        lines = ["*index.txt*  Every key and every command", "", *self.tag_lines(["index"])]
        for kind, tag, title in (("keys", "normal-index", "KEYS"), ("commands", "ex-cmd-index", "COMMANDS")):
            lines += ["", "=" * WIDTH, title + f"*{tag}*".rjust(WIDTH - len(title)), ""]
            self.used.add(tag)
            seen = set()
            for tags, terms, about in self.index[kind]:
                new = [name for name in tags if name not in seen]
                if not new:
                    continue
                seen.update(tags)
                shown = " ".join(f"|{name}|" for name in new)
                lines += textwrap.wrap(shown, WIDTH, break_long_words=False, break_on_hyphens=False)
                lines += textwrap.wrap(about, WIDTH, initial_indent=" " * 8, subsequent_indent=" " * 8,
                                       break_long_words=False, break_on_hyphens=False)
        return lines


def section_tag(page, title):
    return f"{page}-" + re.sub(r"\W+", "-", title.lower()).strip("-")


def tags_in(text):
    return re.findall(r"(?:^|(?<=[ \t]))\*([^*\s|]+)\*(?=\s|$)", text, re.M)


def main():
    first = (HELP / "help.txt").read_text(encoding="utf-8")
    given = None
    for _ in range(2):
        writer = Writer(given)
        writer.used.update(tags_in(first))
        files = {name: writer.page(name) for name in PAGES}
        files["index"] = writer.lists()
        given = writer.used
    texts = {}
    for name, lines in files.items():
        text = re.sub(r"\n{3,}", "\n\n", "\n".join(line.rstrip() for line in lines)) + "\n"
        texts[f"{name}.txt"] = text
    names = [tag for text in (first, *texts.values()) for tag in tags_in(text)]
    if twice := sorted({name for name in names if names.count(name) > 1}):
        sys.exit(f"these names of the help are there twice: {' '.join(twice)}")
    if strange := sorted(set(names) - writer.used):
        sys.exit(f"the text reads as if these were names of the help: {' '.join(strange)}")
    links = {link for text in (first, *texts.values()) for link in re.findall(r"\|([\w-]+)\|", text)}
    if lost := sorted(link for link in links - set(names) if re.match(r"(vi|ex|vimscript)-|[a-z]+$", link)):
        sys.exit(f"these links of the help lead nowhere: {' '.join(lost)}")
    return texts


if __name__ == "__main__":
    if "--help" in sys.argv[1:]:
        print(__doc__)
        sys.exit()
    changed = []
    for file, text in main().items():
        path = HELP / file
        if not path.exists() or path.read_text(encoding="utf-8") != text:
            changed.append(file)
            if sys.argv[1:] != ["--check"]:
                path.write_text(text, encoding="utf-8")
    if changed and sys.argv[1:] == ["--check"]:
        sys.exit(f"userland/vi/src/help differs from the manual pages, so run scripts/help-text.py: {' '.join(changed)}")
