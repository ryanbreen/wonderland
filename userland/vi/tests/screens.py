#!/usr/bin/env python3
"""Compare vi's screens with Vim's: folded lines, windows, status lines, and completion.

Each case opens a file, gives some keys, and looks at the screen after each step. The test
`screens_match_vim` in src/tests.rs does the same here and wants the same screens.

    python3 screens.py > screens.tsv        record the table again

This runs in the reference image (tools/bcapture/README.md). A line that starts with "="
begins a case: the file, options, and the steps. Then come the rows of the screen after the
last step, without the last one, which has the messages, and a line with "@" and the row
and the column of the cursor. The lines that start with "file" have the texts.
"""

import json
import os
import subprocess
import tempfile

LINES, COLUMNS = 16, 44
RUNNER = r"""
set nomore undoreload=0 noswapfile viminfo= encoding=utf-8 shortmess=aoOtTIF nohlsearch
let s:out = []
let s:cases = json_decode(join(readfile('cases.json'), ''))
let s:next = 0
function Look()
  redraw
  let place = screenpos(win_getid(), line('.'), col('.'))
  let rows = []
  for row in range(1, &lines - 1)
    call add(rows, join(map(range(1, &columns), 'screenstring(row, v:val)'), ''))
  endfor
  let g:seen = rows + [place.row . ',' . place.curscol]
  return ''
endfunction
inoremap <expr> <F5> Look()
while s:next < len(s:cases)
  while s:next < len(s:cases)
    let s:case = s:cases[s:next]
    let s:next += 1
    silent tabonly!
    silent only!
    silent %bwipeout!
    set wrap nolinebreak showbreak= nolist listchars=eol:$ so=0 siso=0 nonumber norelativenumber
    set complete& completeopt& pumheight=0 pumwidth=15 noignorecase
    set scrolljump=1 signcolumn=auto display= laststatus=1 tabpagemax=10 ruler noequalalways equalalways nosplitbelow nosplitright nohidden
    clearjumps
    execute 'silent edit' s:case[0]
    if s:case[1] !=# ''
      execute 'set' s:case[1]
    endif
    redraw!
    for s:step in s:case[2]
      let s:keys = substitute(s:step, "\x7f", "\<BS>", 'g')
      silent! call feedkeys(substitute(s:keys, '<F5>', "\<F5>", ''), 'tx')
      redraw!
    endfor
    if s:step !~# '<F5>$'
      call Look()
    endif
    call add(s:out, g:seen)
  endwhile
endwhile
call writefile([json_encode(s:out)], 'results.json')
quitall!
"""
LONG = "The quick brown fox jumps over the lazy dog, and then it sleeps in the sun until noon."
FILES = {
    "f": "".join(f"f{n} text\n" for n in range(1, 61)),
    "g": "".join(f"g{n} other text\n" for n in range(1, 31)),
    "h": "one\ntwo\n",
    "long": f"short\n{LONG}\n\n\tafter a tab {LONG}\nx\n{LONG * 9}\nlast\n",
    "wide": "a\u4e16\u754c" + "\u4e16" * 40 + "\ne\u0301" * 3 + "x" * 41 + "\u754c\u754c\nend\n",
    "prose": "".join(f"p{n}" + " some words" * (n * 7 % 16) + "\n" for n in range(1, 40)),
    "a name that is long.txt": "x\n",
    "words": "alpha beta alphabet\nalphonse gamma\nal\nbeta alpine\nallow alpha\n",
    "more": "alps aloe\nalarm alpha\nAlto\n",
    "code.c": '#include "code.h"\nint count;\nco\n',
    "code.h": "#ifndef CODE_H\nint compute(int column);\n#endif\n",
}
# Ctrl-N, Ctrl-P, and Ctrl-X.
N, P, X = "\x0e", "\x10", "\x18"
CASES = [
    # Folded lines.
    *[("long", options, steps) for options in ["", "lbr", "nowrap", "sbr=>>", "nu", "list"]
      for steps in [["jgj"], ["j$"], ["jg$"], ["3jw2gj"], ["5j"]]],
    ("long", "lbr sbr=+++ nu", ["5jg$"]),
    ("long", "so=3", ["5j"]),
    ("long", "display=lastline", ["gg"]),
    ("long", "display=truncate", ["gg"]),
    ("long", "", ["6G", "100l", "\x05\x05"]),
    ("long", "", ["6G$"]),
    ("long", "", ["6G$", "gk", "g0"]),
    ("wide", "", ["$"]),
    ("wide", "", ["4G$"]),
    ("wide", "nowrap", ["40l"]),
    # Files past the most tab pages.
    *[("f", f"hid tpm={most}", steps) for most in [1, 2] for steps in [
        [":tab dr g h\r"], [":tab dr f g h\r"], [":n f g h\r", ":tab al\r"],
        [":e g\r", ":e h\r", ":tab ba\r"]]],
    ("f", "hid", [":n f g h\r", ":bw g\r", ":al\r"]),
    ("f", "hid", [":n f g h\r", ":bw g\r", ":al 1\r", ":ls\r"]),
    # Patterns and changed names.
    ("f", "ls=2", [":e co*.h\r"]),
    ("f", "ls=2", [":e code.c\r", ":sp %:r.h\r"]),
    ("f", "ls=2", [":e code.c\r", ":e f\r", ":sp #\r", ":sp #<.h\r"]),
    ("f", "ls=2", [":args code.*\r", ":n\r"]),
    ("f", "ls=2", [":n wor* [gh]\r", ":la\r", ":N\r"]),
    # Windows and their status lines.
    ("f", "", [":sp\r"]),
    ("f", "", [":vs\r"]),
    ("words", "", ["3G", ":sp\r"]),
    ("f", "", [":sp g\r", "5j", "dd"]),
    ("f", "", [":vs g\r", "12G", "\x17l"]),
    ("f", "", [":new\r", "iabc\x1b"]),
    ("f", "", [":vnew\r", ":q\r"]),
    ("f", "sb spr", [":sp g\r", ":vs h\r"]),
    ("f", "so=3", ["30G", ":sp\r", "\x17j"]),
    ("f", "so=3", ["30G", ":sp\r", ":sp\r", "\x17j"]),
    ("f", "noea", ["30G", ":sp\r", ":sp\r", "\x17c"]),
    ("f", "", ["10G", ":sp\r", "5\x17+", "\x17p"]),
    ("f", "", ["10G", ":sp\r", ":res 3\r"]),
    ("f", "", [":sp\r", ":vs\r", "\x17_", "\x17|"]),
    ("f", "", [":sp\r", ":vs\r", "10\x17<", "\x17="]),
    ("f", "", [":vs g\r", ":sp h\r", "\x17l", "\x17K"]),
    ("f", "", [":vs g\r", ":sp h\r", "\x17J"]),
    ("f", "", [":vs g\r", ":sp h\r", "\x17H"]),
    ("f", "", [":sp g\r", ":sp h\r", "\x17r", "\x17x"]),
    ("f", "", [":sp g\r", ":sp h\r", "\x17b", "\x17k", "\x17q"]),
    ("f", "", [":sp g\r", ":sp h\r", "\x17o"]),
    ("f", "", [":sp g\r", "dd", ":sp h\r", ":only\r"]),
    ("f", "", [":sp g\r", ":sp h\r", ":bd g\r"]),
    ("f", "ls=2", [":set ro\r"]),
    ("f", "ls=0", [":sp h\r"]),
    ("f", "noru", [":vs a\\ name\\ that\\ is\\ long.txt\r"]),
    ("f", "", [":vs a\\ name\\ that\\ is\\ long.txt\r"]),
    ("f", "", [":12vs g\r", "9G"]),
    ("f", "", [":5vs g\r"]),
    ("f", "", [":bo sp g\r", ":to vs h\r"]),
    ("f", "", [":vert sb f\r", ":e g\r"]),
    ("f", "", [":sp\r", "5Gdd", "\x17j", "G"]),
    ("f", "so=5", [":sp\r", "G", "dd"]),
    ("f", "so=5", ["Gzt"]),
    *[("f", f"sj={least} so={around}", [keys]) for least, around in [(6, 0), (6, 2), (-50, 0)]
      for keys in ["14jj", "19j", "22j", "40Gztk", "40Gzt4k"]],
    ("f", "scl=yes nu", ["3j", ":sp g\r", ":setl scl=no\r"]),
    ("f", "", ["20G", ":sp\r", "ggOnew\x1b"]),
    ("f", "", [":vs\r", ":windo set nu\r"]),
    ("f", "", [":vs\r", ":set nowrap\r", "3zl", "\x17l"]),
    ("f", "", [":sp g\r", "9GmA", "\x17j", "'A"]),
    ("f", "", [":e g\r", "9G", "\x17^", "\x17\x17"]),
    ("f", "", ["\x17s", "\x17v", "\x17n", "\x17c", "\x17t"]),
    ("f", "", [":sp g\r", ":hide\r", ":sb g\r"]),
    ("f", "ls=2", [":sp co\t\t\r", ":bel vs a\\ n\t\r"]),
    # Tab pages.
    ("f", "", [":tabe g\r", "9G", "dd", ":sp h\r", "gt", ":tab sp\r", "gT"]),
    ("f", "", [":tabe g\r", ":tabe h\r", ":tabe a\\ name\\ that\\ is\\ long.txt\r", ":tabm 1\r", "g\t"]),
    ("f", "", [":sp g\r", "9G", "\x17T", ":vs h\r", "gt", "20G", "gT", "\x17l"]),
    ("f", "", ["20Gzz", ":tabe g\r", ":bd\r"]),
    ("f", "", [":tabe g\r", ":vs h\r", ":0tabe words\r", ":tabdo windo set nu\r", ":2tabc\r", ":tabs\r"]),
    ("long", "", [":vs\r", "j$"]),
    ("prose", "so=5", ["12G", ":vs\r"]),
    ("prose", "so=5", ["12G", ":vs\r", "\x17c"]),
    ("prose", "", ["12G5l", ":sp prose\r", "\x17j"]),
    ("prose", "", ["12G5l", ":sp g\r"]),
    # Pages and half pages over folded lines.
    *[("prose", options, steps) for options in ["", "so=5"]
      for steps in [["\x06"], ["\x06", "\x06"], ["\x06", "\x06", "\x06"], ["30G", "\x02"],
                    ["30G", "\x02", "\x02"], ["\x04"], ["\x04", "\x04"], ["9G", "\x04", "\x04"],
                    ["30G", "\x15"], ["30G", "\x15", "\x15"], ["30Gzt", "\x15"]]],
    # Completion. Its list is on the screen until insert mode ends, so <F5> looks before that.
    *[("words", options, [steps + "<F5>"]) for options, steps in [
        ("", f"3GA{N}"), ("", f"3GA{N}{N}"), ("", f"3GA{P}"), ("", f"3GA{N}{P}"),
        ("", f"3GA{N}\x7f\x7f"), ("", f"3GA{N}{N}{N}\x7f\x7fh"), ("", f"3GA{N}\x05"),
        ("", f"Gohi {N}"), ("", f"3GAlo{N}"), ("", f"2G0ial{N}"), ("", f"1GRal{P}"),
        ("", f"3GA{X}{N}{X}{N}"), ("", f"Goal{X}\x0c"), ("", f"3GA{X}\x0c{X}\x0c"),
        ("", f"Go./cod{X}\x06"), ("", f"Goco{X}\x06{N}"),
        ("cot=menuone,noselect", f"3GAlo{N}"), ("cot=longest,menu", f"1GOalph{N}"),
        ("cot=menu,noinsert", f"3GA{N}{N}"), ("cot=", f"3GA{N}"), ("ph=3", f"3GA{N}{N}{N}"),
        ("ph=3", f"3GA{P}"), ("pw=30", f"3GA{N}"), ("ic", f"3GA{N}"), ("nu", f"3GA{N}{N}")]],
    ("words", "", [":bad more\r", f"3GA{N}<F5>"]),
    ("words", "", [":bad more\r", f"3GA{P}{P}<F5>"]),
    # Vim's status lines show the column before the match there.
    ("words", "cpt=w noru", [":sp more\r", f"\x17j3GA{N}<F5>"]),
    ("words", "noru", [":vs\r", f"\x17l3GA{N}<F5>"]),
    ("long", "", [f"2GAsle{N}<F5>"]),
    ("long", "", [f"GoThe quick brown fox jumps over the jum{N}<F5>"]),
    ("f", "", [f"6GA {X}{P}<F5>"]),
    ("f", "", [f"60GAf{N}<F5>"]),
    ("code.c", "", [f"GA{N}<F5>"]),
    # This one is last: the window keeps its size.
    ("f", "", ["20G", "z4\r", "\x04"]),
]


def quote(text):
    """Quote as in keys.tsv, control characters as \\x and two digits."""
    names = {"\\": "\\\\", "\n": "\\n", "\r": "\\r", "\t": "\\t", "\x1b": "\\e"}
    return "".join(names.get(c, f"\\x{ord(c):02x}" if c < " " or c == "\x7f" else c)
                   for c in text)


def main():
    with tempfile.TemporaryDirectory() as folder:
        os.chdir(folder)
        for name, text in FILES.items():
            with open(name, "w", encoding="utf-8") as file:
                file.write(text)
        with open("cases.json", "w", encoding="utf-8") as file:
            json.dump(CASES, file)
        with open("screens.vim", "w", encoding="utf-8") as file:
            file.write(RUNNER)
        size = f"set lines={LINES} columns={COLUMNS}"
        options = ["--not-a-term", "-N", "-u", "NONE", "-i", "NONE", "--cmd", size]
        environment = os.environ | {"LC_ALL": "C.UTF-8"}
        subprocess.run(["vim", *options, "-S", "screens.vim"], env=environment, check=False,
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, timeout=60)
        with open("results.json", encoding="utf-8") as file:
            results = json.load(file)
    for name, text in FILES.items():
        print("file", name, quote(text), sep="\t")
    for (name, options, steps), rows in zip(CASES, results, strict=True):
        steps = [quote(step.removesuffix("<F5>")) for step in steps]
        print(f"= {name}", options, *steps, sep="\t")
        for row in rows[:-1]:
            print(f"|{row.rstrip()}")
        print(f"@{rows[-1]}")


main()
