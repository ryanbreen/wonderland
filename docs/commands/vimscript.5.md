<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/vimscript.5. Do not edit it by hand. -->

# vimscript

The script language of [vi(1)](vi.md).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Description](#description) · [Values](#values) · [Variables](#variables) · [Expressions](#expressions) · [Commands](#commands) · [Functions](#functions) · [Limits](#limits) · [Related](#related)

## Description

The startup files of vi, the files that `:source` reads, and its command line have the script language of Vim 9.1: variables, lists, dictionaries, functions, loops, and errors that a script can catch. This page says what of it is here. The commands that change text, the options, mappings, and commands for events are in [vi(1)](vi.md).

Each line is a command. A `|` starts another one on the same line, a line that starts with `\` goes on with the line before it, and one that starts with `"` is a comment, as is `"\` between lines that go on. Every command can be shortened to the letters in front of the brackets below.

```
" Go back to the place where the file was left.
function! s:Back() abort
  let row = line("'\"")
  if row > 0 && row <= line('$')
    execute 'normal! g`"'
  endif
endfunction
autocmd BufReadPost * call s:Back()
```

## Values

- **`12`**, **`0x1f`**, **`0b101`**, **`017`**, **`0o17`**\
  Whole numbers of 64 bits, also in base 16, 2, and 8.

- **`1.5`**, **`1.0e-3`**\
  Numbers with a point. They need digits on both sides of it.

- **`'text'`**, **`"text"`**\
  Texts. In ' all stands as it is, and two of them are one '. In ", a `\` starts something else: `\n`, `\t`, `\r`, `\e`, `\b`, `\x41`, `\101`, `\u00e9`, `\U1F600`, and keys such as `\<Esc>`. In `$'text {EXPRESSION}'` and `$"text {EXPRESSION}"` the value takes the place of what is in braces.

- **`[1,"two",[3]]`**\
  Lists.

- **`{"key": 1}`**, **`#{key: 1}`**\
  Dictionaries. The keys are texts.

- **`0z01FF`**, **`0z01.FF`**\
  Blobs, which are bytes. A dot can part them.

- **`{a,b -> a + b}`**, **`function("NAME")`**, **`funcref("NAME")`**\
  Functions. With arguments, as in `function("NAME", [1])`, or a dictionary, they keep these for each call.

- **`v:true`**, **`v:false`**, **`v:null`**, **`v:none`**\
  Values of their own, which count as 1 and 0.

A list, a dictionary, and a blob are the same one in all variables that have them. `copy()` and `deepcopy()` make another. vi gives the memory of lists and dictionaries that hold each other back when nothing else has them any more: by itself between two lines, and at once at `garbagecollect()`.

## Variables

A name without a letter in front is for all outside a function, and in a function for this call.

- **`g:NAME`**, **`s:NAME`**, **`l:NAME`**, **`a:NAME`**\
  One for all, for this file of commands, for this call of a function, and an argument. `a:0` says how many more arguments there are than names, `a:1` is the first of them, and `a:000` has all.

- **`b:NAME`**, **`w:NAME`**, **`t:NAME`**\
  One for this text, this window, or this page.

- **`v:NAME`**\
  Those of vi. Among them are v:count, v:count1, v:errmsg, v:errors, v:exception, v:key, v:lnum, v:maxcol, v:operator, v:progname, v:register, v:searchforward, `v:shell_error`, v:throwpoint, v:val, and v:version.

- **`&OPTION`**, **`&l:OPTION`**, **`&g:OPTION`**, **`@a`**, **`$NAME`**\
  An option, its value here, its value for others, a register, and a variable of the environment.

- **`name{EXPRESSION}`**\
  A name with a part that is worked out.

`g:`, `s:`, `b:`, `w:`, `t:`, `l:`, and `a:` alone are dictionaries of all these.

## Expressions

From the weakest to the strongest:

- **`A ? B : C`**, **`A ?? B`**\
  One of two values. ?? gives A, or B if A is empty, 0, or false.

- **`A || B`**, **`A && B`**\
  Or, and and. B is worked out only if it counts.

- **`A == B`**, **`!=`**, **`<`**, **`>`**, **`<=`**, **`>=`**, **`=~`**, **`!~`**, **`is`**, **`isnot`**\
  Compare numbers, texts, lists, and dictionaries, look whether a text fits a pattern, and ask whether two are the same one. With `#` behind it the case counts, with `?` it does not, and without either the option ignorecase decides.

- **`A << B`**, **`A >> B`**\
  Move bits.

- **`A + B`**, **`A - B`**, **`A .. B`**, **`A . B`**\
  Add, also lists and blobs, subtract, and join texts.

- **`A * B`**, **`A / B`**, **`A % B`**\
  Multiply, divide, and the rest. A division of whole numbers gives a whole number.

- **`!A`**, **`-A`**, **`+A`**\
  Not, and the sign.

- **`A[N]`**, **`A[N:M]`**, **`A.KEY`**, **`A(ARGUMENTS)`**, **`A->NAME(ARGUMENTS)`**\
  An item, part of a text, a list, or a blob, a key of a dictionary, a call, and a call with A as the first argument. `-1` is the last item. A position in a text counts bytes.

## Commands

- **`:let NAME = EXPRESSION`**, **`:cons[t] NAME = EXPRESSION`**\
  Give a variable, an option, a register, or an item a value, with `:const` once for all. `+=`, `-=`, `*=`, `/=`, `%=`, and `..=` change it. `[a, b; rest]` takes a list apart, and `list[1:2]` takes the place of some items. If one of several names cannot be changed, none of them is. A value that an option does not take, such as 0 for tabstop, is found when its turn comes, and the names before it have their new values then. `:let` alone, with a name, or with `g:` and the like shows variables.

- **`:let NAME =<< [trim] [eval] END`**\
  Take the lines up to END as a list. With trim they lose the indent of the first one, and with eval the values of what is in braces go into them.

- **`:unl[et][!] NAME`**, **`:lockv[ar][!] [DEPTH] NAME`**, **`:unlo[ckvar][!] [DEPTH] NAME`**\
  Take away a variable or an item, keep it as it is, and let it change again.

- **`:if EXPRESSION`**, **`:elsei[f] EXPRESSION`**, **`:el[se]`**, **`:en[dif]`**\
  Run lines only if a number is not 0. A text counts as the number that it starts with.

- **`:for NAME in EXPRESSION`**, **`:endfo[r]`**, **`:wh[ile] EXPRESSION`**, **`:endw[hile]`**, **`:con[tinue]`**, **`:brea[k]`**\
  Run lines for each item of a list or a blob, for each character of a text, or as long as something holds. `:continue` goes on with the next round, and `:break` leaves the loop. `:for [a, b] in LIST` takes items that are lists apart.

- **`:try`**, **`:cat[ch] /PATTERN/`**, **`:fina[lly]`**, **`:endt[ry]`**, **`:th[row] EXPRESSION`**\
  Run lines, and after an error, `Ctrl-C`, or a `:throw` those after the first `:catch` whose pattern fits. `v:exception` says what it was, and `v:throwpoint` where. An error of a command reads as `Vim(COMMAND):E121:` and so on, and `Ctrl-C` as `Vim:Interrupt`. The lines after `:finally` always run. A `:break`, a `:continue`, or a `:throw` among them takes the place of a `:return` or an error that waits for them.

- **`:fu[nction][!] NAME(ARGUMENTS) [range] [abort] [dict] [closure]`**, **`:retu[rn] EXPRESSION`**, **`:endf[unction]`**, **`:delf[unction] NAME`**\
  Make a function, and with ! in the place of another. Its name starts with a capital letter or `s:`, or is `dict.NAME` or `file#NAME`, for which vi reads `~/.vim/autoload/file.vim`. `NAME = VALUE` gives an argument a usual value, and `...` takes any number more. With abort it ends at its first error, with range it runs once for all lines, from a:firstline to a:lastline, with dict it has `self`, and with closure the variables of the function around it. `:function` alone, or with a name, lists them.

- **`:[RANGE]cal[l] NAME(ARGUMENTS)`**, **`:ev[al] EXPRESSION`**, **`:defer NAME(ARGUMENTS)`**\
  Call a function, for each line of a range, work out a value for what it does, and call a function when the one that runs now ends. `:defer` with `dict.NAME` keeps the dictionary as `self`.

- **`:exe[cute] EXPRESSION`**\
  Run a text as a command.

- **`:ec[ho] EXPRESSION`**, **`:echon EXPRESSION`**, **`:echom[sg] EXPRESSION`**, **`:echoe[rr] EXPRESSION`**, **`:echoh[l] GROUP`**\
  Show values, show them with no line of their own, keep them for `:messages`, say them as an error, and give what follows the colors of a group.

- **`:so[urce] FILE`**, **`:ru[ntime] FILE`**, **`:fini[sh]`**, **`:scr[iptnames]`**\
  Read a file of commands, read one below `~/.vim`, read no more of this one, and list those that were read.

- **`:sil[ent][!] COMMAND`**, **`:san[dbox] COMMAND`**, **`:norm[al][!] KEYS`**\
  Run a command that shows nothing, one that cannot write a file or run a program, and type keys. What `:sandbox` makes or sets stays under its rules when it runs later: functions, lambdas, calls that `:defer` keeps, and the expressions of foldexpr, foldtext, statusline, rulerformat, tabline, and titlestring. Mappings, abbreviations, `:autocmd`, and `:command` are the error E48 there.

`<sfile>`, `<script>`, `<stack>`, `<slnum>`, and `<sflnum>` in `expand()` and in a command stand for the place that runs now, and `<SID>` in a mapping for the `s:` of its file.

## Functions

### Texts

byteidx, byteidxcomp, char2nr, charclass, charidx, escape, gettext, iconv, keytrans, list2str, match, matchend, matchlist, matchstr, matchstrlist, matchstrpos, ngettext, nr2char, printf, repeat, reverse, sha256, shellescape, slice, split, str2float, str2list, str2nr, strcharlen, strcharpart, strchars, strdisplaywidth, strgetchar, stridx, string, strlen, strpart, strridx, strtrans, strutf16len, strwidth, submatch, substitute, tolower, toupper, tr, trim, and utf16idx.

### Lists, dictionaries, and blobs

add, `base64_decode`, `base64_encode`, blob2list, blob2str, copy, count, deepcopy, empty, extend, extendnew, filter, flatten, flattennew, foreach, get, `has_key`, index, indexof, insert, items, join, `js_decode`, `js_encode`, `json_decode`, `json_encode`, keys, len, list2blob, map, mapnew, max, min, range, reduce, remove, sort, str2blob, uniq, and values.

### Numbers

abs, acos, and, asin, atan, atan2, ceil, cos, cosh, exp, float2nr, floor, fmod, invert, isinf, isnan, log, log10, or, pow, rand, round, sin, sinh, sqrt, srand, tan, tanh, trunc, and xor.

### Files, programs, and time

chdir, delete, environ, executable, exepath, expand, expandcmd, filecopy, filereadable, filewritable, finddir, findfile, fnameescape, fnamemodify, getcwd, getenv, getfperm, getfsize, getftime, getftype, getpid, glob, glob2regpat, globpath, haslocaldir, hostname, isabsolutepath, isdirectory, localtime, mkdir, pathshorten, readblob, readdir, readdirex, readfile, reltime, reltimefloat, reltimestr, rename, resolve, setenv, setfperm, simplify, strftime, strptime, system, systemlist, tempname, and writefile.

`readfile()` reads no more of a file than the lines that it is asked for. A named pipe that no program has open at its other end keeps a script waiting until one opens it, or until `Ctrl-C`.

### Functions and variables

call, `did_filetype`, `err_teapot`, eval, eventhandler, execute, exists, fullcommand, funcref, function, garbagecollect, getscriptinfo, has, id, islocked, type, and typename.

### Tests of scripts

`assert_equal`, `assert_equalfile`, `assert_exception`, `assert_fails`, `assert_false`, `assert_inrange`, `assert_match`, `assert_notequal`, `assert_notmatch`, `assert_report`, and `assert_true`. What does not hold goes into v:errors.

### The text and the cursor

append, col, cursor, deletebufline, getbufline, getcurpos, getline, getpos, getreg, getregtype, indent, line, line2byte, matchbufline, nextnonblank, prevnonblank, search, searchpair, searchpairpos, searchpos, setline, setpos, setreg, shiftwidth, virtcol, and visualmode.

### Buffers, windows, and pages

argc, argidx, argv, bufexists, buflisted, bufloaded, bufname, bufnr, bufwinid, bufwinnr, getbufinfo, getbufvar, gettabvar, getwinvar, setbufvar, settabvar, setwinvar, tabpagebuflist, tabpagenr, tabpagewinnr, `win_getid`, `win_gotoid`, `win_id2win`, winbufnr, wincol, winheight, winline, winnr, winrestcmd, winrestview, winsaveview, and winwidth.

### Keys, colors, and folds

clearmatches, confirm, `digraph_get`, `digraph_getlist`, `digraph_set`, `digraph_setlist`, feedkeys, foldclosed, foldclosedend, foldlevel, foldtext, foldtextresult, getchar, getcharstr, getcmdline, getcmdpos, getcmdtype, getmatches, hasmapto, hlexists, input, inputrestore, inputsave, maparg, mapcheck, matchadd, matchdelete, mode, pumvisible, `reg_executing`, `reg_recording`, and wildmenumode.

## Limits

- Vim9 script is missing: `:vim9script` ends the file with a message, and `:def` and `:vim9cmd` are errors.
- The functions of Vim that this page does not name are missing, and a call of one is the error E117. They are those for jobs, channels, timers, terminals, pop-up windows, properties of text, signs, sounds, spelling, lists of errors, tags, other languages, and `matchfuzzy()`, and of the editor's own among others appendbufline, byte2line, charcol, getcharpos, getcompletion, getreginfo, getwininfo, histget, hlID, inputlist, maplist, matchaddpos, searchcount, setbufline, synID, synstack, undotree, `win_execute`, `win_findbuf`, and wordcount. `has()` is 1 only for what is here, and exists("\*NAME") too.
- `:profile`, `:debug`, `:breakadd`, and the languages behind `:python3`, `:lua`, and `:perl` are missing.
- A list has at most 50 million items, and a text at most 1 GiB. Functions call each other 100 deep, which the option maxfuncdepth changes. A pattern that would need too long is an error, whatever the option maxmempattern says.
- The commands of one line, with the scripts that it runs, can take half of the machine's memory, but no more than 4 GiB, or half of what `ulimit -v` allows. The next command is then the error E342, which no `:catch` takes, and the text stays.
- `Ctrl-C` can be caught once for each command line that is typed. After the next one the script ends, whatever it catches, so that every script can be stopped.
- The items of a dictionary come in the order of their keys, where Vim has them in no order that a script can count on.
- A function that runs for each item of a list cannot make that list longer with a slice, and one that compares for `sort()` or `uniq()` cannot change the list at all: the error is E741 or E742, and the list stays as it was.
- A letter that `writefile()`, `readfile()`, or `mkdir()` does not know among its flags is the error E475, before the file is opened.
- b:changedtick grows with each change, also with one that u takes back. The steps are not those of Vim.
- Where an expression has two mistakes, the error can name the other one. The text that an error quotes can end elsewhere, and `typename()` of a function says only that it is one.
- An expression in the status line can only read.

## Related

[vi(1)](vi.md), [ex(1)](ex.md)

[Manual page](../../userland/man/pages/man5/vimscript.5) · [All commands](README.md)
