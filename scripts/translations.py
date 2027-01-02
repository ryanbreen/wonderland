#!/usr/bin/env python3
"""The messages of the commands that speak the user's language, and what of them each language lacks.

    python3 scripts/translations.py                   the number of messages that each language lacks
    python3 scripts/translations.py missing [LANG..]  those messages, as entries to fill in
    python3 scripts/translations.py unused            entries whose message is in no source any more
    python3 scripts/translations.py templates NAME..  each message of these commands, as a JSON string
    python3 scripts/translations.py table             how many messages each command has

The messages come from the sources: what `tr!` and its like have, and each part of a text of --help. The
translations are the files userland/languages/LANG/GROUP.po. docs/translations.md says how all of it works.
scripts/check.py runs the first form. A message without a translation is named there, and stands in
English until it has one. That is no failure, but an entry with other parts than its message is. So is
an error that such a command writes as text and not as a part of a message: an io::Error can have a message
inside, which would lose its bytes and the letters of the locale that way. And so is a `raw(..)` without
a comment in the line above that says why these bytes can stand in a message as they are.
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LANGUAGES = ROOT / "userland/languages"

# The commands that are brought over, with the folders that have messages of theirs, and the names of the
# constants with their texts of --help where a folder has those of others too.
SHARED = {"bu-opt": [], "bu-diag": [], "bu-choice": [], "bu-quote": [], "bu-sys": []}
COMMANDS = {
    "ls": (["ls", "crates/bu-human"], None),
    "cp": (["cp", "crates/bu-copy"], None),
    "grep": (["grep", "crates/bu-regex"], None),
    "make": (["make"], None),
    "wget": (["wget"], None),
    "useradd": (["crates/bu-shadow", "crates/bu-accounts"], ["USERADD_HELP"]),
}
SHARED_FOLDERS = ["crates/" + name for name in SHARED]
# Words of the C library that no source has beside `system`: those of errors that commands meet, and of
# what ends a program.
SYSTEM = re.compile(r"XENIX|STREAMS|streams|Level [23]|anode|CSI|Srmount|RFS|Multihop|Advertise|a\.out|"
                    r"Exchange full|exchange|request (code|descriptor)|Invalid slot|font file|Timer expired|"
                    r"Communication error|Link has|Link number|Channel number|Protocol driver|Package not|"
                    r"Machine is|Object is|Name not unique|Remote address|shared librar|Streams|"
                    r"File descriptor in bad|should be restarted|named type|Identifier removed|"
                    r"Owner died|State not|RF-kill|hardware error|Key |key not|transport endpoint shut|"
                    r"Too many references|Software caused|Destination address|Protocol wrong|No data available|"
                    r"Bad message|Structure needs|Remote I/O|No message of")

STRING = re.compile(r'b?"((?:[^"\\]|\\.)*)"|b?r(#*)"(.*?)"\2', re.S)
MACRO = re.compile(r"\b(tr|named|words|trn)!\s*[(\[]\s*")
CALL = re.compile(r"\b(?:bu_messages::)?(library|known|system_or_known|system)\(\s*(?=b?\")")
HELP = re.compile(r'(?:const\s+(\w+)\s*:\s*&(?:\'static )?str\s*=\s*)?(?:format!\(\s*)?(?="Usage: |r#+"\n?Usage: |"\\\nUsage: )')
# A piece of such a text, for some of the commands that share it.
OPTIONS = re.compile(r'"(?=  -[^"]*  [^"]*\\n")')
TEXT_FILE = re.compile(r'include_str!\("([^"]+\.txt)"\)')
PLACE = re.compile(r"%(?:(\d+)\$)?([-+ #0']*\d*(?:\.\d+)?)(hh|h|ll|l|z|j|t|L)?([a-zA-Z%])")
KINDS = {"i": "d"}
# What an option takes, as the texts of --help name it, and the names that are the same everywhere.
WORD = re.compile(r"(?<![\w-])[A-Z]{2,}(?![\w-])")
SAME = {"GLOB", "ID", "REGEX", "URL"}


def unescape(text):
    """The value of a string literal of Rust."""
    text = re.sub(r"\\\n\s*", "", text)
    table = {"n": "\n", "t": "\t", "r": "\r", "0": "\0", "\\": "\\", '"': '"', "'": "'"}

    def one(m):
        return chr(int(m[1] or m[2], 16)) if m[1] or m[2] else table[m[3]]
    return re.sub(r"\\(?:x([0-9a-fA-F]{2})|u\{([0-9a-fA-F]+)\}|(.))", one, text, flags=re.S)


def literal(source, at):
    """The string literal at a place, and where it ends."""
    m = STRING.match(source, at)
    if not m:
        return None, at
    return (unescape(m[1]) if m[1] is not None else m[3]), m.end()


def without_tests(source):
    cut = re.search(r"#\[cfg\(test\)\]\s*mod \w+ \{", source)
    return re.sub(r"(?m)^\s*//.*$", "", source[:cut.start()] if cut else source)


def parts_of_help(text):
    """What userland/crates/bu-messages/src/help.rs takes a text of --help apart into."""
    def indent(line):
        return len(line) - len(line.lstrip(" "))

    def explanation(line):
        start = indent(line)
        gap = line.find("  ", start)
        if gap < 0 or not start:
            return None
        at = gap + indent(line[gap:])
        return at if at < len(line) else None

    def words(text):
        found.extend(word for word in WORD.findall(text) if word not in SAME)

    lines = text.split("\n")
    found, usage, i = [], False, 0
    while i < len(lines):
        line = lines[i]
        i += 1
        if line.startswith("Usage:"):
            found.append("Usage:")
            words(line)
            usage = True
            continue
        start = indent(line)
        if usage and start > len("Usage:"):
            words(line)
            continue
        usage = False
        column = explanation(line)
        if start == len(line) or column is None and line[start:].startswith("-"):
            words(line)
            continue
        words(line[:column or 0])
        whole = line[column if column is not None else start:].rstrip()
        while i < len(lines):
            at = indent(lines[i])
            is_words = not lines[i][at:].startswith("-")
            below = at == start and is_words if column is None else at >= column or at > start and is_words
            if not below or at >= len(lines[i]) or explanation(lines[i]) is not None or lines[i].startswith("Usage:"):
                break
            whole += " " + lines[i].strip()
            i += 1
        found.append(whole)
    return found


def add(found, message, many=None):
    if message and re.search(r"[A-Za-z`']", PLACE.sub("", message)):
        found[(message, many)] = None


def scan(folder, helps):
    """The messages of a package, in the order of its sources, as (message, its plural or None)."""
    found = {}
    for path in sorted((ROOT / "userland" / folder / "src").rglob("*.rs")):
        if path.name == "tests.rs" or path.stem.endswith("_tests"):
            continue
        source = without_tests(path.read_text(encoding="utf-8"))
        for m in MACRO.finditer(source):
            at = m.end()
            if m[1] == "trn":
                comma = source.index(",", at)
                one, at = literal(source, re.compile(r"\s*").match(source, comma + 1).end())
                many, _ = literal(source, re.compile(r",\s*").match(source, at).end())
                add(found, one, many)
                continue
            add(found, literal(source, at)[0])
        for m in CALL.finditer(source):
            add(found, literal(source, m.end())[0])
        for m in HELP.finditer(source):
            # After `format!(` the same text is found once more, by its quotation mark alone.
            if (m[0] or not re.search(r"format!\(\s*$", source[:m.start()])) and (helps is None or m[1] in helps):
                text = literal(source, m.end())[0]
                if "format!(" in m[0]:
                    text = re.sub(r"(?m)^(\{\w+\})+", "", text)
                for part in parts_of_help(text):
                    add(found, part)
        for m in OPTIONS.finditer(source if helps is None else ""):
            for part in parts_of_help(literal(source, m.start())[0]):
                add(found, part)
        for m in TEXT_FILE.finditer(source):
            text = (path.parent / m[1]).read_text(encoding="utf-8")
            if text.startswith("Usage:"):
                for part in parts_of_help(text):
                    add(found, part)
    return found


def shared():
    found = {}
    for folder in SHARED_FOLDERS:
        found.update(scan(folder, []))
    source = (ROOT / "userland/crates/bu-sys/src/errno.rs").read_text(encoding="utf-8")
    words = source[source.index("fn words("):]
    words = re.findall(r'"([^"]+)"', words[:words.index("\n}")])
    source = (ROOT / "userland/crates/bu-sys/src/signal_text.rs").read_text(encoding="utf-8")
    source = without_tests(source)
    for word in [w for w in words if not SYSTEM.search(w)] + re.findall(r'=> "([A-Z][^"{]+)"', source):
        add(found, word)
    return found


def messages():
    """Every message, with the command or the word `shared` that it is first in."""
    found = {key: "shared" for key in shared()}
    for name, (folders, helps) in COMMANDS.items():
        for folder in folders:
            for key in scan(folder, helps):
                found.setdefault(key, name)
    return found


def places(message):
    """The parts of a template by number, or None if it mixes two ways."""
    found, next_, numbered = {}, 0, None
    for number, _, _, kind in PLACE.findall(message):
        if kind == "%":
            continue
        if numbered is not None and numbered != bool(number):
            return None
        numbered = bool(number)
        next_ += 1
        kind = KINDS.get(kind, kind)
        if found.setdefault(int(number or next_), kind) != kind:
            return None
    return found


def read_po(path):
    """The entries of a file: {message: (plural, [translations])}, and the header."""
    entries, current, state = {}, None, None
    wrong = []

    def finish():
        if current and current["id"] is not None:
            if current["id"] in entries and entries[current["id"]] != (current["plural"], current["texts"]):
                wrong.append(f"{path}: two entries for {json.dumps(current['id'])}")
            entries[current["id"]] = (current["plural"], current["texts"])

    for number, line in enumerate(path.read_text(encoding="utf-8").split("\n"), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        m = re.fullmatch(r'(msgid_plural|msgid|msgstr(?:\[(\d)\])?)?\s*"((?:[^"\\]|\\.)*)"', line)
        if not m:
            wrong.append(f"{path}:{number}: no line of a catalog: {line}")
            continue
        text = unescape(m[3])
        if m[1] == "msgid":
            finish()
            current = {"id": "", "plural": None, "texts": []}
        if m[1]:
            state = m[1]
            if state == "msgid_plural":
                current["plural"] = ""
            elif state != "msgid":
                current["texts"].append("")
        if state == "msgid":
            current["id"] += text
        elif state == "msgid_plural":
            current["plural"] += text
        else:
            current["texts"][-1] += text
    finish()
    return entries, wrong


def language(folder):
    """Every entry of a language, and what is wrong with its files."""
    entries, wrong = {}, []
    for path in sorted(folder.glob("*.po")):
        own, bad = read_po(path)
        wrong += bad
        own.pop("", None)
        for message, entry in own.items():
            if message in entries and entries[message][1] != entry[1]:
                wrong.append(f"{path}: another file translates {json.dumps(message)} in another way")
            entries[message] = entry
            plural, texts = entry
            for text in filter(None, texts):
                wanted = places(plural or message)
                got = places(text)
                fits = got is not None and (got == wanted or plural and got.items() <= wanted.items())
                if not fits:
                    wrong.append(f"{path}: other parts in {json.dumps(text, ensure_ascii=False)}")
                if re.search(r"[\x00-\x1f]", text.translate({ord(c): None for c in plural or message})):
                    wrong.append(f"{path}: a control character in {json.dumps(text, ensure_ascii=False)}")
    return entries, [line.replace(str(ROOT) + "/", "") for line in wrong]


def quoted(text):
    table = {"\n": "\\n", "\t": "\\t", "\r": "\\r", "\\": "\\\\", '"': '\\"'}
    return '"' + "".join(table.get(c, c) for c in text) + '"'


def entry(key):
    message, many = key
    if many is None:
        return f"msgid {quoted(message)}\nmsgstr \"\"\n"
    return f"msgid {quoted(message)}\nmsgid_plural {quoted(many)}\nmsgstr[0] \"\"\nmsgstr[1] \"\"\n"


def unnamed():
    """The folders that ask for translations and are not in COMMANDS."""
    named = {folder for folders, _ in COMMANDS.values() for folder in folders}
    for path in sorted((ROOT / "userland").glob("*/src/**/*.rs")) + sorted(
            (ROOT / "userland/crates").glob("*/src/**/*.rs")):
        folder = path.relative_to(ROOT / "userland").as_posix().split("/src/")[0]
        if folder not in named and "bu_messages::begin(" in path.read_text(encoding="utf-8"):
            yield folder


# The names that a source gives to errors, beside the usual ones.
ERROR = re.compile(r"\bErr\(\s*(?:mut )?(\w+)\)|\b(?:map_err|inspect_err|unwrap_or_else|or_else)\(\s*(?:move )?\|(\w+)|"
                   r"\b(\w+): &?(?:mut )?(?:std::)?io::Error\b")
USUAL = {"e", "err", "error", "why"}
ENGLISH = re.compile(r"\b(?:errno::reason|file_error|write_reason|write_error)\(")
FORMAT = re.compile(r"\b(?:format|format_args|print|println|eprint|eprintln|write|writeln|panic)!\s*[(\[]")


def arguments(source, at):
    """What stands between a bracket, which ends at this place, and the one that closes it."""
    start, depth = at, 1
    while at < len(source) and depth:
        string = STRING.match(source, at)
        if string:
            at = string.end()
            continue
        depth += {"(": 1, "[": 1, "{": 1, ")": -1, "]": -1, "}": -1}.get(source[at], 0)
        at += 1
    return source[start:at - 1]


def errors_as_text(source):
    """The lines that write an error as text, where it can hold a message. A comment `// Display: why`
    in the line above allows one that cannot."""
    source = re.split(r"#\[cfg\(test\)\]\s*mod \w+ \{", source)[0]
    code = re.sub(r"(?m)^(\s*)//.*$", r"\1", source)
    # A name counts only in the function that gives it to an error.
    starts = [m.start() for m in re.finditer(r"(?m)^ *(?:pub(?:\([^)]*\))? )?(?:const )?fn ", code)]
    found = set()
    for start, end in zip([0, *starts], [*starts, len(code)]):
        body = code[start:end]
        names = {name for m in ERROR.finditer(body) for name in m.groups() if name and name != "_"}
        if names:
            names |= {name for name in USUAL if re.search(rf"[|(]{name}[|)]", body)}
        names = "|".join(sorted(names)) or r"(?!)"
        places = [m.start() for m in re.finditer(rf"\b(?:{names})\.to_string\(\)|\bto_string\(&?(?:{names})\)", body)]
        places += [m.start() for m in ENGLISH.finditer(body)]
        for m in FORMAT.finditer(body):
            own = arguments(body, m.end())
            text = STRING.search(own)
            if text and (re.search(rf"\{{(?:{names})(?::[^}}?]*)?\}}", text[0]) or
                         re.search(rf"[,=]\s*&?(?:{names})\s*(?:,|$)", own[text.end():])):
                places.append(m.start())
        found.update(code.count("\n", 0, start + place) for place in places)
    lines = source.split("\n")
    return [n + 1 for n in sorted(found) if n == 0 or not lines[n - 1].strip().startswith("// Display: ")]


def texts_of_errors():
    """Where a command that speaks the user's language writes an error as text."""
    wrong = []
    folders = [(folder, helps) for folders, helps in COMMANDS.values() for folder in folders]
    for folder, helps in folders + [(name, None) for name in SHARED_FOLDERS if name.endswith(("-choice", "-quote", "-opt"))]:
        for path in sorted((ROOT / "userland" / folder / "src").rglob("*.rs")):
            source = path.read_text(encoding="utf-8")
            # Of the folders with other commands too, the sources that have messages count. Those of bin/
            # are commands of their own, which speak English.
            own = helps is None or MACRO.search(source) or "text!(" in source and "commands" not in path.parts
            if path.name == "tests.rs" or path.stem.endswith("_tests") or "bin" in path.parts or not own:
                continue
            name = path.relative_to(ROOT).as_posix()
            wrong += [f"{name}:{line}: an error as text: make it a part of a message, or write bu_diag::reason(&error). "
                      "If it cannot hold a message, say so above it in a comment `// Display: why`"
                      for line in errors_as_text(source)]
    return wrong


def bare():
    """The uses of `raw(..)` of bu-messages that have no reason beside them."""
    for path in sorted((ROOT / "userland").glob("*/src/**/*.rs")) + sorted((ROOT / "userland/crates").glob("*/src/**/*.rs")):
        source = path.read_text(encoding="utf-8")
        if not re.search(r"bu_messages::raw\b|bu_messages::\{[^}]*\braw\b", source):
            continue
        lines = source.split("\n")
        for n, line in enumerate(lines):
            above = [own.strip() for own in lines[max(n - 2, 0):n]]
            if re.search(r"(?<![.\w])raw\(", line.split("//")[0]) and not any(own.startswith("//") for own in above):
                yield f"{path.relative_to(ROOT).as_posix()}:{n + 1}: raw(..) without its reason in a comment above it"


def report(chosen=None, verbose=False):
    """Print what is missing. The answer is whether an entry is wrong."""
    known, failed = messages(), False
    for folder in dict.fromkeys(unnamed()):
        print(f"userland/{folder} begins to speak other languages: add it to COMMANDS in scripts/translations.py")
        failed = True
    for line in [*texts_of_errors(), *bare()]:
        print(line)
        failed = True
    for folder in sorted(path for path in LANGUAGES.iterdir() if path.is_dir()):
        if chosen and folder.name not in chosen:
            continue
        entries, wrong = language(folder)
        for line in wrong:
            print(line)
        failed |= bool(wrong)
        missing = [key for key in known if not (key[0] in entries and all(entries[key[0]][1]))]
        if verbose:
            print(f"# {folder.name}")
            print("\n".join(entry(key) for key in missing))
        elif missing:
            first = ", ".join(json.dumps(key[0]) for key in missing[:3])
            print(f"{folder.name}: {len(missing)} of {len(known)} messages are in English only, such as {first}")
    return failed


def main(args):
    kind = args[0] if args else "count"
    if kind == "count":
        sys.exit(report())
    if kind == "missing":
        sys.exit(report(args[1:], True))
    if kind == "unused":
        known = {message for message, _ in messages()}
        for folder in sorted(path for path in LANGUAGES.iterdir() if path.is_dir()):
            for message in language(folder)[0]:
                if message not in known:
                    print(f"{folder.name}: {json.dumps(message)}")
    elif kind == "templates" and args[1:]:
        found = {}
        for name in args[1:]:
            if name == "shared":
                found.update(shared())
            else:
                for folder in COMMANDS[name][0]:
                    found.update(scan(folder, COMMANDS[name][1]))
        print("\n".join(json.dumps(message) for message, _ in found))
    elif kind == "table":
        owners = list(messages().values())
        for name in ["shared", *COMMANDS]:
            print(f"{name}\t{owners.count(name)}")
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
