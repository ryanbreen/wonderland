"""What a person types into each program: goals, each of them some keys, in an order by chance."""
import re

ORIGINALS = {"bash": "/usr/bin/bash", "vi": "/usr/bin/vim.basic", "less": "/usr/bin/less", "more": "/usr/bin/more",
             "nano": "/usr/bin/nano", "tmux": "/usr/bin/tmux", "screen": "/usr/bin/screen", "top": "/usr/bin/top",
             "htop": "/usr/bin/htop", "dialog": "/usr/bin/dialog", "whiptail": "/usr/bin/whiptail", "ncdu": "/usr/bin/ncdu",
             "man": "/usr/bin/man", "watch": "/usr/bin/watch", "rm": "/usr/bin/rm", "cp": "/usr/bin/cp",
             "parted": "/usr/sbin/parted", "ssh-keygen": "/usr/bin/ssh-keygen", "passwd": "/usr/bin/passwd", "fsck": "/usr/sbin/fsck"}
UP, DOWN, RIGHT, LEFT, HOME, END = "\x1b[A", "\x1b[B", "\x1b[C", "\x1b[D", "\x1b[H", "\x1b[F"
INSERT, DELETE, PAGE_UP, PAGE_DOWN = "\x1b[2~", "\x1b[3~", "\x1b[5~", "\x1b[6~"
ARROWS = [UP, DOWN, RIGHT, LEFT]
WORDS = "alpha beta gamma delta the quick brown fox it's and (then) a-b foo.bar x=1 [list] {item} 42 3.14 end; UPPER mixedCase under_score".split()
WIDE = ["日本語", "한글", "naïve", "café", "Ünï", "e\u0301te\u0301", "שלום", "مرحبا", "🙂", "ｆｕｌｌ", "œuvre", "—"]


def ctrl(letter):
    return chr(ord(letter.upper()) & 31) if letter != "?" else "\x7f"


def meta(text):
    return "\x1b" + text


def pieces(keys):
    return re.findall(r"\x1b\[[0-9;?<]*[a-zA-Z~]|\x1bO.|\x1b[^\x1b]|.\u0301?", keys, re.S)


def line(rng, most=9, wide=0.08, tab=0.05):
    words = [rng.choice(WIDE if rng.random() < wide else WORDS) for _ in range(rng.randint(0, most))]
    text = (rng.choice(["", "", "", "  ", "    "]) if words else "") + " ".join(words)
    return text.replace(" ", "\t", 1) if rng.random() < tab else text


def text(rng):
    """A file as people have them: also an empty one, long lines, tabs, wide letters, and no last newline."""
    kind = rng.random()
    if kind < 0.04:
        return ""
    lines = [line(rng) for _ in range(rng.choice([1, 3, 8, 20, 60]))]
    if kind < 0.3:
        for _ in range(rng.randint(1, 3)):
            lines[rng.randrange(len(lines))] = line(rng, 60, tab=0.3)
    return "\n".join(lines) + ("" if rng.random() < 0.1 else "\n")


class Program:
    """A program: its sessions, and what is left out when screens and files are compared."""
    ignored = re.compile(r"^\b$")
    sizes = [(24, 80), (24, 80), (10, 40), (40, 120)]
    any_key = 0.02
    #: Keys that nobody types here, such as those for a page of help, which has words of its own.
    never = re.compile(r"^\b$")
    #: Keys after a new size, for a program that leaves old rows on the screen.
    redraw = ""

    def plain(self, screen):
        return screen

    def content(self, name, content):
        return content

    def goals(self, rng, session):
        """(weight, name, function) of each goal. The function gives the keys, or a list of them for several steps."""
        raise NotImplementedError

    def steps(self, rng, session, count):
        goals = self.goals(rng, session)
        weights = [goal[0] for goal in goals]
        out = []
        for _ in range(count):
            chance = rng.random()
            if chance < 0.012:
                out.append(["resize", rng.choice(self.sizes), 0])
            elif chance < 0.012 + self.any_key:
                key = rng.choice([chr(rng.randint(1, 126)), rng.choice(ARROWS), meta(chr(rng.randint(33, 126)))])
                if not self.never.search(key):
                    out.append(["any", key, self.rest])
            else:
                _, name, keys = rng.choices(goals, weights)[0]
                keys = keys()
                keys = keys if isinstance(keys, list) else [keys]
                for part in keys if name not in self.apart else [piece for part in keys for piece in pieces(part)]:
                    part = re.sub(r"\x1b\[([ABCDFH])", "\x1bO\\1", part) if self.keypad else part
                    out.append([name, part, self.rest if part.endswith("\x1b") else 0])
        return out

    #: The program sets the keypad mode, in which a terminal sends other codes for the arrows.
    keypad = False
    #: How long two screens may differ while a session is made shorter.
    patience = 120
    #: Goals whose keys are typed one at a time, for a program that leaves some out when more come at once.
    apart = ()
    #: How long a program waits after an Escape for the rest of a key, in milliseconds, and a little more.
    rest = 0


class Bash(Program):
    rest = 30
    redraw = "\x0c"
    ignored = re.compile(r"^h/\.inputrc$")
    FILES = ["alpha.txt", "album", "two words.txt", "beta/one", "beta/two.c", "naïve.txt", "日本.txt", "it's", ".hidden", "a$b"]
    COMMANDS = ["echo {}", "echo {} {}", "ls", "cat alpha.txt", "printf '%s\\n' {}", "true", "false; echo $?", "echo \"{}\"", "cd beta", "cd ..", "x={}",
                "echo $x", "for i in 1 2; do echo $i; done", "echo {{a,b}}{}", "pwd", "echo '{}' | wc -c", "history 3", "! true", "echo !!",
                "echo !$", "echo !ec", "^a^b", "[ -f album ] && echo yes", "echo $(echo 3)", "echo {} {} {} {} {} {} {} {} {} {} {} {}", "fc -l -2",
                "if true; then", "echo one", "fi", "cat <<E", "E", "echo \\", "f() {{ echo in; }}", "f", "ls -d */", "echo {} # {}", "set -o emacs", "set -o vi"]
    SETTINGS = ["set show-all-if-ambiguous on", "set completion-ignore-case on", "set colored-stats on", "set visible-stats on", "set mark-directories off",
                "set menu-complete-display-prefix on", "set completion-query-items 5", "set page-completions off", "set enable-bracketed-paste off",
                "set horizontal-scroll-mode on", "set revert-all-at-newline on", "set mark-modified-lines on", "set history-preserve-point on",
                "set show-all-if-unmodified on", "set skip-completed-text on", "set show-mode-in-prompt on", "set match-hidden-files off",
                "set print-completions-horizontally on", "set completion-prefix-display-length 3", "set colored-completion-prefix on",
                "set echo-control-characters off", "set completion-map-case on", "set blink-matching-paren on", "set enable-active-region off",
                "TAB: menu-complete", '"\\e[A": history-search-backward', '"\\e[B": history-search-forward', '"\\C-xm": "echo macro"',
                '"\\C-xd": dump-nothing', '"\\C-w": backward-kill-word', '"\\M-k": kill-whole-line', '"\\C-xq": "\\C-a\\"\\C-e\\""', "set bell-style none"]

    def session(self, rng):
        vi = rng.random() < 0.4
        settings = ["set keyseq-timeout 10"] + (["set editing-mode vi"] if vi else []) + (rng.sample(self.SETTINGS, rng.randint(1, 4)) if rng.random() < 0.5 else [])
        history = [self.command(rng) for _ in range(rng.choice([0, 3, 12]))]
        history = [item for item in history if "\n" not in item and item]
        prompt = rng.choice(["$ ", "$ ", "$ ", r"\[\e[32m\]green\[\e[0m\]> ", r"two\nlines\$ ", r"\W \! \# \$ ", "日本 $ ", "a prompt that is rather long for a line of this width $ "])
        session = {"command": ["/k/bin/bash", "--rcfile", "/t/h/rc", "-i"], "size": rng.choice(self.sizes), "env": {"HISTSIZE": "50"},
                   "files": {"h/.inputrc": "\n".join(settings) + "\n", "h/rc": f"PS1='{prompt}'\nPS2='> '\n" + rng.choice(["", "shopt -s histverify\n", "HISTCONTROL=ignoreboth\n", "shopt -s checkwinsize\n"]),
                             "h/.bash_history": "".join(item + "\n" for item in history), "beta/deep": None, **{name: "one\ntwo\n" for name in self.FILES}}}
        if vi:
            session["redraw"] = "\x1b\x0ca"
        session["steps"] = self.steps(rng, {"vi": vi, "marks": "set enable-bracketed-paste off" not in settings}, rng.randint(8, 60)) + [["leave", "\x03", 0], ["leave", "\x03", 0], ["leave", "exit\r", 0]]
        return session

    def command(self, rng):
        template = rng.choice(self.COMMANDS)
        return template.format(*(rng.choice(WIDE if rng.random() < 0.15 else WORDS[:12]).replace("(", "").replace("'", "").replace(")", "") for _ in range(12)))

    def goals(self, rng, session):
        def times(keys, most=6):
            return lambda: rng.choice(keys) * rng.choice([1, 1, 1, 2, 3, rng.randint(1, most)])

        def one(keys):
            return lambda: rng.choice(keys)

        def count(keys):
            return lambda: meta(rng.choice(["3", "-", "-2", "1\x1b2", "0", "5"])) + rng.choice(keys)

        def search():
            word = rng.choice(["e", "ec", "al", "echo", "a", "for", "zz", "1", " "])
            keys = ctrl("r") + word + ctrl("r") * rng.randint(0, 2) + rng.choice(["", "", "\x7f", ctrl("w"), "x"])
            return keys + rng.choice(["\r", ctrl("g"), ctrl("a"), RIGHT, meta("f"), ctrl("j"), ctrl("c")])

        def complete():
            return rng.choice(["echo al", "ls ", "cat b", "cat two", "echo na", "ls beta/", "ech", "cat 日", "echo $HO", "cat it", "echo \"two", "ls .h", "cat zz", "tru", "echo 'al", "echo ~/", "cat a"]) \
                + rng.choice(["\t", "\t\t", "\t\t\t", meta("?"), meta("*"), meta("/"), "\tx", ctrl("x") + "/", meta("$"), meta("!"), meta("~")])
        def paste():
            # In the command mode of vi, ours takes a paste as text, as its page says.
            text = rng.choice(["pasted", "two\nlines", "tab\there", "日本", "echo a\n"])
            text = f"\x1b[200~{text}\x1b[201~" if session["marks"] else "pasted"
            return ["\x1b", "a", text] if session["vi"] else text
        common = [
            (14, "type", lambda: line(rng, 4)),
            (12, "command", lambda: self.command(rng) + "\r"),
            (6, "enter", one(["\r", "\r", "\n"])),
            (4, "type a command", lambda: self.command(rng)),
            (7, "history", times([UP, DOWN, ctrl("p"), ctrl("n"), UP])),
            (5, "search", search),
            (6, "complete", complete),
            (2, "interrupt", one([ctrl("c")])),
            (1.5, "clear", one([ctrl("l")])),
            (1.5, "quoted", lambda: ctrl("v") + rng.choice(["\t", "\x1b", "\x01", "x", "\x7f"])),
            (2, "paste", paste),
            (7, "arrows", times([LEFT, RIGHT, LEFT])),
            (4, "line ends", one([HOME, END, ctrl("a"), ctrl("e")])),
            (4, "erase", times(["\x7f", DELETE, "\x7f"])),
            (3, "kill back", one([ctrl("u"), ctrl("w")])),
            (1, "end of file", lambda: "x" + ctrl("d"))]
        emacs = [
            (8, "move", times([ctrl("b"), ctrl("f"), meta("b"), meta("f"), "\x1b[1;5C", "\x1b[1;5D"])),
            (3, "count", count([ctrl("b"), ctrl("f"), meta("b"), meta("d"), "\x7f", ctrl("k"), "x", meta("u"), ctrl("d"), ctrl("t"), UP])),
            (6, "kill", times([ctrl("k"), ctrl("u"), ctrl("w"), meta("d"), meta("\x7f"), meta("\\")], 3)),
            (6, "yank", one([ctrl("y"), ctrl("y") + meta("y"), ctrl("y") + meta("y") * 2, meta("."), meta(".") * 2, meta("_"), meta("\x19"), meta("2") + meta(".")])),
            (4, "undo", times([ctrl("_"), ctrl("x") + ctrl("u")])),
            (1, "revert", one([meta("r")])),
            (4, "case", one([meta("u"), meta("l"), meta("c"), ctrl("t"), meta("t")])),
            (3, "mark", one([meta(" "), ctrl("x") + ctrl("x"), meta(" ") + ctrl("b") * 3 + ctrl("x") + ctrl("x")])),
            (2, "find", lambda: rng.choice([ctrl("]"), meta("\x1d")]) + rng.choice("aeo tx")),
            (2, "macro", one([[ctrl("x") + "(", "a", "b", ctrl("b"), ctrl("x") + ")", ctrl("x") + "e"], ctrl("x") + "e"])),
            (1, "expand", one([meta("\x05"), meta("^"), meta("#"), meta("&"), ctrl("x") + "*", ctrl("x") + "g", meta("g")])),
            (1, "ends of history", one([meta("<"), meta(">"), meta("p") + "e\r", meta("n") + "a\r", ctrl("o")])),
            (1, "overwrite", lambda: INSERT + "ov" + rng.choice(["", INSERT])),
            (0.5, "stop", one([ctrl("s") + "a\r", ctrl("g"), ctrl("x") + ctrl("g"), ctrl("x") + "!", ctrl("x") + "$", meta("\t")]))]
        motions = ["h", "l", "w", "b", "e", "0", "$", "^", "W", "B", "E", "fa", "Fe", "to", "Tx", ";", ",", "%", "|", "5|", "2w", "3h", " "]
        vi = [
            (14, "command mode", lambda: "\x1b"),
            (12, "go", times(motions, 3)),
            (4, "insert", one(["i", "a", "I", "A"])),
            (6, "delete", lambda: rng.choice(["d", "c", "y"]) + rng.choice([*motions, "d", "c", "y"])),
            (5, "small change", one(["x", "X", "D", "C", "S", "s", "Y", "rz", "r ", "~", "3~", "2x", "3rq", "R", "#", "r日"])),
            (4, "put", one(["p", "P", "2p", "yyp"])),
            (4, "undo", times(["u", "U"])),
            (4, "again", lambda: rng.choice(["x", "dw", "cwnew\x1b", "aend\x1b", "r1", "D"]) + rng.choice(["", "w", "0", "b"]) + rng.choice([".", "3.", "."])),
            (4, "history", times(["k", "j", "-", "+", "G", "1G", "2G"])),
            (3, "search", lambda: rng.choice("/?") + rng.choice(["ec", "a", "zz", "^echo"]) + "\r" + rng.choice(["", "n", "N", "nn"])),
            (2, "complete", one(["=", "\\", "*"])),
            (1, "word", one(["_", "2_", "ma", "`a", "@a", "&"]))]
        return common + (vi if session["vi"] else emacs)


class Vi(Program):
    """Each goal ends in command mode, as a person who knows vi does. A few keys by chance change that."""
    rest = 40
    any_key = 0.008
    # Vim shows some errors of insert mode for a second.
    patience = 1500
    ignored = re.compile(r"\.sw[a-p]$|^h/\.vim(rc|info)|^h/\.cache")
    SETTINGS = ["number", "relativenumber", "list", "nowrap", "hlsearch", "incsearch", "ignorecase", "smartcase", "expandtab", "shiftwidth=4",
                "tabstop=4", "autoindent", "textwidth=30", "scrolloff=3", "laststatus=2", "noruler", "noshowcmd", "cursorline", "linebreak", "nostartofline",
                "virtualedit=block", "whichwrap+=<,>,h,l", "nojoinspaces", "splitbelow", "wrapscan", "nowrapscan", "gdefault", "smarttab"]
    MOTIONS = ["h", "j", "k", "l", "w", "b", "e", "W", "B", "E", "0", "$", "^", "gg", "G", "{", "}", "(", ")", "H", "M", "L", "%", "fa", "te", "Fo", "T ", ";", ",",
               "5j", "3w", "2b", "10l", "3G", "ge", "g_", "gj", "gk", "+", "-", "_", "|", "20|", "n", "N", "*", "#", "'a", "`a", "``", "''", "[[", "]]"]
    OBJECTS = ["iw", "aw", "iW", "aW", "i(", "a(", "i{", "a[", "i\"", "a'", "ip", "ap", "is", "as", "it"]
    EX = ["s/a/b/", "s/the/THE/g", "%s/a/b/g", "%s/\\<\\w/X/", "%s/o/&&/", "g/the/d", "v/a/d", "g/a/s/$/ end/", "3", "$", "1,3d", ".,+2y", "pu", "t.", "m0", "m$", "%>",
          "set nu!", "set list!", "set wrap!", "set hls!", "noh", "sort", "sort u", "1,3j", "undo", "redo", "r u.txt", "w", "w! v.txt", "norm Ax", "%norm Iy", "=", "ma b",
          "'<,'>s/a/b/", "&&", "nosuch", "99999", "s/zzz/y/", "1,2!sort", "r !echo hi", "co$", "k c", "pwd", "file", "retab", "ce", "ri 30", "le 2"]

    def session(self, rng):
        session = {"command": ["/k/bin/vi", "t.txt"], "size": rng.choice(self.sizes),
                   "files": {"t.txt": text(rng), "u.txt": "one\ntwo words\n\tthree\n",
                             "h/.vimrc": "set nocompatible ruler showcmd ttimeoutlen=10 noswapfile viminfo= shortmess+=I noarabicshape backspace=indent,eol,start\n" + "".join(f"set {name}\n" for name in rng.sample(self.SETTINGS, rng.randint(0, 5)))}}
        session["steps"] = [["start", "yw", 0], *self.steps(rng, session, rng.randint(10, 60)), ["leave", "\x1b", self.rest], ["leave", "\x1b", self.rest], ["leave", ":wqa!\r", 0]]
        return session

    def plain(self, screen):
        # How long ago a change was. Right after O, vim's ruler still tells what was on the screen before.
        # After an error in a visual mode it is gone for a moment.
        def row(text):
            text = re.sub(r"^(E\d+: .*?|<.*Octal \d+|[0-9a-f ]{2,8})   .*", r"\1", re.sub(r"(,\S+ +)Top$", r"\1All", re.sub(r"^(-- INSERT.*\S) +(Top|Bot|All|\d+%)$", r"\1", text)))
            return re.sub(r" +\d+ seconds? ago", " N seconds ago", re.sub(r"^Type(  :qa  and press <Enter> to exit|\.\.\.)\S* [vV]im?\b *", "Type", text))
        rows = {number: row(text) for number, text in screen[2].items()}
        gone = {number: len(text) + 1 for number, text in rows.items() if text != screen[2][number] and not text.startswith("Type")}
        looks = [look for look in screen[3] if int(look.split()[2]) <= gone.get(look.split()[1], 999)]
        return screen[0], screen[1], rows, looks

    def goals(self, rng, session):
        def one(keys):
            return lambda: rng.choice(keys)

        def count():
            return rng.choice(["", "", "", "", "2", "3", "7"])

        def motion():
            return count() + rng.choice(self.MOTIONS)

        def typed():
            parts = [line(rng, 5)]
            for _ in range(rng.choice([0, 0, 1, 2, 4])):
                parts.append(rng.choice(["\r", "\r", "\x7f" * rng.randint(1, 4), ctrl("w"), ctrl("u"), ctrl("t"), ctrl("d"), ctrl("r") + '"', ctrl("y"), ctrl("e"), ctrl("n"),
                                         ctrl("p") * 2, ctrl("v") + "\t", ctrl("o") + rng.choice(["w", "x", "D", "0", "u"]), UP, LEFT, DOWN, RIGHT, HOME, END, DELETE, "\t", ctrl("a"), ctrl("k") + "e:"]))
                parts.append(line(rng, 3))
            return [*parts, "\x1b"]

        def insert():
            return [rng.choice(["i", "a", "I", "A", "o", "O", "i", "a", "o", "3i", "gi", "R", "2o"]), *typed()]

        def operator():
            act = rng.choice(["d", "d", "d", "y", "y", "c", "c", ">", "<", "gu", "gU", "g~", "gq"])
            to = rng.choice([rng.choice(self.OBJECTS), rng.choice(self.OBJECTS), motion(), motion(), act[-1]])
            keys = rng.choice(["", "", "", '"a', '"A', '"_', '"1']) + count() + act + to
            return [keys, *typed()] if act == "c" else keys

        def visual():
            kind = rng.choice(["v", "V", ctrl("v")])
            keys = [kind + rng.choice(["", "", "iw", "ip", "a("])] + [rng.choice([motion(), motion(), "o", "O", rng.choice(self.OBJECTS)]) for _ in range(rng.randint(1, 3))]
            last = rng.choice(["d", "y", "x", "J", "u", "U", "~", ">", "<", "rx", "p", "gJ", "\x1b", "\x1bgv\x1b", "D", "Y", ":s/a/b/\r", "c", "I", "A", "$A", "s", ctrl("a"), "gq"])
            if last in ("c", "I", "A", "$A", "s"):
                return [*keys, last, line(rng, 2), "\x1b"] if kind != "v" or last in ("c", "s") else [*keys, "c", line(rng, 2), "\x1b"]
            return [*keys, last]

        def macro():
            return rng.choice([["qa", rng.choice(["x", "dw", "A!\x1bj", "ihi \x1b", "0wj"]), "q"], "@a", "@a", "2@a", "@@"])

        def ex():
            return ":" + rng.choice(self.EX) + "\r"

        def asked():
            keys = rng.choice(["set nu", "s/a/b", "echo 1", "%s/x"])
            return [":", keys, rng.choice(["\x7f\x7f", ctrl("w"), ctrl("u"), ctrl("b") + "x", LEFT * 2 + "y", ctrl("e"), "\t", UP, UP * 2 + DOWN, ctrl("r") + ctrl("w")]), rng.choice(["\x1b", "\x1b", "\r", ctrl("c")])]

        def search():
            return rng.choice("//?") + rng.choice(["the", "a", "\\<b", "[aeiou]x", "zzz", "qu*", "^$", "\\d\\+", "x\\|y", "日", "the/e", ""]) + "\r" + rng.choice(["", "n", "N", "nn", "cgn!\x1b."])
        return [
            (24, "move", motion), (8, "move more", lambda: motion() * rng.randint(2, 6)),
            (4, "scroll", lambda: count() + rng.choice([ctrl("d"), ctrl("u"), ctrl("f"), ctrl("b"), ctrl("e"), ctrl("y"), "zt", "zz", "zb", "z\r", "z.", "z-", "zl", "zh"])),
            (5, "arrows", lambda: rng.choice([*ARROWS, HOME, END, PAGE_UP, PAGE_DOWN]) * rng.randint(1, 4)),
            (14, "insert", insert), (14, "operator", operator), (10, "visual", visual), (8, "undo", one(["u", "u", "uu", "3u", ctrl("r"), "U", "g-", "g+"])),
            (8, "small", lambda: count() + rng.choice(["x", "X", "D", "J", "gJ", "rz", "r\r", "~", ctrl("a"), ctrl("x"), "Y", "dd", "yy", "&", "g&", "gUU", "ga", "g8"])),
            (8, "put", lambda: rng.choice(["", "", '"a', '"1', '"0']) + count() + rng.choice(["p", "P", "gp", "gP", "]p"])), (6, "again", lambda: count() + "."),
            (2, "mark", one(["ma", "mb", "m'", "'b", "`[", "`]", "'.", "g;", "g,", ctrl("o"), "\t"])), (4, "macro", macro), (9, "ex", ex), (3, "asked", asked), (6, "search", search),
            (4, "window", lambda: rng.choice([ctrl("w") + key for key in ["s", "v", "w", "w", "c", "o", "j", "k", "h", "l", "+", "-", "=", "_", "|", "p", "t", "b", "x", "r", "n"]] + [":sp u.txt\r", ":vs\r", ":e u.txt\r", ":bn\r", ":q\r", ":tabe u.txt\r", "gt"])),
            (1, "screen", one([ctrl("l"), ctrl("g"), "g" + ctrl("g"), ctrl("c"), "ZX"]))]


def typed_line(rng, text, chance=0.3):
    """Something typed on a command line, now and then with a mistake and a correction."""
    if rng.random() > chance:
        return text
    at = rng.randint(0, len(text))
    return rng.choice([text[:at] + "zq\x7f\x7f" + text[at:], text + LEFT * 2 + "x\x7f" + RIGHT * 2, text + HOME + "x" + DELETE + "\x7f" + END])


PATTERNS = ["the", "a", "[aeiou]x", "zzz", "quick|lazy", "^$", "e.*o", "日", "x=", "\\.", "(then)", "UPPER", "fox it's"]


class Less(Program):
    never = re.compile("[hHVv\x1b]")
    keypad = True
    OPTIONS = ["-N", "-S", "-i", "-M", "-m", "-s", "-g", "-J", "-j5", "-j.5", "-x4", "-~", "-w", "-#8", "-I", "-a", "-h3", "-G", "--wordwrap", "-R", "--incsearch", "-W", "-F", "-e"]

    def session(self, rng):
        names = rng.choice([["t.txt"], ["t.txt"], ["t.txt", "u.txt", "v.txt"]])
        session = {"command": ["/k/bin/less", *rng.sample(self.OPTIONS, rng.choice([0, 0, 1, 2, 3])), *names], "size": rng.choice(self.sizes), "env": {"LESSHISTFILE": "-"},
                   "files": {"t.txt": text(rng) * rng.choice([1, 1, 3]), "u.txt": "one\ntwo words\n\tthree\n", "v.txt": "".join(f"{n} the line\n" for n in range(1, 90))}}
        session["steps"] = [*self.steps(rng, session, rng.randint(10, 70)), ["leave", "\x03", 0], ["leave", "q", 0], ["leave", "q", 0]]
        return session

    def goals(self, rng, session):
        def count(chance=0.2):
            return rng.choice(["2", "3", "7", "12", "0"]) if rng.random() < chance else ""

        def one(keys, chance=0.2):
            return lambda: count(chance) + rng.choice(keys)

        def times(keys):
            return lambda: rng.choice(keys) * rng.choice([1, 1, 2, 3, 6])

        def search():
            keys = rng.choice("///??&") + rng.choice(["", "", "", "", "!", ctrl("n"), ctrl("r"), ctrl("w"), ctrl("k"), "*"])
            return count(0.1) + keys + typed_line(rng, rng.choice([*PATTERNS, ""])) + "\r" + rng.choice(["", "n", "N", "nn", "nNn"])
        return [
            (20, "screens", times([" ", "f", "b", "d", "u", ctrl("f"), ctrl("b"), ctrl("d"), ctrl("u"), ctrl("v"), meta("v"), PAGE_DOWN, PAGE_UP])),
            (16, "lines", times(["j", "k", "\r", "e", "y", ctrl("n"), ctrl("p"), ctrl("e"), ctrl("y"), ctrl("k"), DOWN, UP, "J", "K"])),
            (6, "several", one([" ", "b", "d", "u", "j", "k", "z", "w", "J", "K"], 0.8)), (10, "go", one(["g", "G", "<", ">", "p", "%", "P", HOME, END, meta("<"), meta(">")], 0.5)),
            (5, "aside", one([LEFT, RIGHT, RIGHT, meta("("), meta(")"), meta("{"), meta("}")])), (16, "search", search), (4, "again", one(["n", "N", meta("u"), meta("U"), meta("n"), meta("N")])),
            (4, "brackets", one(["{", "}", "(", ")", "[", "]"])),
            (5, "marks", lambda: rng.choice(["ma", "mb", "Ma", "'a", "'b", "''", "'^", "'$", ctrl("x") * 2, meta("m") + "a", "'z"])),
            (6, "option", lambda: rng.choice(["-N\r", "-S", "-i", "-I", "-s", "-g", "-J", "-m", "-M", "-w", "_N", "_i", "-+S", "-!i", "-x8\r", "-j3\r", "-#4\r", "--wordwrap\r", "__tabs\r", "-zx\r", "--line-n\t\r", "-z5\r", "-PX%l?e end.\r"])),
            (4, "files", lambda: rng.choice([":n", ":p", ":x", ":d", ":e u.txt\r", ":e v.t\t\r", ":e nosuch\r", "=", ctrl("g"), ":f", "2:x"])),
            (2, "draw", one(["r", "R", ctrl("l"), ctrl("r")])), (2, "command", lambda: rng.choice(["!echo hi\r\r", "!echo %\r\r", "+j\r", "+\r", "#echo %f\r\r"])),
            (2, "stop", lambda: rng.choice(["/abc" + ctrl("g"), "/the" + ctrl("u") + "a\r", ":\x7f", "/a\x7f\x7f", "12" + "\x7f\x7f", "5" + ctrl("g"), "/" + UP + "\r", "?" + UP * 2 + DOWN + "\r"]))]


class More(Program):
    def session(self, rng):
        names = rng.choice([["t.txt"], ["t.txt"], ["v.txt", "t.txt", "u.txt"], ["v.txt"]])
        options = rng.choice([[], [], [], ["-d"], ["-s"], ["-p"], ["-f"], ["-n", "7"], ["+5"]])
        session = {"command": ["/k/bin/more", *options, *names], "size": rng.choice(self.sizes),
                   "files": {"t.txt": text(rng) * rng.choice([1, 3, 6]), "u.txt": "one\ntwo words\n\tthree\n", "v.txt": "".join(f"{n} the line\n" for n in range(1, 150))}}
        if options == ["-d"]:
            # Ours clears a prompt of two rows, and the original one row of it.
            session["size"] = [24, 80]
        session["steps"] = [*self.steps(rng, session, rng.randint(6, 30)), ["leave", "q", 0], ["leave", "\x03", 0]]
        return session

    def goals(self, rng, session):
        def one(keys):
            return lambda: rng.choice(["", "", "", "2", "5"]) + rng.choice(keys)
        return [(20, "on", one([" ", "\r", "\r", "\r", "d", ctrl("d"), DOWN, PAGE_DOWN])), (8, "back", one(["b", ctrl("b"), UP, PAGE_UP])), (4, "skip", one(["s", "f", ctrl("f")])), (3, "size", one(["z"])),
                # Without a match ours stays where it is, as its page says.
                (8, "search", lambda: "/" + typed_line(rng, rng.choice(["the", "line", "9", "1.*l", "e"])) + "\r" + rng.choice(["", "n", "'"])),
                (5, "tell", one(["=", ":f", ctrl("l"), "."])), (2, "files", lambda: rng.choice([":n", ":p"])), (2, "command", lambda: "!echo hi\r")]


class Nano(Program):
    keypad = True
    rest = 60
    any_key = 0.01
    patience = 1600
    redraw = "\x0c"
    OPTIONS = ["-l", "-i", "-E", "-T4", "-w", "-S", "-c", "-m", "-A", "-J20", "-r30", "-b", "-x", "-0", "-M", "-W", "-k", "-K", "-q", "-/", "-e", "-j", "-L", "-a", "-_"]

    def plain(self, screen):
        rows = {number: re.sub(r"^  (?:GNU nano \d\S*|nano \d\S*  )", " " * 14, text) for number, text in screen[2].items()}
        return screen[0], screen[1], rows, screen[3]

    def session(self, rng):
        session = {"command": ["/k/bin/nano", *rng.sample(self.OPTIONS, rng.choice([0, 0, 1, 2, 3])), "t.txt"], "size": rng.choice(self.sizes),
                   "files": {"t.txt": text(rng), "u.txt": "one\ntwo words\n\tthree\n"}}
        session["steps"] = [*self.steps(rng, session, rng.randint(10, 60)), ["leave", "\x03", 0], ["leave", "\x03", 0], ["leave", ctrl("o") + "\x15out.txt\r", 0], ["leave", ctrl("x"), 0], ["leave", "n", 0]]
        return session

    def goals(self, rng, session):
        def one(keys):
            return lambda: rng.choice(keys)

        def times(keys):
            return lambda: rng.choice(keys) * rng.choice([1, 1, 2, 3, 6])
        moves = [*ARROWS, *ARROWS, ctrl("f"), ctrl("b"), ctrl("n"), ctrl("p"), ctrl("a"), ctrl("e"), HOME, END, PAGE_UP, PAGE_DOWN, meta("\\"), meta("/"), ctrl("v"), ctrl("y"), meta(" "), ctrl(" "),
                 "\x1b[1;5C", "\x1b[1;5D", "\x1b[1;5A", "\x1b[1;5B", meta("("), meta(")"), meta("]"), meta("-"), meta("+"), "\x1b[1;3A", "\x1b[1;3B"]
        marked = ["\x1b[1;2C", "\x1b[1;2D", "\x1b[1;2A", "\x1b[1;2B", "\x1b[1;6C", "\x1b[1;2F", "\x1b[1;2H"]

        def typed():
            return [line(rng, 6) + rng.choice(["", "\r", "\r", "\x7f\x7f", "\t"]), line(rng, 3)]

        def search():
            keys = rng.choice([ctrl("w"), ctrl("w"), ctrl("q")])
            toggle = rng.choice(["", "", "", meta("r"), meta("c"), meta("b")])
            return [keys + toggle + typed_line(rng, rng.choice(["the", "a", "zzz", "fox", "日", "x=", ""])) + "\r", rng.choice(["", meta("w"), meta("q"), meta("w") * 2])]

        def replace():
            return [ctrl("\\") + rng.choice(["a", "the", "o", "e"]) + "\r", rng.choice(["X", "", "longer text"]) + "\r", rng.choice(["y", "n", "a", ctrl("c"), "yyn", "ya"]), ctrl("c")]

        def menu():
            return rng.choice([[ctrl("r"), "u.txt\r"], [ctrl("r"), "u\t\r"], [ctrl("r"), "nosuch\r"], [ctrl("r"), ctrl("c")], [ctrl("o"), "\x7f" * 5 + "w.txt\r"], [ctrl("o"), ctrl("c")], [ctrl("o"), "\r"],
                               [ctrl("x"), ctrl("c")], [ctrl("w"), UP, DOWN, ctrl("c")], [ctrl("t"), ctrl("c")], [ctrl("t"), "sort t.txt\r"], [ctrl("t"), "|sort\r"], [ctrl("t"), "nosuch\r"], [ctrl("w"), ctrl("t"), "3\r"], [ctrl("\\"), ctrl("c")]])
        return [(20, "move", times(moves)), (16, "type", typed), (8, "delete", times(["\x7f", "\x7f", ctrl("d"), DELETE, "\x1b[3;5~", meta("\x7f")])),
                (10, "cut", one([ctrl("k"), ctrl("k") * 3, ctrl("u"), ctrl("k") + ctrl("u") * 2, meta("6"), meta("6") + ctrl("u"), meta("t"), "\x1b[3;6~"])),
                (10, "mark", lambda: [rng.choice([meta("a"), ctrl("^"), ""]), *(rng.choice([*marked, *moves]) for _ in range(rng.randint(1, 4))), rng.choice([ctrl("k"), meta("6"), meta("a"), "x", "\t", "\x1b[Z", "\x7f", ctrl("u")])]),
                (8, "undo", times([meta("u"), meta("u"), meta("e")])), (8, "search", search), (4, "replace", replace), (6, "menu", menu),
                (4, "line", lambda: ctrl("_") + rng.choice(["3\r", "1,4\r", "-2\r", "99\r", ",5\r", "x\r", "\r", ctrl("c")])),
                (5, "justify", one([ctrl("j"), meta("j"), meta("}"), meta("{"), ctrl("j") + meta("u"), meta("3"), ctrl("]")])),
                (5, "tell", one([ctrl("c"), meta("d"), ctrl("l"), ctrl("s")])), (2, "macro", lambda: [meta(":"), line(rng, 2) + rng.choice(["\r", DOWN, ""]), meta(":"), meta(";")]),
                (4, "option", one([meta("x"), meta("c"), meta("s"), meta("p"), meta("i"), meta("k"), meta("n"), meta("o"), meta("h"), meta("z")])),
                (2, "anchor", one(['\x1b"', "\x1b'"])), (2, "sign", lambda: meta("v") + rng.choice(["\t", ctrl("a"), "000041", "x"]))]


class Multiplexer(Program):
    """What tmux and screen have in common: programs that write into windows."""
    rest = 40
    any_key = 0
    patience = 900
    apart = ("name", "command", "before", "copy", "tree", "list", "windows", "panes", "type")
    ignored = re.compile(r"^(h/|s$|s/)")
    RUN = ["echo one two", "seq 40", "cat t.txt", "cat u.txt", "printf '\\033[1;31mred\\033[0m \\033[44mblue\\033[0m\\n'", "clear", "echo 日本語 naïve e\u0301", "seq 1 7", "printf 'a\\tb\\tc\\n'",
           "printf '\\033[?1049h\\033[2;3Hfull'", "printf '\\033[?1049l'", "printf '\\033]2;a title\\007'", "cat", "printf '%0200d\\n' 7", "sh", "exit", "stty size", "printf '\\033[4;7mx\\033[m\\033[38;5;99my\\033[48;2;9;99;9mz\\033[m\\n'"]

    def typed(self, rng):
        return typed_line(rng, rng.choice(self.RUN), 0.15) + rng.choice(["\r", "\r", "\r", "\r", ""])

    def both(self, rng, session, second, leave):
        """Steps, now and then with a second person at the same session."""
        # The key Delete says nothing to most of what runs here.
        steps = [[goal, keys.replace(DELETE, "") if goal != "resize" else keys, rest] for goal, keys, rest in self.steps(rng, session, rng.randint(6, 40))]
        if rng.random() < 0.2:
            session["second"] = second
            at = rng.randint(0, len(steps))
            steps[at:] = [["before", "\x1b", self.rest], ["terminal", 1, 0], *([["resize", rng.choice(self.sizes), 0]] if rng.random() < 0.5 else []), *steps[at:], ["terminal", 0, 0]]
        session["steps"] = steps + [["leave", key, 0] for keys in leave for key in pieces(keys)]
        return session


class Tmux(Multiplexer):
    OPTIONS = ["setw -g mode-keys vi", "set -g mouse on", "set -g status-position top", "set -g base-index 1", "set -g status-justify centre", "setw -g pane-border-status top",
               "set -g status 2", "set -g prefix C-a", "set -g renumber-windows on", "setw -g pane-border-lines heavy", "set -g status-style bg=blue,fg=white", "setw -g pane-base-index 1",
               "set -g status-keys vi", "setw -g window-status-current-style reverse", "set -g history-limit 20", "setw -g wrap-search off", "set -g display-time 3000", "set -g word-separators ' .'"]
    COMMANDS = ["splitw -h", "splitw -l 5", "splitw -hb -l 20%", "neww -n new", "selectl tiled", "selectl even-horizontal", "selectl main-vertical", "setw mode-keys vi", "set status off", "set status on", "renamew 'a b'", "swapp -D",
                "rotatew", "breakp", "joinp -s 0 -t 1", "movew -t 7", "killp", "resizep -L 5", "resizep -y 4", "setw synchronize-panes", "set pane-border-status bottom", "display '#{window_width}x#{pane_height} #{pane_index}'", "nosuch",
                "splitw -x", "swapw -t 0", "killw -t 9", "display-popup -w 30 -h 6 cat", "display-menu -T menu One o 'display 1' Two t 'display 2' '' Three h ''", "confirm 'killp'", "command-prompt -p 'say,then' 'display \"%1 %2\"'",
                "clock-mode ; send q", "clearhist", "pasteb", "setb 'some text'", "showb", "choose-tree -w", "choose-buffer", "switchc -n", "new -d -s other", "send -X cancel", "copy-mode -u", "respawnp -k", "selectp -t 0 ; killp -a", "set -g status-left '[#W] '", "capturep ; pasteb"]

    def plain(self, screen):
        # A list of buffers tells when each was made.
        return screen[0], screen[1], {number: re.sub(r"\b\d\d:\d\d\b", "TT:TT", row) for number, row in screen[2].items()}, screen[3]

    def session(self, rng):
        options = rng.sample(self.OPTIONS, rng.choice([0, 0, 1, 2, 3]))
        conf = ["set -g status-right ''", "set -s escape-time 10", "set -g assume-paste-time 0", "set -g automatic-rename off", "set -g repeat-time 0", "set -g display-time 0", "set -g display-panes-time 90000", *options]
        session = {"command": ["/k/bin/tmux", "-S", "/t/s", "-f", "/t/conf", "new", "-s", "main", "-n", "first"], "size": rng.choice(self.sizes),
                   "files": {"conf": "\n".join(conf) + "\n", "t.txt": text(rng), "u.txt": "one\ntwo words\n\tthree\n"}}
        self.prefix = ctrl("a") if "set -g prefix C-a" in options else ctrl("b")
        self.vi = "setw -g mode-keys vi" in options
        return self.both(rng, session, ["/k/bin/tmux", "-S", "/t/s", "attach"], ["\x1b", "q", "\x03", self.prefix + ":kill-server\r"])

    def goals(self, rng, session):
        prefix = self.prefix

        def keys(*choices):
            return lambda: prefix + rng.choice(choices)

        def moves(most=5):
            wanted = ([*"hjklwbe0$^GgHMLWBE{}", ctrl("u"), ctrl("d"), ctrl("f"), ctrl("b"), "fe", "tw", ";", ",", "3j", "%"] if self.vi
                      else [ctrl("a"), ctrl("e"), ctrl("n"), ctrl("p"), meta("f"), meta("b"), meta("<"), meta(">"), meta("v"), ctrl("v"), meta("m"), meta("r"), meta("R"), "fe", ";", meta("{"), meta("}"), meta("3") + UP])
            return [rng.choice([*wanted, *ARROWS, UP, PAGE_UP, PAGE_DOWN, HOME, END]) for _ in range(rng.randint(1, most))]

        def copy():
            search = [rng.choice("/?") if self.vi else ctrl(rng.choice("sr"))]
            search = [search[0] + rng.choice(["one", "1", "t", "zz", "日"]) + "\r", rng.choice(["n", "N", "nn", ""])] if rng.random() < 0.4 else []
            start = rng.choice([" ", "V", " " + ctrl("v"), "v"] if self.vi else [ctrl("@"), ctrl("@") + "R", ctrl("@")])
            leave = rng.choice(["\r", "q", "\x1b", "D", "A"] if self.vi else [meta("w"), ctrl("w"), ctrl("k"), "q", "\x1b"])
            return [prefix + rng.choice(["[", "[", PAGE_UP]), *moves(), *search, *([start, *moves(4)] if rng.random() < 0.6 else []), leave, rng.choice([prefix + "]", ""])]

        def tree():
            return [prefix + rng.choice("sw="), *(rng.choice([*"jkxtT-+lhGgvOr", UP, DOWN, LEFT, RIGHT, "/one\r", ctrl("s") + "1\r", "\x1b"]) for _ in range(rng.randint(1, 4))), rng.choice(["\r", "q", "q"])]

        def mouse():
            row, column = rng.randint(1, 24), rng.randint(1, 80)
            drag = f"\x1b[<32;{column + rng.randint(-9, 9) + 9};{row}M" if rng.random() < 0.4 else ""
            return rng.choice([f"\x1b[<0;{column};{row}M{drag}\x1b[<0;{column + (9 if drag else 0)};{row}m", f"\x1b[<64;{column};{row}M" * 2, f"\x1b[<65;{column};{row}M"])
        return [(22, "type", lambda: self.typed(rng)), (8, "split", keys('"', "%")), (10, "panes", keys("o", ";", *ARROWS, "z", "{", "}", "!", "q", "m", "M", "x\x7f", "xn", "xy", "q1", ctrl("o"), meta("o"))),
                (7, "size", keys(*("\x1b[1;5" + c for c in "ABCD"), *("\x1b[1;3" + c for c in "ABCD"), " ", "E", *(meta(c) for c in "1234567"))),
                (9, "windows", keys("c", "c", "n", "p", "l", "0", "1", "2", "&n", "&y", "'1\r", ".5\r", "f" + "one\r", meta("n"))),
                (3, "name", lambda: prefix + rng.choice([",", "$"]) + rng.choice(["", "\x15", ctrl("w")]) + typed_line(rng, rng.choice(WORDS[:12])) + "\r"),
                (14, "command", lambda: prefix + ":" + typed_line(rng, rng.choice(self.COMMANDS)) + rng.choice(["\r"] * 9 + ["\x1b"])), (2, "before", lambda: prefix + ":" + rng.choice([UP * 2, "spl\t", "set -g mo\t", ctrl("r") + "s"]) + rng.choice(["\r", "\x03"])),
                (14, "copy", copy), (5, "tree", tree), (4, "paste", keys("]", "-", "#", "i", "r", prefix)), (2, "signal", lambda: "\x03"), (2, "any", lambda: prefix + chr(rng.choice([c for c in range(33, 127) if chr(c) not in "?tD~C<>"]))),
                (3 if "set -g mouse on" in session["files"]["conf"] else 0, "mouse", mouse)]


class Screen(Multiplexer):
    keypad = True
    # The pages about the license and the locked terminal have words of their own, and a shell has no name for some keys.
    never = re.compile("[\x01\x02]([,x]|[^\x00-\x7f].?)|\x1b[\x01-\x1a]")
    SETTINGS = ["caption always '%n %t'", "hardstatus alwayslastline '%w'", "hardstatus alwaysfirstline '%-w%{= bw}%n %t%{-}%+w'", "altscreen on", "defscrollback 20", "vbell on", "escape ^Bb", "defwrap off", "maxwin 3", "autonuke on", "shelltitle '$ |sh'"]
    COMMANDS = ["split", "split -v", "focus", "focus up", "remove", "only", "resize 5", "resize +2", "resize =", "select 1", "select .", "select -", "title 'a b'", "number 3", "screen", "screen -t new 4", "kill", "windows", "info", "other", "next",
                "caption always", "caption splitonly", "hardstatus off", "hardstatus alwayslastline", "stuff abc", "register a text", "paste a", "echo 'some text'", "nosuch", "wrap", "wrap off", "width 60", "height 10", "width -w 100", "scrollback 50", "clear",
                "reset", "fit", "monitor", "silence", "layout new", "layout next", "layout show", "redisplay", "copy", "displays ; ", "sleep 0", "writebuf w.txt", "readbuf u.txt", "hardcopy h.txt", "markkeys h=^B", "setenv A b", "screen cat", "bind x screen", "select", "log", "encoding utf8"]

    def session(self, rng):
        settings = rng.sample(self.SETTINGS, rng.choice([0, 1, 2, 3]))
        conf = ["startup_message off", "defflow off", "msgminwait 0", "msgwait 900", "maptimeout 30", *settings]
        session = {"command": ["/bin/sh", "-c", "mkdir -m 700 s; exec screen -c conf -S main"], "size": rng.choice(self.sizes), "env": {"SCREENDIR": "/t/s", "SYSSCREENRC": "/t/none", "SCREENRC": "/t/conf"},
                   "files": {"conf": "\n".join(conf) + "\n", "t.txt": text(rng), "u.txt": "one\ntwo words\n\tthree\n"}}
        self.prefix = ctrl("b") if "escape ^Bb" in settings else ctrl("a")
        return self.both(rng, session, ["/k/bin/screen", "-x", "main"], ["\x1b", "\x03", self.prefix + ":quit\r"])

    def goals(self, rng, session):
        prefix = self.prefix

        def keys(*choices):
            return lambda: prefix + rng.choice(choices)

        def moves(most=5):
            return [rng.choice([*"hjkl0$^wbeWGgHMLfF|+-", *ARROWS, UP, ctrl("u"), ctrl("d"), ctrl("f"), ctrl("b"), ctrl("e"), ctrl("y"), "5k", "3w", "10|", "fe", "tw", ";", ",", "50%", "ma", "'a"]) for _ in range(rng.randint(1, most))]

        def copy():
            search = [rng.choice(["/", "?", ctrl("s"), ctrl("r")]) + rng.choice(["one", "1", "t", "zz"]) + "\r", rng.choice(["n", "N", "nn", ""])] if rng.random() < 0.4 else []
            mark = [rng.choice([" ", "\r", "Y", "W", "y", "J ", "c", "C"]), *moves(4), rng.choice([" ", "\r", "a ", ">", "\x1b"])] if rng.random() < 0.7 else []
            return [prefix + rng.choice(["[", "[", "\x1b"]), *moves(), *search, *mark, "\x1b", rng.choice([prefix + "]", ""])]
        return [(24, "type", lambda: self.typed(rng)), (10, "windows", keys("c", "c", "n", "p", " ", "\x7f", "0", "1", "2", prefix, "N", "w", "kn", "ky", "'1\r", "'zz\r", "K\x1b")),
                (8, "regions", keys("S", "|", "\t", "\t", "X", "Q", "F")), (4, "name", lambda: prefix + "A" + rng.choice(["", ctrl("u"), "\x7f" * 3]) + rng.choice(WORDS[:12]) + "\r"),
                (16, "command", lambda: prefix + ":" + typed_line(rng, rng.choice(self.COMMANDS), 0.2) + rng.choice(["\r"] * 9 + ["\x1b"])), (14, "copy", copy), (3, "paste", keys("]", "a", "s", "q")),
                (4, "list", lambda: [prefix + '"', *(rng.choice(["j", "k", UP, DOWN, "1", "/o\r", "g", "G", ","]) for _ in range(rng.randint(0, 3))), rng.choice(["\r", "\x1b"])]),
                (6, "tell", keys("i", "l", "r", "r", "C", "Z", "M", "_", "h", "H", "m", "*")), (2, "signal", lambda: "\x03")]


PROGRAMS = {"bash": Bash(), "vi": Vi(), "less": Less(), "more": More(), "nano": Nano(), "tmux": Tmux(), "screen": Screen()}
