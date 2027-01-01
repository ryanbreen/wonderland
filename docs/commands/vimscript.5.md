<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/vimscript.5. Do not edit it by hand. -->

# vimscript

The script language of [vi(1)](vi.md).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Description](#description) · [Values](#values) · [Variables](#variables) · [Expressions](#expressions) · [Commands](#commands) · [Vim9 script](#vim9-script) · [Functions](#functions) · [Limits](#limits) · [Related](#related)

## Description

The startup files and the plug-ins of vi, the files that `:source` reads, and its command line have the script language of Vim 9.1: variables, lists, dictionaries, functions, loops, and errors that a script can catch. This page says what of it is here. The commands that change text, the options, mappings, and commands for events are in [vi(1)](vi.md).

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
  Those of vi. Among them are v:argv, v:char, v:cmdarg, `v:completed_item`, v:count, v:count1, v:errmsg, v:errors, v:event, v:exception, v:fname, v:hlsearch, v:insertmode, v:key, v:lnum, v:maxcol, v:oldfiles, v:operator, `v:option_new`, `v:option_old`, v:prevcount, v:progname, v:register, v:searchforward, `v:shell_error`, `v:this_session`, v:throwpoint, v:val, v:version, `v:vim_did_enter`, and v:warningmsg.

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
  Run lines, and after an error, `Ctrl-C`, or a `:throw` those after the first `:catch` whose pattern fits. `v:exception` says what it was, and `v:throwpoint` where. An error of a command reads as `Vim(COMMAND):E121:` and so on, and `Ctrl-C` as `Vim:Interrupt`. One `:catch` runs at most, and an error in it goes on to what is around the `:try`. The lines after `:finally` always run. A `:break`, a `:continue`, or a `:throw` among them takes the place of a `:return` or an error that waits for them.

- **`:fu[nction][!] NAME(ARGUMENTS) [range] [abort] [dict] [closure]`**, **`:retu[rn] EXPRESSION`**, **`:endf[unction]`**, **`:delf[unction] NAME`**\
  Make a function, and with ! in the place of another. Its name starts with a capital letter or `s:`, or is `dict.NAME` or `file#NAME`, for which vi reads autoload/file.vim below the folders of runtimepath and in packages. `NAME = VALUE` gives an argument a usual value, and `...` takes any number more. With abort it ends at its first error, with range it runs once for all lines, from a:firstline to a:lastline, with dict it has `self`, and with closure the variables of the function around it. `:function` alone, or with a name, lists them.

- **`:[RANGE]cal[l] NAME(ARGUMENTS)`**, **`:ev[al] EXPRESSION`**, **`:defer NAME(ARGUMENTS)`**\
  Call a function, for each line of a range, work out a value for what it does, and call a function when the one that runs now ends. `:defer` with `dict.NAME` keeps the dictionary as `self`.

- **`:exe[cute] EXPRESSION`**\
  Run a text as a command.

- **`:ec[ho] EXPRESSION`**, **`:echon EXPRESSION`**, **`:echom[sg] EXPRESSION`**, **`:echoe[rr] EXPRESSION`**, **`:echoh[l] GROUP`**\
  Show values, show them with no line of their own, keep them for `:messages`, say them as an error, and give what follows the colors of a group.

- **`:so[urce] FILE`**, **`:ru[ntime][!] [WHERE] FILE`**, **`:fini[sh]`**, **`:scr[iptnames]`**\
  Read a file of commands, read the first one of that name below the folders of runtimepath, or each one with !, read no more of this one, and list those that were read. WHERE is `start`, `opt`, `pack`, or `all`, for the folders of packages.

- **`:sil[ent][!] COMMAND`**, **`:san[dbox] COMMAND`**, **`:norm[al][!] KEYS`**\
  Run a command that shows nothing, one that has the rules of the sandbox, and type keys. In the sandbox nothing can write a file, change a text, a window, or a mapping, or run a program. Channels, jobs, terminals, timers, pop-up windows, properties, signs, and registers are the error E48 there too, as is each function that acts on something other than the values it gets. `:let` of a register can still be used. What `:sandbox` makes or sets stays under its rules when it runs later: functions, lambdas, calls that `:defer` keeps, and the expressions of foldexpr, foldtext, statusline, rulerformat, tabline, and titlestring. A function from outside that is only named there stays what it was, and one that gets arguments, a dictionary, or its object there is one of the sandbox. A file of Vim9 script is refused there, and is read when something outside needs it. Mappings, abbreviations, `:autocmd`, and `:command` are the error E48 there.

`<sfile>`, `<script>`, `<stack>`, `<slnum>`, and `<sflnum>` in `expand()` and in a command stand for the place that runs now, and `<SID>` in a mapping for the `s:` of its file.

## Vim9 script

A file whose first command is `:vim9script` has the newer language: a comment starts with `#`, a line goes on without a `\` where it cannot end yet, variables have types, and functions of `:def` are checked and made into steps before they run. Its names belong to the file, and other files see only those that it exports. The first error ends the file. The two languages can be mixed in one file and across files.

```
vim9script
import './shapes.vim' as shapes

const LIMIT = 10
var seen: dict<number> = {}

export def Count(words: list<string>, least = 1): list<string>
  for word in words
    seen[word] = seen->get(word, 0) + 1
  endfor
  return seen->keys()->filter((_, word) => seen[word] >= least)
enddef

class Point
  var x: number
  var y = 0
  def Far(): bool
    return this.x > LIMIT
  enddef
endclass

echo Count(['a', 'b', 'a'], 2) Point.new(12).Far()
```

- **`:vim9s[cript] [noclear]`**, **`:vim9[cmd] COMMAND`**, **`:leg[acy] COMMAND`**\
  Start a file of this language, run one command in it from elsewhere, and run one in the older language. A file that is read again starts anew: its variables, their types, and their locks are new ones, and a function from before that wants an old variable gets the error E1149. With noclear the file keeps its names.

- **`:var NAME: TYPE = VALUE`**, **`:final NAME = VALUE`**, **`:cons[t] NAME = VALUE`**\
  Make a variable, one that always has the same list or other value, and one whose value cannot change either. Without a type it gets that of its value. After that `NAME = VALUE` changes it, without `:let`. `[a, b; rest] = LIST` takes a list apart, and `+=` and the like work as with `:let`. A name ends with the block in `{ }`, the loop, or the function that has it.

- **`bool`**, **`number`**, **`float`**, **`string`**, **`blob`**, **`any`**, **`func`**, **`job`**, **`channel`**, **`list<TYPE>`**, **`dict<TYPE>`**, **`func(TYPE, ?TYPE, ...list<TYPE>): TYPE`**, **`object<NAME>`**\
  The types, and those of classes, interfaces, enums, and type aliases by their names. A value of another type is an error, in a function when it is made. What a script puts into a dictionary through a name of the type any is not checked. A list or a dictionary that was in a variable with a type keeps to that in both languages: `add()`, `insert()`, `extend()`, and `+=` ask it. In the older language, `map()` and a value for one item do not, and a copy has no type. true, false, null, `null_list`, and the like are values.

- **`:def[!] NAME(NAME: TYPE, NAME = VALUE, ...NAME: list<TYPE>): TYPE`**, **`:enddef`**\
  Make a function. An argument with a value can be left out, or given as v:none. A function in a function sees the variables around it, also after that one ended. `:function` makes one of the older language.

- **`(a, b) => EXPRESSION`**, **`(a: number): string => { COMMANDS }`**\
  A function without a name.

- **`LIST->NAME(ARGUMENTS)`**, **`LIST->((l) => EXPRESSION)()`**\
  A call with the value as the first argument.

- **`:exp[ort] def`**, **`var`**, **`final`**, **`const`**, **`class`**, **`interface`**, **`enum`**, **`type`**\
  Let other files see a name.

- **`:imp[ort] [autoload] "FILE" [as NAME]`**\
  Read a file once, and have what it exports as `NAME.ITEM`. A name that starts with `./` or `../` is looked for from the file that imports, one that starts with `/` is a whole path, and another one is looked for in the folders import below those of runtimepath. With autoload the file is read when something of it is used first, and other names are looked for in the folders autoload. `<ScriptCmd>` in a mapping sees the names of the file that made it.

- **`:class NAME [extends NAME] [implements NAME`**, **`NAME]`**, **`:endclass`**\
  Make a class. `:var`, `:final`, and `:const` in it are the variables of its objects, a name with `_` in front can be used only in the class and those that extend it, and one of the others can be changed from outside only with `public`. `static` gives a variable or a function to the class itself. `NAME.new()` makes an object: the class has a `:def` `new()` of its own, or gets one that takes the values of all variables. `this` is the object, and `super` stands for what the class above it has. With `:abstract class`, only classes that extend it have objects. `string()`, `len()`, and `empty()` of an object call functions of these names in it.

- **`:interface NAME`**, **`:endinterface`**\
  Say which variables and functions a class that implements it has to have.

- **`:enum NAME`**, **`:endenum`**\
  Make a type with a few values, each with the variables `name` and `ordinal`, and with others and functions as in a class. `NAME.values` is the list of them.

- **`:type NAME = TYPE`**\
  Give a type a name.

- **`:defc[ompile] [NAME]`**, **`:disa[ssemble] NAME`**\
  Make functions that no call made yet, to see their errors, and show the steps of one with the lines that they come from. The steps are those of vi, with names of their own.

As in Vim 9.1 of Debian 13, there are no tuples and no generic functions.

## Functions

### Texts

byteidx, byteidxcomp, char2nr, charclass, charidx, escape, gettext, iconv, keytrans, list2str, match, matchend, matchlist, matchstr, matchstrlist, matchstrpos, ngettext, nr2char, printf, repeat, reverse, sha256, shellescape, slice, split, str2float, str2list, str2nr, strcharlen, strcharpart, strchars, strdisplaywidth, strgetchar, stridx, string, strlen, strpart, strridx, strtrans, strutf16len, strwidth, submatch, substitute, tolower, toupper, tr, trim, and utf16idx.

### Lists, dictionaries, and blobs

add, `base64_decode`, `base64_encode`, blob2list, blob2str, copy, count, deepcopy, empty, extend, extendnew, filter, flatten, flattennew, foreach, get, `has_key`, index, indexof, insert, items, join, `js_decode`, `js_encode`, `json_decode`, `json_encode`, keys, len, list2blob, map, mapnew, max, min, range, reduce, remove, sort, str2blob, uniq, and values.

### Numbers

abs, acos, and, asin, atan, atan2, ceil, cos, cosh, exp, float2nr, floor, fmod, invert, isinf, isnan, log, log10, or, pow, rand, round, sin, sinh, sqrt, srand, tan, tanh, trunc, and xor.

### Files, programs, and time

chdir, delete, environ, executable, exepath, expand, expandcmd, filecopy, filereadable, filewritable, finddir, findfile, fnameescape, fnamemodify, getcwd, getenv, getfperm, getfsize, getftime, getftype, getpid, glob, glob2regpat, globpath, haslocaldir, hostname, isabsolutepath, isdirectory, localtime, mkdir, pathshorten, readblob, readdir, readdirex, readfile, reltime, reltimefloat, reltimestr, rename, resolve, setenv, setfperm, simplify, strftime, strptime, swapfilelist, swapinfo, swapname, system, systemlist, tagfiles, taglist, tempname, `timer_info`, `timer_pause`, `timer_start`, `timer_stop`, `timer_stopall`, undofile, and writefile.

`readfile()` reads no more of a file than the lines that it is asked for. A named pipe that no program has open at its other end keeps a script waiting until one opens it, or until `Ctrl-C`.

`swapfilelist()` names the copies for `-r` in the folders of `directory`, and `swapinfo()` tells of one of them.

`timer_start()` runs a function after some thousandths of a second, once or again and again, while vi waits for a key. `taglist()` and `tagfiles()` read the files of the option tags.

### Programs that run beside vi, and channels

`ch_canread`, `ch_close`, `ch_close_in`, `ch_evalexpr`, `ch_evalraw`, `ch_getbufnr`, `ch_getjob`, `ch_info`, `ch_log`, `ch_logfile`, `ch_open`, `ch_read`, `ch_readblob`, `ch_readraw`, `ch_sendexpr`, `ch_sendraw`, `ch_setoptions`, `ch_status`, `job_getchannel`, `job_info`, `job_setoptions`, `job_start`, `job_status`, `job_stop`, `prompt_getprompt`, `prompt_setcallback`, `prompt_setinterrupt`, and `prompt_setprompt`.

`job_start(COMMAND`, OPTIONS) starts a program and goes on at once. COMMAND is a list of words, or a text whose words have blanks between them, and no shell looks at it. The answer is a job, whose channel leads to the input and the output of the program. `ch_open("HOST:PORT")` and `ch_open("unix:PATH")` are channels to a socket instead. While vi waits for a key, sleeps, or reads from a channel, it takes what came and calls the functions that the options name:

- **`callback`**, **`out_cb`**, **`err_cb`**\
  Get the channel and each message: of all, of the output, or of the errors.

- **`exit_cb`**, **`close_cb`**\
  Get the job and its exit status once the program ends, or the channel once nothing comes any more and the program has ended or its input is closed.

- **`mode`**, **`in_mode`**, **`out_mode`**, **`err_mode`**\
  What a message is: a line (nl), whatever comes (raw), a value (json or js), or a message of the Language Server Protocol (lsp). `ch_evalexpr()` sends a value and waits for the answer to it. With json or js, the other side can also send the commands `ex`, `normal`, `expr`, `call`, and `redraw`: a program that was started here, a socket in a folder, or an address of this computer such as 127.0.0.1. From any other address they are refused, with an error that names the command and a line in the log.

- **`in_io`**, **`out_io`**, **`err_io`**\
  Where the input comes from and the output goes to: `pipe`, `null`, `file` with `in_name`, `out_name`, and `err_name`, `buffer` with those names or `in_buf`, `out_buf`, and `err_buf`, and for `err_io` also `out`. `in_top` and `in_bot` are the first line and the last one. A program gets its whole input, also when nothing of what it writes comes back.

- **`timeout`**, **`waittime`**, **`drop`**, **`stoponexit`**, **`cwd`**, **`env`**, **`pty`**\
  How long to wait for an answer or for a socket, whether a message without a function stays (never), the signal at the end of vi (term), the folder, more of the environment, and a terminal in place of the pipes for input and output. What `in_io`, `out_io`, and `err_io` send elsewhere goes there with pty too.

Where `buftype` is `prompt`, the last line of a buffer is typed for a function: Enter gives its text to the one of `prompt_setcallback()`, and `Ctrl-C` calls that of `prompt_setinterrupt()`. The text before what is typed is that of `prompt_setprompt()`, or "% ". Only that line can be changed by typing.

### Terminals

`term_dumpdiff`, `term_dumpload`, `term_dumpwrite`, `term_getaltscreen`, `term_getansicolors`, `term_getattr`, `term_getcursor`, `term_getjob`, `term_getline`, `term_getscrolled`, `term_getsize`, `term_getstatus`, `term_gettitle`, `term_gettty`, `term_list`, `term_scrape`, `term_sendkeys`, `term_setansicolors`, `term_setapi`, `term_setkill`, `term_setrestore`, `term_setsize`, `term_start`, and `term_wait`.

`term_start(COMMAND`, OPTIONS) does what `:terminal` in [vi(1)](vi.md) does, and gives the number of the buffer. It takes the options of `job_start()` too, and `term_name`, `term_rows`, `term_cols`, vertical, curwin, hidden, norestore, bufnr, `term_finish`, `term_opencmd`, `term_kill`, `term_api`, `term_highlight`, `eof_chars`, and `ansi_colors`. `term_dumpwrite()` writes a picture of the screen as text, `term_dumpload()` shows one, and `term_dumpdiff()` shows two with what differs between them.

### Pop-up windows

`popup_atcursor`, `popup_beval`, `popup_clear`, `popup_close`, `popup_create`, `popup_dialog`, `popup_filter_menu`, `popup_filter_yesno`, `popup_findecho`, `popup_findinfo`, `popup_findpreview`, `popup_getoptions`, `popup_getpos`, `popup_hide`, `popup_list`, `popup_locate`, `popup_menu`, `popup_move`, `popup_notification`, `popup_setbuf`, `popup_setoptions`, `popup_settext`, and `popup_show`.

`popup_create(TEXT`, OPTIONS) shows a text, a list of them, or a buffer on top of the windows, and gives the number of its window, which `win_execute()` and `setwinvar()` take. The options:

- **`line`**, **`col`**, **`pos`**, **`posinvert`**, **`fixed`**, **`textprop`**, **`textpropid`**, **`textpropwin`**, **`tabpage`**\
  Where it is: a line and a column of the screen, or `cursor+1` and the like, the corner that is there, or the middle, beside a property of the text, and on which page.

- **`minwidth`**, **`maxwidth`**, **`minheight`**, **`maxheight`**, **`firstline`**, **`wrap`**, **`mask`**, **`zindex`**, **`hidden`**\
  How large it is, from which line on it shows its text, where one looks through it, and which one is on top. With a firstline of `-1` it shows the end of its text.

- **`title`**, **`border`**, **`borderchars`**, **`borderhighlight`**, **`padding`**, **`highlight`**, **`scrollbar`**, **`scrollbarhighlight`**, **`thumbhighlight`**, **`cursorline`**\
  How it looks.

- **`close`**, **`drag`**, **`dragall`**, **`resize`**, **`time`**, **`moved`**, **`mousemoved`**\
  How the mouse closes, moves, and resizes it, after how many thousandths of a second it closes, and which move of the cursor or the mouse closes it.

- **`filter`**, **`filtermode`**, **`mapping`**, **`callback`**\
  A function that gets the keys, and says with a true value that a key was for it, the modes in which it does, whether mappings apply, and a function that hears of the end.

`:echowindow`, or `:echow`, says something as `:echo` does, in a pop-up window at the bottom that goes after three seconds, or as many as its count, while you go on. Its number comes from `popup_findecho()`, that of a preview from `popup_findpreview()`, and that of what is said of a word in a completion from `popup_findinfo()`.

### Properties of text and texts beside it

`prop_add`, `prop_add_list`, `prop_clear`, `prop_find`, `prop_list`, `prop_remove`, `prop_type_add`, `prop_type_change`, `prop_type_delete`, `prop_type_get`, and `prop_type_list`.

A property marks a part of a text, and goes with it when the text around it changes. Its type, from `prop_type_add()`, has a group of colors with `highlight`, and `priority`, `combine`, `start_incl`, and `end_incl`. With `text`, `prop_add()` shows a text that is not in the file: at a column, or with column 0 after, right of, above, or below the line, as `text_align` says. `text_wrap` and `text_padding_left` say how it goes on and where it starts.

### Functions and variables

call, `did_filetype`, `err_teapot`, eval, eventhandler, execute, exists, fullcommand, funcref, function, garbagecollect, getscriptinfo, getstacktrace, has, id, instanceof, interrupt, islocked, type, and typename. `exists_compiled` is there in functions of `:def`.

### Tests of scripts

`assert_beeps`, `assert_equal`, `assert_equalfile`, `assert_exception`, `assert_fails`, `assert_false`, `assert_inrange`, `assert_match`, `assert_nobeep`, `assert_notequal`, `assert_notmatch`, `assert_report`, and `assert_true`. What does not hold goes into v:errors.

### Events and changes

`autocmd_add`, `autocmd_delete`, `autocmd_get`, `listener_add`, `listener_flush`, and `listener_remove`.

`autocmd_add()` takes a list of dictionaries with `event`, `pattern` or `bufnr`, `cmd`, `group`, `once`, `nested`, and `replace`. `listener_add()` has a function called with the lines that changed, before the screen shows them and at `listener_flush()`. It cannot change the text.

### The text and the cursor

append, appendbufline, byte2line, changenr, charcol, cindent, col, cursor, deletebufline, getbufline, getbufoneline, getchangelist, getcharpos, getcharsearch, getcurpos, getcursorcharpos, getjumplist, getline, getmarklist, getpos, getreg, getreginfo, getregion, getregionpos, getregtype, indent, line, line2byte, lispindent, matchbufline, nextnonblank, prevnonblank, search, searchcount, searchdecl, searchpair, searchpairpos, searchpos, setbufline, setcharpos, setcharsearch, setcursorcharpos, setline, setpos, setreg, shiftwidth, undotree, virtcol, virtcol2col, visualmode, and wordcount.

### Buffers, windows, and pages

argc, argidx, arglistid, argv, bufadd, bufexists, buflisted, bufload, bufloaded, bufname, bufnr, bufwinid, bufwinnr, getbufinfo, getbufvar, gettabinfo, gettabvar, gettabwinvar, getwininfo, getwinpos, getwinposx, getwinposy, getwinvar, setbufvar, settabvar, settabwinvar, setwinvar, tabpagebuflist, tabpagenr, tabpagewinnr, `win_execute`, `win_findbuf`, `win_getid`, `win_gettype`, `win_gotoid`, `win_id2tabwin`, `win_id2win`, `win_move_separator`, `win_move_statusline`, `win_screenpos`, `win_splitmove`, winbufnr, wincol, winheight, winlayout, winline, winnr, winrestcmd, winrestview, winsaveview, and winwidth.

### Lists of errors

getloclist, getqflist, setloclist, and setqflist.

### The stack of tags

gettagstack and settagstack.

### Comparing texts

diff, `diff_filler`, and `diff_hlID`.

### Keys and mappings

confirm, `digraph_get`, `digraph_getlist`, `digraph_set`, `digraph_setlist`, feedkeys, getchar, getcharmod, getcharstr, getcmdcomplpat, getcmdcompltype, getcmdline, getcmdpos, getcmdprompt, getcmdscreenpos, getcmdtype, getcmdwintype, getcompletion, hasmapto, histadd, histdel, histget, histnr, input, inputdialog, inputlist, inputrestore, inputsave, inputsecret, maparg, mapcheck, maplist, mapset, mode, `reg_executing`, `reg_recording`, setcmdline, setcmdpos, state, and wildmenumode.

### Menus

`menu_info`.

`menu_info(PATH`, MODE) tells of a menu or an item of `:menu`: its name, its priority, what it types, and the names of what is in it.

### Completion and fuzzy matches

complete, `complete_add`, `complete_check`, `complete_info`, matchfuzzy, matchfuzzypos, `pum_getpos`, and pumvisible.

### Spelling

soundfold, spellbadword, and spellsuggest.

### Colors, matches, folds, and the screen

clearmatches, foldclosed, foldclosedend, foldlevel, foldtext, foldtextresult, getcellwidths, getmatches, getmousepos, hlexists, hlget, hlID, hlset, matchadd, matchaddpos, matcharg, matchdelete, screenattr, screenchar, screenchars, screencol, screenpos, screenrow, screenstring, setcellwidths, setmatches, `sign_define`, `sign_getdefined`, `sign_getplaced`, `sign_jump`, `sign_place`, `sign_placelist`, `sign_undefine`, `sign_unplace`, `sign_unplacelist`, synconcealed, synID, synIDattr, synIDtrans, and synstack.

### The terminal of vi, and what only a desktop has

browse, browsedir, `cscope_connection`, echoraw, foreground, getcellpixels, getfontname, getimstatus, getmouseshape, serverlist, terminalprops, and windowsversion.

`echoraw()` writes to the terminal as it is. `getcellpixels()` is the size of a character. The others answer as Vim does without a window system: with an empty text, or 0, and `terminalprops()` with `u`, for unknown.

## Limits

- The functions of Vim that this page does not name are missing, and a call of one is the error E117. `has()` is 1 only for what is here, and exists("\*NAME") too. They are those for other programs that command vi, which Debian's Vim does not have in a terminal either: `remote_` and server2client; balloons, sounds, and tests of Vim itself: `balloon_`, `sound_`, and `test_`; other languages and libraries: py3eval, luaeval, perleval, rubyeval, mzeval, libcall, and libcallnr; and bindtextdomain and debugbreak.
- In the newer language, `null_string` is an empty text here, and no other null. So a text that has no value yet is not `null`. `null_class` can be compared, and `null_partial` is `null_function`.
- The changes that a listener hears of are the steps that vi took, which can be fewer or more than Vim's. After more than 200 of them it hears of one that has all. A lambda has no entry of its own in `getstacktrace()`. `swapinfo()` reads the copies of vi, and gives `vi` as their version.
- A channel keeps at most 64 MiB and 65,536 values that nobody read, also while `ch_evalexpr()` waits for its answer. What comes then is dropped until something is read, and the last line that is kept can have only its start. So the program goes on to its end, `close_cb` is called, and the answers to questions that have a callback still come. Nothing of the output is dropped while a script reads it without a pause: whoever writes more has to wait. A value of more than 64 MiB can be dropped, and so is one that is not whole when nothing more of it comes for a second. At most 1000 programs run at once. A file of `out_name` is readable for its owner alone. The terminal of the option pty has 24 lines of 80 columns. The lines of `ch_logfile()` have words of their own.
- `:profile`, `:debug`, `:breakadd`, and the languages behind `:python3`, `:lua`, `:perl`, `:ruby`, and `:tcl` are missing.
- The groups that `synID()`, `synstack()`, and `hlget()` tell of are the general ones, such as Statement and String, and not those of one language, such as pythonString, and besides them those of rules of your own. `synconcealed()` has the number 0 where nothing is concealed. `hlID()` and `synID()` give other numbers than Vim's.
- The scores of `matchfuzzypos()` are vi's own, and the order of `matchfuzzy()` can be another one where two texts fit equally well. `undofile()` names the file that vi has for undo.
- `getcompletion()` offers what vi has, which is less than Vim has among types of files, color schemes, and commands. `getcmdcompltype()` is empty in the middle of a pattern and after options of `:command`. `getcmdprompt()` is always empty, because no script runs while `input()` waits.
- The marks \`\[ and \`] can be elsewhere than in Vim after `append()` and after lines were copied. The functions about the screen say what was drawn last, and nothing before the first time.
- A list has at most 50 million items, and a text at most 1 GiB. Functions call each other 100 deep, which the option maxfuncdepth changes, and those of `:def` as deep as 5 MB of memory for calls allow. An expression with more than 200 parts inside each other, and more than 10 loops inside each other in a `:def`, are errors. A pattern that would need too long is an error, whatever the option maxmempattern says.
- The commands of one line, with the scripts that it runs, can take half of the machine's memory, but no more than 4 GiB, or half of what `ulimit -v` allows. The next command is then the error E342, which no `:catch` takes, and the text stays.
- `Ctrl-C` can be caught once for each command line that is typed. After the next one the script ends, whatever it catches, so that every script can be stopped.
- The items of a dictionary come in the order of their keys, where Vim has them in no order that a script can count on.
- A function that runs for each item of a list cannot make that list longer with a slice, and one that compares for `sort()` or `uniq()` cannot change the list at all: the error is E741 or E742, and the list stays as it was.
- A letter that `writefile()`, `readfile()`, or `mkdir()` does not know among its flags is the error E475, before the file is opened.
- b:changedtick grows with each change, also with one that u takes back. The steps are not those of Vim.
- Where an expression has two mistakes, the error can name the other one. The text that an error quotes can end elsewhere, and after a mistake in a class or a function vi says the first one and no more. `typename()` of a function of the older language says only that it is one.
- An expression in the status line can only read.
- The sandbox refuses more functions than in Vim, among them `setreg()`, `matchadd()`, and `win_gotoid()`. The channel of a job stays open as long as the program runs and its input is open, also when nothing comes from it any more, and in Vim it is closed at once.
- When a timer adds lines above a selection, the selection stays on its lines, where in Vim its first end stays on the number of its line. When a timer moves the cursor after an operator such as d, the operator starts from there, and in Vim from where it was typed.

## Related

[vi(1)](vi.md), [ex(1)](ex.md)

[Manual page](../../userland/man/pages/man5/vimscript.5) · [All commands](README.md)
