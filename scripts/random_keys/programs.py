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

    def plain(self, screen):
        return screen

    def content(self, name, content):
        return content

    def goals(self, rng, session):
        """(weight, name, function) of each goal. The function gives the keys, or (keys, rest)."""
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
                out.append(["any", rng.choice([chr(rng.randint(1, 126)), rng.choice(ARROWS), meta(chr(rng.randint(33, 126)))]), self.rest])
            else:
                _, name, keys = rng.choices(goals, weights)[0]
                keys = keys()
                out.append([name, *(keys if isinstance(keys, tuple) else (keys, self.rest if keys.endswith("\x1b") else 0))])
        return out

    #: How long two screens may differ while a session is made shorter.
    patience = 120
    #: How long a program waits after an Escape for the rest of a key, in milliseconds, and a little more.
    rest = 0


class Bash(Program):
    rest = 30
    ignored = re.compile(r"^h/\.inputrc$")
    FILES = ["alpha.txt", "album", "two words.txt", "beta/one", "beta/two.c", "naïve.txt", "日本.txt", "it's", "-dash", ".hidden", "a$b"]
    COMMANDS = ["echo {}", "echo {} {}", "ls", "cat alpha.txt", "printf '%s\\n' {}", "true", "false; echo $?", "echo \"{}\"", "cd beta", "cd ..", "x={}",
                "echo $x", "for i in 1 2; do echo $i; done", "echo {{a,b}}{}", "pwd", "echo '{}' | wc -c", "history 3", "! true", "echo !!",
                "echo !$", "echo !ec", "^a^b", "[ -f album ] && echo yes", "echo $((1+2))", ": {} {} {} {} {} {} {} {} {} {} {} {}", "fc -l -2",
                "if true; then", "echo one", "fi", "cat <<E", "E", "echo \\", "f() {{ echo in; }}", "f", "ls -d */", "echo {} # {}", "set -o emacs", "set -o vi"]
    SETTINGS = ["set show-all-if-ambiguous on", "set completion-ignore-case on", "set colored-stats on", "set visible-stats on", "set mark-directories off",
                "set menu-complete-display-prefix on", "set completion-query-items 5", "set page-completions off", "set enable-bracketed-paste off",
                "set horizontal-scroll-mode on", "set revert-all-at-newline on", "set mark-modified-lines on", "set history-preserve-point on",
                "set show-all-if-unmodified on", "set skip-completed-text on", "set show-mode-in-prompt on", "set match-hidden-files off",
                "set print-completions-horizontally on", "set completion-prefix-display-length 3", "set colored-completion-prefix on",
                "set echo-control-characters off", "set completion-map-case on", "set blink-matching-paren on", "set enable-active-region off",
                "TAB: menu-complete", '"\\e[A": history-search-backward', '"\\e[B": history-search-forward', '"\\C-g": "echo macro"',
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
        session["steps"] = self.steps(rng, {"vi": vi}, rng.randint(8, 60)) + [["leave", "\x03", 0], ["leave", "\x03", 0], ["leave", "exit\r", 0]]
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
            keys = ctrl("r") + word + ctrl("r") * rng.randint(0, 2) + rng.choice(["", "", "\x7f", ctrl("s"), ctrl("w"), "x"])
            return keys + rng.choice(["\r", ctrl("g"), ctrl("a"), RIGHT, meta("f"), ctrl("j"), ctrl("c")])

        def complete():
            return rng.choice(["echo al", "ls ", "cat b", "cat two", "echo na", "ls beta/", "ech", "cat 日", "echo $HO", "cat it", "cat ./-", "echo \"two", "ls .h", "cat zz", "tru", "cd be", "echo 'al", "echo ~/", "cat a"]) \
                + rng.choice(["\t", "\t\t", "\t\t\t", meta("?"), meta("*"), meta("/"), "\tx", ctrl("x") + "/", meta("$"), meta("!"), meta("~")])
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
            (2, "paste", lambda: "\x1b[200~" + rng.choice(["pasted", "two\nlines", "tab\there", "日本", "echo a\n"]) + "\x1b[201~"),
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
            (2, "macro", one([ctrl("x") + "(ab" + ctrl("b") + ctrl("x") + ")" + ctrl("x") + "e", ctrl("x") + "e"])),
            (1, "expand", one([meta("\x05"), meta("^"), meta("#"), meta("&"), ctrl("x") + "*", ctrl("x") + "g", meta("g")])),
            (1, "ends of history", one([meta("<"), meta(">"), meta("p") + "e\r", meta("n") + "a\r", ctrl("o")])),
            (1, "overwrite", lambda: INSERT + "ov" + rng.choice(["", INSERT])),
            (0.5, "stop", one([ctrl("s") + "a\r", ctrl("g"), ctrl("x") + ctrl("g"), ctrl("x") + "!", ctrl("x") + "$", meta("\t"), ctrl("x") + ctrl("v")]))]
        motions = ["h", "l", "w", "b", "e", "0", "$", "^", "W", "B", "E", "fa", "Fe", "to", "Tx", ";", ",", "%", "|", "5|", "2w", "3h", " "]
        vi = [
            (14, "command mode", lambda: "\x1b"),
            (12, "go", times(motions, 3)),
            (4, "insert", one(["i", "a", "I", "A"])),
            (6, "delete", lambda: rng.choice(["d", "c", "y"]) + rng.choice([*motions, "d", "c", "y"])),
            (5, "small change", one(["x", "X", "D", "C", "S", "s", "Y", "rz", "r ", "~", "3~", "2x", "3rq", "R", "#", "r日"])),
            (4, "put", one(["p", "P", "2p", "yyp"])),
            (4, "undo", times(["u", "U"])),
            (4, "again", one([".", "3.", "."])),
            (4, "history", times(["k", "j", "-", "+", "G", "1G", "2G"])),
            (3, "search", lambda: rng.choice("/?") + rng.choice(["ec", "a", "zz", "^echo", ""]) + "\r" + rng.choice(["", "n", "N", "nn"])),
            (2, "complete", one(["=", "\\", "*"])),
            (1, "word", one(["_", "2_", "ma", "`a", "@a", "&"]))]
        return common + (vi if session["vi"] else emacs)


PROGRAMS = {"bash": Bash()}
