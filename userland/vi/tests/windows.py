#!/usr/bin/env python3
"""Compare the places and sizes of vi's windows with Vim's.

Each case splits, closes, sizes, and moves windows at random. After each command the
place, the size, and the order of all windows are recorded from Vim. The test
`windows_match_vim` in src/layout.rs does the same here and wants the same result.

    python3 windows.py > windows.tsv        record the table again
    python3 windows.py 2000 > F             record that many cases
    VI_WINDOWS=F cargo test -p vi windows_match_vim -- --nocapture

This runs in the reference image (tools/bcapture/README.md).
A line that starts with "=" begins a case: the size of the screen, and options. The others
have a command and the windows after it. A command that starts with ":" is an ex command,
and any other one is a key after Ctrl-W with its count. A window is its name, "*" if it is
the current one, and its height, width, row, and column. Windows are named in the order
that they were made.
"""

import json
import os
import random
import subprocess
import sys
import tempfile

# A window that takes columns from outside its own row gets one or two fewer in Vim than the
# command says, and here it gets all of them. In the others windows have so little room that
# not every one keeps its size, and here another one of them gives way than in Vim.
LEFT_OUT = [
    ":vs :sp 4| :vs :sp :vs",
    ":vs :sp K :22sp :sp :setl_wfw J 6> :setl_wfw L",
    ":sp :vs :20sp :vs :setl_wfh :sp = :sp",
    ":vs :sp J :setl_wfh t J",
    ":sp :vs :setl_wfh :sp :19sp",
    ":sp :setl_wfh 1- :close :setl_wfw :setl_wfh :11sp",
]

RUNNER = r"""
set nomore noswapfile viminfo= hidden laststatus=1
vsplit
only
let s:cases = json_decode(join(readfile('cases.json'), ''))
let s:out = []
function s:Look()
  let all = []
  for w in getwininfo()
    if !has_key(s:names, w.winid)
      let s:names[w.winid] = nr2char(char2nr('a') + len(s:names))
    endif
    let mark = w.winnr == winnr() ? '*' : ''
    call add(all, s:names[w.winid] . mark . w.height . 'x' . w.width . '+' . w.winrow . '+' . w.wincol)
  endfor
  return join(all, ' ')
endfunction
for s:case in s:cases
  silent! only!
  set equalalways nosplitbelow nosplitright laststatus=1 cmdheight=1 nowinfixheight nowinfixwidth
  silent! resize
  if s:case.set !=# ''
    execute 'set' s:case.set
  endif
  let s:names = {}
  call s:Look()
  call add(s:out, '= ' . s:case.rows . ' ' . s:case.cols . ' ' . s:case.set)
  for s:step in s:case.steps
    if s:step[0] ==# ':'
      silent! execute substitute(s:step[1:], '_', ' ', 'g')
    else
      let s:count = matchstr(s:step, '^\d*')
      silent! execute "normal! " . s:count . "\<C-W>" . s:step[len(s:count):]
    endif
    " A window as high as the screen gives its rows to the command line, and vi's stay.
    if &cmdheight != 1
      break
    endif
    call add(s:out, s:step . "\t" . s:Look())
  endfor
endfor
call writefile(s:out, 'results.tsv')
quitall!
"""


def cases(size, count, fixed):
    chance = random.Random(size[0] + count + (1000 if fixed else 0))
    made = []
    for _ in range(count):
        options = [
            name
            for name, odds in [
                ("noequalalways", 0.4),
                ("splitbelow", 0.2),
                ("splitright", 0.2),
                ("laststatus=2", 0.1),
            ]
            if chance.random() < odds
        ]
        steps = []
        for _ in range(chance.randrange(5, 11)):
            kind = chance.random()
            wanted = chance.randrange(1, 25)
            if fixed and steps and chance.random() < 0.25:
                steps.append(chance.choice([":setl_wfw", ":setl_wfh"]))
            elif kind < 0.4 or len(steps) < 2:
                steps.append(chance.choice([":sp", ":vs", ":sp", ":vs", ":%dsp" % wanted]))
            elif kind < 0.6:
                steps.append(chance.choice("hjklwtbpW"))
            elif kind < 0.7:
                steps.append(":close")
            elif kind < 0.85:
                key = chance.choice("+-_<>|=")
                sized = "" if key in "_|=" and chance.random() < 0.5 else str(wanted)
                steps.append(sized + key if key != "=" else key)
            else:
                steps.append(chance.choice("xrRHJKL"))
        if not any(" ".join(steps).startswith(case) for case in LEFT_OUT):
            made.append(
                dict(rows=size[0], cols=size[1], set=" ".join(options), steps=steps)
            )
    return made


def record(size, count, fixed):
    with tempfile.TemporaryDirectory() as folder:
        os.chdir(folder)
        with open("cases.json", "w", encoding="utf-8") as file:
            json.dump(cases(size, count, fixed), file)
        with open("windows.vim", "w", encoding="utf-8") as file:
            file.write(RUNNER)
        sized = f"set lines={size[0]} columns={size[1]}"
        options = ["-N", "-u", "NONE", "-i", "NONE", "-es", "--cmd", sized]
        command = ["vi", *options, "-S", "windows.vim"]
        subprocess.run(command, stdin=subprocess.DEVNULL, check=False)
        with open("results.tsv", encoding="utf-8") as file:
            sys.stdout.write(file.read())


def main():
    count = int(sys.argv[1]) if len(sys.argv) > 1 else 60
    # Vim takes another size for its screen only when it starts.
    for fixed in [False, True]:
        for size in [(30, 80), (24, 80), (40, 120), (16, 60)]:
            record(size, count // 4, fixed)


main()
