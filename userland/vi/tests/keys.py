#!/usr/bin/env python3
"""Compare vi's commands with Vim's, many at a time.

Each case opens a text, puts the cursor at a place, types keys, and saves the file.
What Vim left is recorded: the file, the cursor, and the unnamed register. The test
`keys_match_vim` in src/tests.rs types the same keys here and wants the same result.

    python3 keys.py CONTAINER           record keys.tsv again
    python3 keys.py CONTAINER --all F   write every combination, about half a million, to F

CONTAINER is a running container of the reference image (tools/bcapture/README.md).
Point VI_KEYS at F to replay all of them:

    VI_KEYS=F cargo test -p vi keys_match_vim -- --nocapture

typed.tsv has cases with texts of their own: a text ("@" and a name is one of TEXTS), keys, and
options, all at the first character. keys.tsv has these, and each other command once, at a place that changes from one to the next. LEFT_OUT names
the few that differ, and why. A line that starts with "=" names a text; the others have
the name of a text, a line and a column, options, keys, and what they left: the text ("="
if it is the same), the line and column of the cursor, and the unnamed register.
"""

import argparse
import ast
import concurrent.futures
import functools
import itertools
import json
import pathlib
import re
import subprocess

HERE = pathlib.Path(__file__).resolve().parent

# Runs in Vim. Keys are fed as if typed, so what follows a failed command is typed too.
RUNNER = r"""
set nomore undoreload=0 noswapfile viminfo= encoding=utf-8 lines=24 columns=80 shortmess=aoOtTIF
let s:out = []
function s:Answer(case)
  call writefile(s:texts[a:case.name], 'doc', 'b')
  set scroll=0 sw=8 ts=8 noai noic noscs ws tw=0 noet sts=0 nosta nosi nosr nogd nojs so=0
  set nf=bin,octal,hex
  set sol mps& ww& notop cot& cpt&
  set nocindent cinkeys& cinoptions= cinwords& equalprg= nodigraph nopaste
  mapclear | mapclear! | abclear | delmarks! | clearjumps
  silent edit! doc
  " The case before must not leave a selection for this one to repeat.
  keepjumps normal! vy
  for name in split('"0123456789abxz-', '\zs')
    call setreg(name, [], 'v')
  endfor
  let @/ = ''
  call setcharsearch({'char': ''})
  if a:case.set !=# ''
    execute 'set' a:case.set
  endif
  delmarks!
  call cursor(a:case.row, a:case.col)
  call feedkeys(a:case.keys, 'tx')
  if col('.') > 1 && col('.') >= col('$')
    normal! $
  endif
  let pos = getpos('.')
  let reg = getreg('"', 1, 1)
  let type = getregtype('"')
  silent write! after
  call add(s:out, [readfile('after', 'b'), pos[1], pos[2], type[0:0], reg])
endfunction
" An error ends the loop it happens in, so the loop is taken up again after it.
let s:input = json_decode(join(readfile('cases.json'), ''))
let s:texts = s:input.texts
let s:cases = s:input.cases
let s:next = 0
while s:next < len(s:cases)
  while s:next < len(s:cases)
    let s:next += 1
    call s:Answer(s:cases[s:next - 1])
  endwhile
endwhile
call writefile([json_encode(s:out)], 'results.json')
quitall!
"""

TEXTS = {
    "words": "one two  three\n  foo.bar(baz, qux)  \nlast one\n",
    "prose": "One.  Two is here.\nThree? Four!\n\n\nFive\n  Six.\n\nEnd",
    "code": "int f(a)\n{\n\tif (x) {\n\t\ty[0];\n\t}\n}\n\nint g()\n{\n}\n",
    "short": "a\nb\nc\nd\n",
    "blank": "\n\n   \nx\n\n",
    "accents": "h\u00e9 \u00fcb\u00e9r\n\u00e9\nz\u4e16\u754c\n",
}
PLAIN = list(TEXTS)
TEXTS |= {
    "quotes": "say \"one \\\"two\" and 'three' `four`\n\"\" x\n  ' ' 'y'\n",
    "nest": "f(a, (b), [c]) <d>\n{\n\tx;\n\t{ y }\n}\n()\n(\n a\n)\n",
    "tags": "<a><b c='d'>x y</b>\n<i/>z</a>\n<p>\nq\n</p>\n",
    "table": "ab\tcd\nx\nabcdefgh\n\n  ijk lm\n",
    "numbers": "a 9 b -07 0x0f 0b11 c\n99 x-1\nx\n",
}
# Longer than the screen's 23 rows.
PAGES = {
    "pages": "".join(f"{'  ' * (n % 3)}line {n}\n" for n in range(1, 81)),
    "half": "".join(f"{' ' * (n % 4)}row {n}\n" for n in range(1, 31)),
}
SHORT = list(TEXTS)
TEXTS |= PAGES
COUNTS = ["", "2", "3", "9"]
MOTIONS = [
    *"hl jk0^$wWbBeE(){}%GHLM_+-|nN;,", "\r", "\x0e", "\x10", "\x08",
    "[[", "]]", "gg", "fe", "Fe", "te", "Te", "/e\r", "?o\r", "'a", "`a", "''", "``",
    "ge", "gE", "g_", "[]", "][", "[{", "]}", "[(", "])", "go", "*", "#", "gj", "gk", "g0",
    "g^", "g$", "gm",
]
OPERATORS = ["", "d", "y", "c", "<", ">", "!", "gu", "gU", "g~"]


def places(name):
    """The start, the second character, the middle, the end, and the start of the text
    of each line."""
    for row, line in enumerate(TEXTS[name].removesuffix("\n").split("\n"), 1):
        last = max(len(line) - 1, 0)
        indent = min(len(line) - len(line.lstrip()), last)
        for at in sorted({0, min(1, last), last // 2, max(last - 1, 0), last, indent}):
            yield row, len(line[:at].encode()) + 1


def case(name, row, col, keys, options=""):
    return {"name": name, "row": row, "col": col, "set": options, "keys": keys}


def operate(operator, motion, before, after):
    """The keys for an operator with a motion, and what makes the result visible."""
    # A repeated search and a mark need something to repeat and to go to.
    setup = {";": "fe", ",": "te", "n": "/e\r", "N": "/o\r", "'a": "ma", "`a": "ma"}
    first = setup.get(motion, "")
    if first == "ma":
        first = "mawj"
    keys = f"{first}{before}{operator}{after}{motion}"
    if operator == "c":
        keys += "X\x1b"
    if operator == "!":
        keys += "tr a-z A-Z\r"
    return keys


def everything():
    for text in PLAIN:
        for row, col in places(text):
            for operator, motion in itertools.product(OPERATORS, MOTIONS):
                if operator in ("d", "c", "y"):
                    counts = [("", ""), ("2", ""), ("", "3"), ("2", "2"), ("", "9")]
                elif operator:
                    counts = [("", ""), ("", "2")]
                else:
                    counts = [(count, "") for count in COUNTS]
                for before, after in counts:
                    yield case(text, row, col, operate(operator, motion, before, after))
            for count in COUNTS:
                for keys in [
                    "dd", "yy", "ccX\x1b", "D", "CX\x1b", "Y", "SX\x1b", "x", "X", "sX\x1b",
                    "J", "~", "p", "P", "rZ", "r\r", "iZ\x1b", "aZ\x1b", "IZ\x1b", "AZ\x1b",
                    "oZ\x1b", "OZ\x1b", ">>", "<<", "RZW\x1b", "gJ", "guu", "gUU", "g~~",
                ]:
                    yield case(text, row, col, count + keys)
                for keys in ["ylp", "ylP", "yyp", "yyP", "ywP", "yjp", "yjP", "y$p", "dwP"]:
                    yield case(text, row, col, keys[:-1] + count + keys[-1])
            for first in ["x", "dw", "dd", "dj", "cwN\x1b", "AN\x1b", "oN\x1b", ">>", "~", "J",
                          "rN", "d2w", "ylp", "RNM\x1b", "dfe", "D", "iN\x1b", "2x"]:
                for again in [".", "2.", "j.", "w.", "u", "..u", ".u.", "jU"]:
                    yield case(text, row, col, first + again)


OBJECTS = [a + k for k in "wWsp([{<t\"'`" for a in "ia"]
SELECTIONS = ["", "l", "j", "w", "e", "$", "b", "k", "}", "iw", "ap", "2j", "jl", "j$", "lj", "jh",
              "jlo", "jlO", "2l", "2jl"]
SELECTED = ["d", "y", "cX\x1b", "x", "X", "D", "Y", "CX\x1b", "SX\x1b", "sX\x1b", "RX\x1b", "~", "u",
            "U", "J", "gJ", ">", "<", "2>", "rZ", "p", "P", "IZ\x1b", "AZ\x1b", "!tr a-z A-Z\r", "gU",
            "g?", "\"ay", "dp", "dP", "yP", "yp", "d.", ">.", "rZj.", "IZ\x1bj.", "AZ\x1bj.",
            "cX\x1bj.", "\x1bgvd", "yjgvd", "~u", "du", "ou", "\x1b`<iZ\x1b", "\x1b`>iZ\x1b",
            ":s/./Q/\r", ":d\r", "vd", "Vd", "\x16d"]
INPUT = [
    "iab\x08c", "a\x08\x08", "A\x17", "Aone two\x17\x17\x17X", "Aab\x15c", "I\x08", "ix\x15\x15",
    "oa\tb", "i\tx", "i\t\x08x", "A\t\x08\x08x", "Aa {\rb\r}", "Oif x\ry", "o#x", "A\r\r x",
    "i\r", "ix\r", "A\x14x", "A\x04x", "i\x14\x14\x04x", "Ax\r0\x04y", "o^\x04y\rz", "cczz", "Szz",
    "3Aab", "3ofoo", "3Ofoo", "2Rab", "Rabc\x08\x08x", "Rabcdefghijklmnopqrstu\x08\x08", "R\ra",
    "Aaaa bbb ccc ddd eee", "A longwords go past the margin here", "Ix yy zzz www", "2Aab cd ef ",
    "i\x16065", "i\x16u00e9", "i\x16x41b", "i\x16\x1b", "i\x16\r", "i\x16o101", "iQ\x1bAab\x01",
    "ifoo\x1bo\x01", "o\x05\x05\x05", "o\x19\x19", "ix\x0flY", "A\x0f0Z", "Ax\x0fddy", "A\x0fhQ",
    "yyi\x12\"", "yliX\x12\"Y", "yji\x12\x12\"", "gIx", "ix\x1bjgiY", "Aab\x1bj.", "oab\x1bj2.",
    "3iab\x1b.", "Rxy\x1bw.", "O\x1b", "o\x1b", "o \x1b", "S\x1b", "cc\x1bj.", "i\u00e9\x08\u00fc",
    "o\rx\r\ry", "a\tb\tc", "A   \rx", "A\t\t\x08y", "i    \x08x", "ox\x08\x08\x08z", "o}", "O}",
    "A{\r\r}", ">>", "<<", ">j", "yyP>>", "A{\x1bo}", "ofor x\x1bob",
]
INPUT_OPTIONS = ["", "ai", "ai si", "ai si sw=4 et", "ai et sw=4 sts=4", "sts=4", "sta sw=4",
                 "sta sw=4 et", "tw=12", "tw=12 ai", "et", "sw=3 sr", "sw=0 ts=4", "ai sw=4 ts=4"]
OTHERS = [
    # Registers.
    "\"aywj\"ap", "\"add\"ap", "\"addj\"Add\"ap", "ddjdd\"1P", "ddjdd\"2P", "dw\"-p", "yyjdd\"0p",
    "\"_ddp", "yl\"_xp", "d%\"1p", "d}\"1p", "d)\"1p", "ylj\"Ayy\"ap", "\"ayyj\"Ayl\"ap",
    "\"ayl\"Ayl\"ap", "dd.p", "3\"ayl\"ap", "\"a3yl\"ap", "ddjdd\"1pu.", "ddjddjdd\"1p..", "\"zyyj\"zP",
    "x\"-p", ":noh\r\":p", "Aqq\x1b\".p", "/o\r\"/p", "\"bx\"bp", "\"bdd\"1p", "dj\"1p", "\"add\"_dd\"\"p",
    # Undo and redo.
    "xu\x12", "ddu\x12", "oX\x1bu\x12", "djju", "xlxuu", "3xu", "ddpuu", "cwX\x1bu", "xjxkuuu",
    "xjxkuu\x12\x12", "Jju", "Ju\x12", "xxxU", "xxUu", "OX\x1bu", "3oX\x1bu", "yyjpu", "yyjPu",
    "yyjpu\x12", ">>ju", "~ju", "dwju", "AX\x1bju", "iX\x1bju\x12", "x2u", "xx2u", "xx2u2\x12", "2ddu",
    "jddu", "Gddu", "Gddu\x12", "GoX\x1bu", "ggdGu", "ggdGu\x12", "rXu", "RXY\x1bu", "Ddu",
    # Numbers.
    "\x01", "5\x01", "\x18", "10\x18", "w\x01.", "\x01.", "\x012.", "3\x18u",
    # Macros.
    "qaxjq@a", "qaAx\x1bjq2@a", "qaAx\x1bjq@a@@", "qaxq\"ap", "qalxq2@a", "qaxjqqAxkq@a", "qaxq9@a",
    ":s/o/0/\r@:", "\"ayyq", "qafoxqj@a", "qa~q@a.",
    # Command lines.
    ":s/o/X/n\r", ":s/O/x/i\r", ":s/O/x/I\r", ":%s/zzz/x/e\r", ":%s/o/0/g\r", ":s/o/0/|s/n/N/\r",
    ":1,2d\r", ":2\r", ":$\r", ":2\rx", ":g/o/d\r", ":g/o/s//0/\r", ":m$\r", ":m0\r", ":t.\r", ":>\r",
    ":j\r", ":2,3j\r", ":j!\r", ":k a\rj'ax", ":%s/o/0/\rj&", ":%s/o/0/g\r2G:s\r", "2:\x15d\r", "2:d\r",
    ":1\rj:&&\r", ":2d\ru", ":%d\ru", ":s/o/0/\ru", ":%s/o/0/\ru", ":1;+1d\r", ":.,$d\r", ":2,1d\r",
    ":pu\r", "yy:pu\r", "yy:2pu!\r", "yl:pu\r", ":2y\rp", ":2d a\r\"ap", ":y\rP", ":-d\r", ":+d\r",
    ":noh\rx", ":2;d\r", ":s/\\(.\\)\\(.\\)/\\2\\1/\r", ":s/.*/\\u&/\r", ":s/$/\\r/\r",
    ":v/o/d\r", ":undo\r", "x:undo\r", "x:undo\r:redo\r", ":%>\r", ":<\r",
    # Searches, finds, and marks.
    "/o\rx", "?o\rx", "/o\rnx", "/o\rNx", "?o\rnx", "?o\rNx", "2/o\rx", "/^\rx", "/$\rx", "/zz\rx",
    "/o\r//\rx", "/o\rgg//\rx", "f\u00e9x", "t\u00e9x", "f\u4e16x", "r\u00e9", "i\u00e9\x1bx", "fo;;x", "fo,x",
    "to;x", "to;;x", "Fo;x", "To;x", "To,x", "2fox", "fo2;x", "fo2,x", "mxjd`x", "mxjd'x", "mxG`xx",
    "mxG'xx", "mxG``x", "mxG''x", "Gd''", "Gd``", "/o\r``x", "xG`.x", "dfo.", "dtou", "cfoX\x1b.",
    "/\\cO\rx", "/O\\C\rx", "%x", "mxjy`xP", "dv`x", "/e/e\rx", "/o/+1\rx", "d/o/e\r", "mXjx`Xx",
    # Counts, shapes, and repeats of operators.
    "dvj", "dVw", "dvw", "dVl", "d\x16j", "yvjp", "cvjX\x1b", "dve", "dv$", "d\x16w", "gUvj", "d2vj",
    "2dd.", "d2d", "2d2d", "yyjp.", "cwab\x1bw.", "c2wab\x1bw3.", "dwu.", "xp", "xph.", "ddp", "ddkP",
    "yygpiX\x1b", "yygPiX\x1b", "ylgpiX\x1b", "ylgPiX\x1b", "yjgpiX\x1b", "g??", "g?g?", "g?w", "gUgU",
    "gugu", "g~g~", "gUiw", "\x16jlyP", "\x16jlyp", "\x16jly2P", "\x16jlyGp", "\x16jlyG$p", "\x16jldgvd",
    "gJ.", "J.", "3J.", ">>.", ">j.", ">2>", "2>>", ">>u", "1Gd2j", "dH", "dL", "dM", "c3lX\x1b.",
    "vjd.", "Vjd.", "vld.", "vlld.", "vj>.", "Vj>.", "vecX\x1bw.", "v$d", "v$y", "v$cX\x1b", "v$hd", "vG$d",
    "vggd", "vGd", "VGd", "Vggd", "vawd", "vawawd", "viwiwd", "vipd", "vapapd", "v2awd", "vaw\x1bx",
    "ylvp", "ylvlp", "yyvp", "yyvlp", "ylVp", "yyVp", "yyVjp", "yyVGp", "ylvGp", "yjvp", "ylvlpp", "ylvlPp",
    "\x16jlyvp", "\x16jlyVp", "ywv$p", "ywjv$p", "v\x1b", "v\x03x", "V\x1bx", "vjojx", "vjox",
]


# Commands that leave something else here, and the texts where they do. vi.1 names the ones
# that a person can meet.
LEFT_OUT = [
    # A text object that extends a selection can take a different amount.
    (r"v(l|[ia].)\d?[ia].d", r".*"),
    # So can one that starts in white space, on an empty line, or at the end of the text.
    (r"(>|gU|[dycv])[ia][wWs](X\x1b|d)?", r"(?!numbers|quotes|tags|short).*"),
    # With a count past the last word it does nothing, and Vim moves the cursor.
    (r"(>|gU|[dycv])2[ia][wWs](X\x1b|d)?", r".*"),
    # A motion that goes nowhere makes Vim change the case of a character, or of the line.
    (r"g[uU~]\d?([h0|*#(){}]|\x08|g[0^mo]|\^|``|''|\[.|\].|b|B|ge|gE)", r".*"),
    (r"mawjg[uU~]\d?['`]a", r".*"),
    # U takes back a change that left the line as it was, and moves the cursor there.
    (r"(~|x|2x|D|ylp|>>|dw|d2w)jU", r".*"),
    # What $ selected is as long on the next line as here, and Vim starts at its first column.
    (r"[vV\x16]j?\$.*\.", r".*"),
    # So is what a selection past the end of a line, or across a tab, took.
    (r"vlld\.|vjojx|\x16jldgvd", r".*"),
    # After O, the other corner of a block is remembered by its column.
    (r"(ylw)?\x162?jlO.*", r".*"),
    # Vim splits a character of more than one byte, and puts the text inside it.
    (r"[vV].*[AI]Z\x1b(j\.)?", r"accents"),
    # A block that ends inside a wide character or a tab.
    (r"\x16.*(rZ|AZ\x1b)(j\.)?", r"accents|table"),
    # A line of blanks between two empty lines counts as a paragraph, a word, and a sentence.
    (r".*([wWbBeE(){}]|\[.|\].|[ia].|\x08).*", r"blank"),
    # J clips its count at the last line, and a repeat has the clipped one.
    (r"\d?J\.", r".*"),
    # smartindent also indents a line that comes from a register.
    (r"y[yj]i\x12.*", r"code"),
    # Vim ends the screen at the cursor after z-, also when there is room below it.
    (r"20Gztllz[-b].*", r"half|pages"),
]


def selections():
    for name in ["words", "table", "accents"]:
        for row, col in places(name):
            for kind, motion, last in itertools.product("vV\x16", SELECTIONS, SELECTED):
                before = "ylw" if last in "pP" else ""
                yield case(name, row, col, before + kind + motion + last)


def rest():
    for text in SHORT:
        for row, col in places(text):
            for found, before in itertools.product(OBJECTS, ["", "2"]):
                for operator in ["d", "y", "c", "v", "gU", ">"]:
                    after = {"c": "X\x1b", "v": "d"}.get(operator, "")
                    yield case(text, row, col, operator + before + found + after)
                yield case(text, row, col, f"v{found}{before}{found}d")
                yield case(text, row, col, f"vl{before}{found}d")
            for keys in OTHERS:
                yield case(text, row, col, keys)
            for keys in ["/one\rx", "/One\rx", "*x", "#x", "/O\rx", "?E\rx"]:
                for options in ["", "ic", "ic scs", "nows"]:
                    yield case(text, row, col, keys, options)
    for name in ["words", "code", "table", "blank"]:
        for i, (row, col) in enumerate(places(name)):
            for keys, options in itertools.product(INPUT, INPUT_OPTIONS):
                if options == "" or i % 3 == 0:
                    yield case(name, row, col, keys + "\x1b", options)


SCROLLS = [*"\x06\x02\x04\x15\x05\x19HML", "z\r", "z.", "z-", "zt", "zz", "zb", "z+", "z^", "G"]


def screens():
    """What scrolls, and then where the screen starts, which H tells."""
    for name in [*PAGES, "words"]:
        for start in ["", "7Gll", "20Gll", "24G", "20Gztll", "24Gzbl", "50G", "50Gztl", "50Gzz",
                      "60Gzt", "77G", "G", "Gzt"]:
            for scroll in SCROLLS:
                for count in ["", "2", "5", "40", "90"]:
                    for look in ["", "H", "L"]:
                        yield case(name, 1, 1, start + count + scroll + look)
                for again in SCROLLS:
                    yield case(name, 1, 1, start + scroll + again)
                    yield case(name, 1, 1, start + scroll + again + "H")
        for operator, scroll in itertools.product("dy>", "HMLG"):
            for count in ["", "3"]:
                yield case(name, 1, 1, "24Gzz" + operator + count + scroll)


def typed():
    """The cases of typed.tsv."""
    names = {}
    for line in (HERE / "typed.tsv").read_text(encoding="utf-8").splitlines():
        text, keys, options, *_ = [*line.split("\t"), ""]
        keys = plain(keys)
        if not text.startswith("@"):
            name = names.setdefault(text, f"text {len(names) + 1}")
            TEXTS[name] = plain(text)
        yield case(text[1:] if text.startswith("@") else name, 1, 1, keys, options)


def plain(field):
    """What a field with escapes stands for."""
    return ast.literal_eval('"' + field.replace('"', '\\"') + '"')


def run(container, cases):
    """What Vim leaves for each case."""
    folder = subprocess.run(
        ["docker", "exec", container, "mktemp", "-d"], check=True, capture_output=True, text=True
    ).stdout.strip()

    def put(name, data):
        subprocess.run(
            ["docker", "exec", "-i", container, "sh", "-c", 'cat >"$1"', "put", f"{folder}/{name}"],
            input=data.encode(), check=True,
        )

    texts = {name: text.split("\n") for name, text in TEXTS.items()}
    put("cases.json", json.dumps({"texts": texts, "cases": cases}))
    put("run.vim", RUNNER)
    subprocess.run(
        ["docker", "exec", "-w", folder, "-e", "LC_ALL=C.UTF-8", container, "vim", "--not-a-term",
         "-T", "dumb", "-N", "-u", "/etc/vim/vimrc", "-n", "-S", "run.vim"],
        check=False, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL, timeout=500,
    )
    results = subprocess.run(
        ["docker", "exec", container, "cat", f"{folder}/results.json"],
        check=True, capture_output=True,
    ).stdout
    subprocess.run(["docker", "exec", container, "rm", "-r", folder], check=True)
    results = json.loads(results)
    if len(results) != len(cases):
        raise SystemExit(f"Vim answered {len(results)} of {len(cases)} cases")
    return results


def quote(text):
    """One field of the table: control characters and backslashes are escaped."""
    names = {"\\": "\\\\", "\n": "\\n", "\t": "\\t", "\r": "\\r", "\x1b": "\\e"}
    return "".join(
        names.get(c) or (f"\\x{ord(c):02x}" if ord(c) < 32 or c == "\x7f" else c) for c in text
    )


def table(cases, results):
    """The rows for some cases. A file without a last newline has one after it is saved."""
    for c, (lines, row, col, kind, register) in zip(cases, results, strict=True):
        before = TEXTS[c["name"]].removesuffix("\n") + "\n"
        after = "\n".join(lines)
        register = "\n".join(register) + ("\n" if kind == "V" else "")
        fields = [c["name"], str(c["row"]), str(c["col"]), c["set"], c["keys"],
                  "=" if after == before else after, str(row), str(col), register]
        yield "\t".join(quote(f) for f in fields) + "\n"


def left_out(c):
    return any(re.fullmatch(keys, c["keys"]) and re.fullmatch(names, c["name"])
               for keys, names in LEFT_OUT)


def chosen():
    """Each command of `--all` once, at a place that changes from one to the next, and of
    the many ways to select, to scroll, or to insert with options a part."""
    yield from typed()
    for group in GROUPS.values():
        if group is typed:
            continue
        step = {selections: 4, screens: 9}.get(group)
        commands = {}
        for c in group():
            if not left_out(c):
                commands.setdefault((c["set"], c["keys"]), []).append(c)
        for i, ((options, _), cases) in enumerate(commands.items()):
            if i % (step or (4 if options else 1)) == 0:
                yield cases[i * 7 % len(cases)]


GROUPS = {"typed": typed, "motions": everything, "selections": selections, "rest": rest, "screens": screens}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("container")
    parser.add_argument("--all", metavar="FILE")
    parser.add_argument("--group", action="append", choices=GROUPS)
    args = parser.parse_args()
    cases = [c for name in args.group or GROUPS for c in GROUPS[name]()] if args.all else list(chosen())
    parts = [cases[at : at + 2000] for at in range(0, len(cases), 2000)]
    with open(args.all or HERE / "keys.tsv", "w", encoding="utf-8", newline="\n") as out:
        out.writelines(f"=\t{name}\t{quote(text)}\n" for name, text in TEXTS.items())
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            for part, results in zip(parts, pool.map(functools.partial(run, args.container), parts)):
                out.writelines(table(part, results))


if __name__ == "__main__":
    main()
