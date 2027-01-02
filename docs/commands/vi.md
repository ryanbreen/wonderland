<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/vi.1. Do not edit it by hand. -->

# vi

Edit text on a terminal screen.

Compared with **Vim 9.1.1230**, the version in Debian 13, in 474 of its [479 test cases](../../userland/vi/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Moving](#moving) · [Changing text](#changing-text) · [Folds](#folds) · [Windows and buffers](#windows-and-buffers) · [Lists of errors](#lists-of-errors) · [Comparing texts](#comparing-texts) · [Spelling](#spelling) · [Terminals](#terminals) · [Pop-up windows](#pop-up-windows) · [Menus](#menus) · [The mouse](#the-mouse) · [Command line](#command-line) · [Commands of startup files](#commands-of-startup-files) · [Line ends](#line-ends) · [Encodings](#encodings) · [Settings](#settings) · [Status line](#status-line) · [Files](#files) · [Files that are open elsewhere](#files-that-are-open-elsewhere) · [Sessions and views](#sessions-and-views) · [Between sessions](#between-sessions) · [Limits](#limits) · [Related](#related)

## Examples

Open a file without your own settings, to see whether they are what is in the way.

```sh
vi --clean notes
```

Replace a word on all lines, look at the result, and save.

```
:%s/red/blue/g
/blue
:wq
```

Correct a word, then make the same change at the next match.

```
/teh
ciwthe<Escape>
n.
```

Keep some settings for every session.

```sh
echo 'set number ignorecase smartcase' >>~/.vimrc
```

Have a color scheme with a gray column at the 80th, comments in italics, and blanks at the ends of lines in red.

```
syntax on
set background=dark colorcolumn=80
colorscheme habamax
highlight Comment cterm=italic
match ErrorMsg /\s\+$/
```

Fold a file by its indent with two levels open, show where folds are in three columns, and have the space bar open and close them.

```
set foldmethod=indent foldlevelstart=2 foldcolumn=3
nnoremap <Space> za
```

Take blanks away at the ends of lines whenever a Python file is saved, and start in the line where the last session ended.

```
autocmd BufWritePre *.py :%s/\s\+$//e
autocmd BufReadPost * if line("'\"") > 1 | execute "normal! g`\"" | endif
```

Show what kind of text this is on the status line, and have a key that puts # in front of lines or takes it away.

```
function! Kind() abort
  return empty(&filetype) ? "text" : &filetype
endfunction
function! s:Comment() range abort
  for row in range(a:firstline, a:lastline)
    let text = getline(row)
    let bare = substitute(text, "^# \\?", "", "")
    call setline(row, text =~# "^#" ? bare : "# " . text)
  endfor
endfunction
set laststatus=2 statusline=%f\ %{Kind()}%=%l
noremap <silent> gc :call <SID>Comment()<CR>
```

## Usage

```
vi [-dRZ] [--clean | -u VIMRC] [-i VIMINFO] [--cmd COMMAND] [-c COMMAND | +COMMAND]
   [-S FILE] [-t TAG | -q [FILE]] [-o[N] | -O[N] | -p[N]] [-w ROWS] [-s SCRIPT]
   [-w FILE | -W FILE] [FILE ... | -]
vi -r [FILE]
```

Start in command mode, where each key is a command. The commands follow Vim's, with the gaps that [Limits](#limits) names. A count before a command repeats it or gives its size: `3dd` deletes three lines, and `20G` goes to line 20. Press `i` to insert text and Escape to return to command mode. A colon starts a command line, as in `:w` to save, `:q` to leave, and `:q!` to leave without saving.

In place of a file, `-` is the text that comes through a pipe or from a file, as in `ls | vi -`. It has no name, and `:q` asks for a `!` until it is saved with `:w FILE`. The keys come from the terminal. After `--`, `-` is a file of that name.

## Options

- **`-c COMMAND`**, **`+COMMAND`**\
  Run COMMAND as if typed after a colon once the first file is open. `+LINE` goes to that line, `+` alone goes to the last line, and `+/PATTERN` goes to the first match.

- **`--cmd COMMAND`**\
  Run COMMAND before the files that [Files](#files) lists, so that they can still change what it sets. Several run in the order in which they are given.

- **`--clean`**\
  Read none of the files that [Files](#files) lists and nothing below `~/.vim`, keep nothing between sessions, and start as for a user who has no files. `-u DEFAULTS` starts so too, but the rules for file types in `~/.vim` and `~/.viminfo` count.

- **`-o[N]`**, **`-O[N]`**, **`-p[N]`**\
  Open a window for each FILE, one above the other, side by side with `-O`, or each on a tab page of its own with `-p`. N is how many to open. `-o` and `-O` open as many as there is room for, and `-p` opens 10 at most.

- **`-b`**\
  Turn the option `binary` on for every file, as [Line ends](#line-ends) explains.

- **`-d`**\
  Compare the files, each in a window beside the others, or with `-o` one above the other. See [Comparing texts](#comparing-texts).

- **`-e`**, **`-E`**\
  Start in [ex(1)](ex.md). A `-s` that comes after it is that of ex, as in `vi -es`.

- **`-i VIMINFO`**\
  Keep what [Between sessions](#between-sessions) describes in the file VIMINFO, and not in `~/.viminfo`. NONE keeps nothing. If VIMINFO is a file of another kind, vi says so, and does not write to it.

- **`-m`**, **`-M`**\
  Write no file until the option `write` is set, and with `-M` change no text until `modifiable` is set.

- **`-n`**\
  Keep no copy of the edits for `-r`, as with `:set updatecount=0`.

- **`-N`**\
  A line of the file of `-u` that starts with `\` continues the one before from the start, as in the other startup files.

- **`-r`**, **`-L`**\
  Recover the edits of FILE that were not saved when the editor or the system stopped, from the copy that [Files](#files) describes. Without FILE, list the edits that can be recovered. A FILE without a copy is an error.

- **`-R`**\
  Start read-only. Only `:w!` writes the file.

- **`-s SCRIPT`**\
  Type the keys in the file SCRIPT first, then read the terminal.

- **`-S FILE`**\
  Run the commands in FILE once the first file is open, in the order in which it and those of `-c` are given.

- **`-t TAG`**\
  Open the file that defines TAG, and go to the definition. The option `tags` names the files that list them.

- **`-q [FILE]`**\
  Read a list of errors from FILE, or from the file of the option `errorfile` if `-q` is the last word, and go to the first one: see [Lists of errors](#lists-of-errors). No other file can be named. If the list cannot be read, the exit status is 3.

- **`-u VIMRC`**\
  Read the settings in the file VIMRC, and none of the files that [Files](#files) lists. NONE and NORC read none, and with NONE no plug-ins are read either. With NONE Vim also turns its option compatible on, so that it shows no ruler and a second `u` takes back the first. vi does neither.

- **`-w ROWS`**\
  Set the option `window` to a number of rows.

- **`-w FILE`**\
  Append each key that is typed to FILE, for a value that is not a number.

- **`-W FILE`**\
  Write each key that is typed to FILE, replacing what it had.

- **`-Z`**\
  Run no command of the shell: `:!`, `:sh`, `:r !`, `:w !`, filters, and `K` are refused, and so is `:st`. `Ctrl-Z` does nothing. Any file can still be read and written.

- **`--noplugin`**\
  Read the startup files, and none of the plug-ins that PLUG-INS describes.

- **`--ttyfail`**\
  End with an error if the input or the output is no terminal.

- **`-f`**, **`--nofork`**, **`--literal`**, **`--not-a-term`**, **`-U FILE`**, **`-X`**\
  Change nothing. What they ask for is always so: vi stays in the foreground, takes names as they are, does not warn about what is no terminal, and has no part of a window system.

- **`-h`**, **`-?`**, **`--help`**, **`--version`**\
  Show a summary, or the version.

## Moving

- **`h`**, **`j`**, **`k`**, **`l`**\
  Left, down, up, and right. The arrow keys, Home, End, Page Up, and Page Down work too. Ctrl or Shift with the left and right arrow goes a word back and on, also while text is inserted, Shift with up and down a page, and Ctrl-Home and Ctrl-End to the start and the end of the text. Other keys that a terminal sends do nothing. [The mouse](#the-mouse) tells what a click does.

- **`0`**, **`^`**, **`$`**, **`g_`**, **`|`**\
  The start of the line, its first character that is not blank, its end, its last character that is not blank, and the column that the count names.

- **`gj`**, **`gk`**, **`g0`**, **`g^`**, **`gm`**, **`g$`**\
  Move by the rows of the screen where a long line is folded: the row below or above, and the start, the first character that is not blank, the middle, and the end of the row. `gM` goes to the middle of the line.

- **`w`**, **`b`**, **`e`**, **`ge`**\
  The next word, the start of this word or the one before it, the end of this word, and the end of the word before it. `W`, `B`, `E`, and `gE` count everything between blanks as one word.

- **`f`**, **`F`**, **`t`**, **`T`**\
  Go to the next character that follows, or before the cursor with a capital. `t` and `T` stop one short. `;` and `,` repeat the last one, the same way or back.

- **`+`**, **`-`**, **`_`**, **`Return`**\
  The first character that is not blank of a line below, above, or here.

- **`gg`**, **`G`**, **`go`**, **`H`**, **`M`**, **`L`**\
  The first line, the last one or the one that the count names, a byte of the file, and the top, middle, and bottom of the screen.

- **`(`**, **`)`**, **`{`**, **`}`**, **`[[`**, **`]]`**, **`[]`**, **`][`**\
  Sentences, paragraphs, and sections.

- **`[m`**, **`]m`**, **`[M`**, **`]M`**\
  The start of a method before or after the cursor, and with a capital its end. A method is what stands in braces inside the outermost braces, as in a class of Java.

- **`%`**, **`[(`**, **`[{`**, **`])`**, **`]}`**\
  The matching bracket, and the bracket around the cursor. Brackets inside "..." match each other, and those outside skip them, as they skip '('. `%` also goes between the ends of a /\* comment \*/ and through the lines #if, #else, and #endif. With a count, `%` goes to that percentage of the file.

- **`[#`**, **`]#`**, **`[*`**, **`]*`**, **`[/`**, **`]/`**\
  The #if, #else, or #endif around the cursor, before it or after it, and the start of the comment before it and the end of the one after it.

- **`/`**, **`?`**, **`n`**, **`N`**, **`*`**, **`#`**, **`g*`**, **`g#`**\
  Search forward or backward for a pattern, repeat the search, and search for the word at the cursor. An offset can follow the pattern: `/word/e` stops at the end of the match, `/word/+2` two lines below it, and `/word/;/next` searches again from there. [ex(1)](ex.md) describes what a pattern can have. With the option `incsearch`, the match shows while the pattern is typed, `Ctrl-G` and `Ctrl-T` go on to the match after and before it, and `Ctrl-L` takes the next character of it into the pattern.

- **`gn`**, **`gN`**\
  Select the next match, or the one before. As a motion, `cgn` changes the next match.

- **`m`**, **`'`**, **`` ` ``**\
  `mx` names the cursor's place x. `'x` goes to that line, and `` `x `` to the exact place. A place named with a capital letter can be in another file, which is then opened. `''` and ``` `` ``` return to where the last jump started, `m'` notes a place for them, `` `. `` goes to the last change, `` `[ `` and `` `] `` to the start and the end of the text that was changed, put, or copied last, and `` `< `` and `` `> `` to the ends of the last selection. `m` sets these four too. With a `g` in front, as in `g'x` and ``g`x``, a move is no jump for `Ctrl-O`. `]'` and `['` go to the next line with a mark of a lowercase letter and to the one before, and `` ]` `` and `` [` `` to the place itself.

- **`Ctrl-O`**, **`Tab`**, **`g;`**, **`g,`**\
  Go back to where a jump came from, and forward again, and go to the places of older and newer changes. `:jumps` and `:changes` list them.

- **`Ctrl-F`**, **`Ctrl-B`**, **`Ctrl-D`**, **`Ctrl-U`**, **`Ctrl-E`**, **`Ctrl-Y`**\
  Scroll by a page, by half of one, or by a line, down and up.

- **`zt`**, **`zz`**, **`zb`**, **`z Return`**, **`z.`**, **`z-`**, **`z+`**, **`z^`**\
  Put the cursor's line at the top, in the middle, or at the bottom of the screen, and show the page after or before this one.

- **`q:`**, **`q/`**, **`q?`**\
  Open a window with the command lines that were typed, or with the searches. They can be edited like any text. `Enter` runs the one with the cursor, `:q` closes the window, and `Ctrl-C` takes the line back to the command line, where `Ctrl-F` opens the window with the line that is being typed.

## Changing text

An operator takes the text that a motion crosses: `dw` deletes to the next word, `d$` to the end of the line, and `dj` this line and the next. Typed twice it takes lines, as in `dd` and `yy`. An operator also takes a selection or a text object. `v`, `V`, or `Ctrl-V` between the operator and the motion makes it take characters, lines, or a block.

- **`d`**, **`c`**, **`y`**\
  Delete, change, and copy (yank). `D`, `C`, and `Y` are `d$`, `c$`, and `yy`.

- **`<`**, **`>`**, **`!`**\
  Shift by the option `shiftwidth`, and pass lines through a command, which is typed on the command line.

- **`=`**\
  Indent lines as C code, by the lines before them: `==` does this line, and `gg=G` all of them. With the option `equalprg` the lines pass through that command instead.

- **`gq`**, **`gw`**\
  Fill lines up to the width of the option `textwidth`, or 79 characters without one. The marks of a comment, a quotation, or a list stay in front of the text. With the option `formatprg`, `gq` passes the lines through that command instead. `gw` leaves the cursor where it is. In Debian's settings, `Q` is `gq`.

- **`gQ`**\
  Go on in line mode, as [ex(1)](ex.md) has it, until `:vi`. `Q` does so too where it is not `gq`.

- **`g@`**\
  Pass the text that a motion crosses, or a selection, to the function that the option `operatorfunc` (opfunc) names, as PLUG-INS shows. The function is told `char`, `line`, or `block`, and `` `[ `` and `` `] `` are the ends of the text. `.` repeats it.

- **`gu`**, **`gU`**, **`g~`**, **`g?`**\
  Make lowercase or uppercase, swap the case, and apply ROT13. `~` swaps the case of a character.

- **`i`**, **`a`**, **`I`**, **`A`**, **`o`**, **`O`**, **`gi`**, **`gI`**, **`R`**, **`gR`**\
  Insert before or after the cursor, at the start or the end of the line, on a new line below or above, where the last insertion ended, or in the first column. `R` replaces the characters, and `gR` the columns of the screen, so that the text after a tab keeps its place.

- **`x`**, **`X`**, **`s`**, **`S`**, **`r`**, **`gr`**, **`J`**, **`gJ`**\
  Delete a character or the one before it, substitute a character or a line, replace a character, or with `gr` a column of the screen, and join lines, with `gJ` without a space.

- **`p`**, **`P`**, **`gp`**, **`gP`**, **`]p`**, **`[p`**\
  Put the last text deleted or copied after or before the cursor. `gp` and `gP` leave the cursor after it. `]p` and `[p` put lines below or above with the indent of the cursor's line. `zp` and `zP` put a block without the blanks that make its lines equally long, and `zy` copies one without the blanks at the ends of its lines.

- **`u`**, **`Ctrl-R`**, **`U`**, **`g-`**, **`g+`**\
  Undo, redo, and take back all changes of the last line that was changed. All that a macro or a mapping did is one change. `g-` and `g+` do the same as `u` and `Ctrl-R`.

- **`.`**\
  Repeat the last change. `g&` repeats the last substitution on all lines.

- **`Ctrl-A`**, **`Ctrl-X`**\
  Add the count to the number at or after the cursor, or subtract it. The option `nrformats` names the kinds of numbers besides decimal ones: `bin`, `octal`, and `hex`. With `alpha` a letter is one too, `unsigned` takes a minus sign for text, and `blank` does so where no blank is in front of it. In a selection they change the first number of each line's part of it, and `g Ctrl-A` and `g Ctrl-X` add or subtract the count once more on each line, which numbers a list.

- **`ga`**, **`g8`**, **`Ctrl-G`**, **`g Ctrl-G`**\
  Show the number of the character at the cursor, its bytes, the file's name and size, or where the cursor is among the columns, lines, words, and bytes. In a selection, `g Ctrl-G` counts what is selected.

- **`g<`**\
  Show again what the last command printed.

- **`gs`**\
  Wait a second, or as many as the count says, as `:sl` does.

- **`Ctrl-\ Ctrl-N`**, **`Ctrl-\ Ctrl-G`**\
  Leave the text that is typed, a selection, or a command line. A mapping can start with these keys to work everywhere.

- **`Ctrl-\ Ctrl-O`**\
  While text is inserted, run one command as `Ctrl-O` does, and leave the cursor where it is, also after the end of the line.

- **`Ctrl-\ e`**\
  In a command line, type an expression, whose value takes the place of the line.

- **`Ctrl-Z`**\
  Stop vi and return to the shell. The shell's `fg` continues it.

### Text objects

After an operator or in a selection, `i` takes the inside of an object and `a` takes all of it, with the blanks or the quotes around it: `w` and `W` are words, `s` a sentence, `p` a paragraph, `b` or `(`, `B` or `{`, `[`, and `<` a pair of brackets, `t` a pair of XML tags, and `"`, `'`, and `` ` `` a quoted string. `ciw` changes a word, and `da(` deletes a pair of parentheses with its text. In a selection an object adds the next one, or the one before when the cursor is at the start of the selection.

### Selecting

`v` selects characters, `V` lines, and `Ctrl-V` a block of columns. Motions extend the selection, `o` goes to its other end, and `gv` selects the same text again, or after `p` over a selection the text that was put there. The operators then take the selection. In a block, `I` and `A` insert the text on each line, `$` extends each line to its end, and `r`, `c`, and `p` work on every line. A colon starts a command line for the selected lines, and so does `!`, for a command that they pass through.

The option `selection` (sel) says whether the character at the end belongs to it: `inclusive` takes it, and `exclusive` leaves it out, so that the cursor stands behind what is selected. With `old` it belongs to it too, and the cursor cannot go past the end of a line. `:behave mswin` sets this option, selectmode, mousemodel, and keymodel as editors on Windows have them, and `:behave xterm` as vi has them at first.

### Selecting to type over

In Select mode the next character that you type takes the place of what is selected, and Backspace deletes it. The arrow keys with Shift extend the selection if the option `keymodel` (km) has `startsel`, and those without it end it with `stopsel`. `Ctrl-O` runs one command with the selection.

- **`gh`**, **`gH`**, **`g Ctrl-H`**\
  Select a character, a line, or a block in this way, or make the selection one of this kind.

- **`Ctrl-G`**\
  Change between the two ways to select.

- **`gV`**\
  Do not select the same text again after a mapping that started with a selection in this mode.

`selectmode` (slm) says when a selection is of this kind: `key` for one that starts with Shift and an arrow, `mouse`, and `cmd` for `v`, `V`, and `Ctrl-V`. `:smap` and `:snoremap` are for this mode, `:xmap` for the other one, and `:vmap` for both.

### Registers

A register's name comes before a command.

- **`"a to "z`**\
  A register of your own. A capital adds to it.

- **`"0 to "9`**\
  What was copied and deleted last.

- **`"-`**\
  A deletion within a line.

- **`"_`**\
  Nothing.

- **`".`**, **`":`**, **`"/`**, **`"%`**\
  The last insertion, command, and pattern, and the file's name.

### Macros

`qa` records keys in register a until the next `q`. `@a` types them, and `@@` repeats the last one.

### Inserting

`Ctrl-W` and `Ctrl-U` erase a word and the text typed on the line, and `Ctrl-T` and `Ctrl-D` shift the line. `Ctrl-R` inserts a register, `Ctrl-A` the last insertion, and `Ctrl-E` and `Ctrl-Y` the character below or above. `Ctrl-V` inserts the next key as it is, or a character by its number, as in `Ctrl-V u20ac`. `Ctrl-O` runs one command. `Ctrl-G u` starts another step of undo, `Ctrl-G j` and `Ctrl-G k` go on in the line below or above, in the column where the text started, and after `Ctrl-G U` an arrow to the left or right does not end the change, which `.` then repeats as a whole. Text that the terminal pastes goes in as it is, without indentation or mappings, and takes the place of a selection. It shows when all of it is there. If the terminal never sends its end, as when a connection drops a part, vi says so when nothing has come for a second, also in place of a : line or a search that is typed. `Ctrl-C` ends the paste then, if nothing comes for another second, because the text itself can have that byte. What came goes in, and the command goes on. Vim shows such a text, and the keys after it, as they come, also until `Ctrl-C`.

### Files, declarations, and tags

- **`gf`**, **`gF`**, **`]f`**, **`[f`**, **`Ctrl-W f`**, **`Ctrl-W F`**, **`Ctrl-W gf`**, **`Ctrl-W gF`**\
  Open the file whose name is at the cursor, here, in a new window, or in a new tab page. With `F` the cursor goes to the line that the number after the name says, as in main.c:12. The name is looked for in the folders of the option `path`, where `.` is the folder of this file and an empty one is the current folder. `]f` and `[f` do the same as `gf`. A count takes a later file of that name. In a selection the name is what is selected.

- **`gd`**, **`gD`**\
  Go to where the word at the cursor is declared in this function, or to the first place in the file, past comments and strings. `n` goes on from there.

- **`[i`**, **`[I`**, **`[ Ctrl-I`**, **`]i`**, **`]I`**, **`] Ctrl-I`**\
  Show the first line with the word at the cursor, in this text and in the files that it includes, list all such lines, or go to the first one. With ] they look from the cursor on. A count takes a later line. `Ctrl-W i` goes there in a new window. Comments count only with a count.

- **`[d`**, **`[D`**, **`[ Ctrl-D`**, **`]d`**, **`]D`**, **`] Ctrl-D`**, **`Ctrl-W d`**\
  Do the same for the definition of a macro.

- **`K`**\
  Open the manual page for the word at the cursor or for the selection. The option `keywordprg` names another program than `man`, or with a colon in front a command of vi, such as `:help`. A count goes to the program before the word, as the section 3 does in `3K`.

- **`F1`**\
  Open the help, as `:h` does.

- **`Ctrl-]`**, **`Ctrl-T`**, **`Ctrl-W ]`**\
  Go to the definition of the word at the cursor or of the selection, which a file of the option `tags` names, and back to where `Ctrl-]` was typed. `Ctrl-T` goes as many steps back as its count, and the count of `Ctrl-]` is the number of the definition to go to. `Ctrl-W ]` opens a window for the definition. Each window has a way back of its own, and a new one starts with that of the window it was opened from.

- **`g]`**, **`g Ctrl-]`**, **`Ctrl-W g]`**, **`Ctrl-W g Ctrl-]`**\
  List the definitions of that name and ask for the number of one. With `Ctrl-]` the only one of a name needs no question. After `Ctrl-W` a new window shows it.

These options say what a file includes: `include` (inc) is the pattern of a line that does, `define` (def) that of a line that defines a macro, `path` has the folders, `suffixesadd` the endings to try, and `includeexpr` an expression that makes a name of `v:fname`. They are those of C at first. `:checkpath` lists the files that are not found, and with `!` all of them.

### Digraphs

`Ctrl-K` and two characters insert one that the keyboard lacks, as in `Ctrl-K a :` for ä, `Ctrl-K E u` for the Euro sign, and `Ctrl-K - >` for an arrow. They are those of RFC 1345 and some of Vim's, in either order. `Ctrl-K` works on the command line, and after `r`, `f`, `F`, `t`, and `T` too. `Ctrl-K` and a blank make a letter one with its highest bit set, and `Ctrl-K` and a special key insert its name, for `:map`. `:dig` lists the pairs, `:dig!` does so with headings, and `:dig ab 233` makes a pair stand for the character with a number. `ga` shows the pair of the character at the cursor. With the option `digraph`, a character, Backspace, and another make one too.

### Letters of other languages

With the option `keymap` (kmp), the keys of one keyboard type the letters of another. `:set keymap=NAME` reads `NAME_utf-8.vim` or NAME.vim in a folder `keymap` below those of `runtimepath`. vi comes with none. Such a file ends with a list after `:loadkeymap`, one pair on each line: what is typed, what it becomes, and after that a comment. A letter can be `<Char-N>` there, with its number. The variable `b:keymap_name` is what the line for the mode and `%k` in a status line show for it.

The pairs hold where text is typed: in insert mode, for the character after `r`, `f`, and `t`, and in a search. `Ctrl-^` turns them off and on there, and in a command line, where they are off at first. `iminsert` (imi) and `imsearch` (ims) are 1 where they are on, and `-1` in imsearch takes what iminsert says. `:lmap`, `:lnoremap`, `:lunmap`, and `:lmapclear` make such pairs without a file.

`langmap` (lmap) is for the other way around: a keyboard that types other letters gives commands. It has pairs, as in `aA,bB`, or two lists with a semicolon between them, as in `ab;AB`. With `langremap` (lrm) it also changes what mappings type.

### Indenting by the type of a file

The option `indentexpr` (inde) names a type of files whose rules the lines get: awk, cmake, css, dart, go, groovy, html, javascript, javascriptreact, json, jsonc, kotlin, less, lua, make, nginx, perl, php, python, rust, scala, scss, sh, sql, svg, swift, terraform, typescript, typescriptreact, vim, xml, yaml, zig, or zsh. A new line then gets its indent from what the lines above leave open, and a line gets another one when its first word or bracket ends a block. `Ctrl-F` in insert mode and `=` do the same for lines that are there. `:filet` indent on sets it for these types, and cindent for others that are like C. Any other value is an expression of the script language, as in Vim, whose value is the indent of the line `v:lnum`, and `-1` keeps the one that it has. `indentkeys` (indk) names the keys after which the expression is asked again, in the way of `cinkeys`.

### Indenting C code

With the option `cindent`, each new line of C code gets its indent as it is typed, and a line gets another one after a key that `cinkeys` names, such as `}`, `#`, a colon after a label, or the `e` of else. In insert mode `Ctrl-F`, which `cinkeys` names too, indents the line again. `cinwords` names the words that indent the next statement, and `cinscopedecls` those that divide a class. `cinoptions` changes the amounts, with a letter and a number of columns, or of shiftwidths with `s`, as in `cinoptions=:0,(0,l1`:

```
>  a statement in a block       e  after { at a line's end
n  a statement without braces   f  the { of a function
{  other opening braces         }  closing braces
^  the text of a function       :  case in a switch
=  a statement after case       l  align with case, not its statement
b  align break with case        g  public: in a class
h  a statement after public:    p  parameters in the old style
t  the type before a function   +  a line that goes on
c  a line of a comment          C  use c after the text of /* too
/  lines of comments            (  a line in parentheses
u  the same in inner ones       U  use ( and u where ( is first
w  align with (, not its text   W  a line after ( at a line's end
k  ( after if, for, and while   m  align ) with the first line
M  align ) with the last line   )  how many lines back ( can be
L  labels for goto              j  { in parentheses, as in Java
```

### Indenting Lisp

With the option `lisp`, a new line goes below the first argument of the list that is open, or two columns into it after a word of `lispwords` (lw), such as defun and let. Enter, `o`, `O`, and `cc` do so with autoindent, and `=` does it for lines that are there. With `expr:1` in `lispoptions` (lop), = asks indentexpr and not these rules. A `-` is part of a word then.

### Completing

`Ctrl-N` completes the word before the cursor with the next word that starts like it, and `Ctrl-P` with the one before. They look in the files that the option `complete` names. `Ctrl-X` and then another key completes something else: `Ctrl-L` a whole line, `Ctrl-F` the name of a file, `Ctrl-V` a word as on the command line, such as the name of a command or an option, `s` a word that is written right, `Ctrl-K` one of the files that `dictionary` (dict) names, or of the spelling with `spell` there, `Ctrl-T` one that stands on a line with the same word in a file of `thesaurus` (tsr), `Ctrl-]` a tag, `Ctrl-I` a word of this file and of those that it includes, `Ctrl-D` a macro that these define, and `Ctrl-N` or `Ctrl-P` a word of this file, after which `Ctrl-X Ctrl-N` goes on with the word that follows it there. `Ctrl-X Ctrl-Z` ends a completion.

`Ctrl-X Ctrl-U` asks the function that the option `completefunc` (cfu) names, and `Ctrl-X Ctrl-O` that of `omnifunc` (ofu). It is called twice: first with 1 and an empty text, for the column where the word starts, and then with 0 and the word, for a list of texts, or of dictionaries with `word`, `abbr`, `menu`, `kind`, and others. A script or a mapping can also call `complete()`. `thesaurusfunc` (tsrfu) names one for `Ctrl-X` `Ctrl-T`. What such a function gives as `info` shows beside the list, as the option completeopt says.

Where several fit, a list shows them. `Ctrl-N`, `Ctrl-P`, and the arrow keys go through it, Page Up and Page Down by almost a page of it. `Ctrl-Y` takes the word that is chosen, and `Ctrl-E` brings back what was typed. `Ctrl-L` adds a character of the word, and Backspace takes one away. Any other key takes the word and does what it always does.

`Ctrl-X Ctrl-E` and `Ctrl-X Ctrl-Y` scroll the text by a line.

## Folds

A fold is some lines that show as one while it is closed, with how many they are and the text of the first. Folds can be in other folds, and each window has its own. What makes them is the option `foldmethod` (fdm):

- `manual` is you, with the commands below. These folds are gone when the file is closed.
- `indent` is the indent of the lines, one level for each `shiftwidth`. A line that starts with a character of `foldignore` (fdi) and an empty one have the level of a line next to them.
- `marker` is markers in the text, {{{ and }}} or the two of `foldmarker` (fmr). A number after a marker is its level.
- `diff` is the lines that are the same in all texts that are compared, which [Comparing texts](#comparing-texts) explains.
- `expr` is the value of `foldexpr` (fde) for each line, `v:lnum`: a level, `=`, `a1`, `s1`, `>1`, `<1`, or `-1`.
- `syntax` is the blocks in braces of C, C++, Objective-C, Java, CSS, Go, Rust, TypeScript, and JSON, comments of several lines and what #if 0 takes away in the first five, lists in brackets in the last two, the sections of an INI file, and the items of your own rules with `fold`. A block that has no end, as while it is typed, makes no fold, and those in it do.

- **`zo`**, **`zc`**, **`za`**\
  Open the fold at the cursor, close it, or do what it needs of the two. `zO`, `zC`, and `zA` do so with all folds at the cursor. A count is how many levels.

- **`zv`**, **`zx`**, **`zX`**\
  Open as many folds as it takes to see the cursor. `zx` first makes all folds what `foldlevel` says, and `zX` does only that.

- **`zR`**, **`zM`**, **`zr`**, **`zm`**\
  Open all folds, close all, and open or close one more level. They set the option `foldlevel` (fdl): folds that are deeper are closed.

- **`zn`**, **`zN`**, **`zi`**\
  Show all lines and no folds, show the folds again, and change between the two. This is the option `foldenable` (fen).

- **`zj`**, **`zk`**, **`[z`**, **`]z`**\
  Go to the start of the next fold, to the end of the one before, and to the start and the end of this one.

- **`zf`**, **`zF`**\
  Make a closed fold of the lines that a motion crosses or that are selected, as in `zfap`, or of as many as the count. With markers, they are written into the text as `commentstring` (cms) has comments.

- **`zd`**, **`zD`**, **`zE`**\
  Delete the fold at the cursor, that with those in it, or all in the window. The lines stay, and markers go.

- **`:fold`**, **`:foldo`**, **`:foldc`**\
  Make a fold of the lines, and open or close the folds in them, with ! at all levels.

- **`:foldd COMMAND`**, **`:folddoc COMMAND`**\
  Run a command for each line that is in no closed fold, or for each that is in one.

A closed fold is one line for the other commands: `j` and `k` go over it, `dd`, `yy`, `>>`, and a selection of lines take all of it, `p` and `o` put text below it, and so do the commands of the command line, such as `:s` and `:d`. So do `h`, `b`, and the other motions within a line, forward and backward: a closed fold is deleted or changed as a whole. For a range of the command line this is settled once, before the command runs: its first line is the first of a closed fold, and its last line is the last of one. Within a fold that you open, or one line of it, they work as usual. A search, `u`, `%`, and moves in a line open the fold that they go into, as `foldopen` (fdo) says.

`foldlevelstart` (fdls) is the `foldlevel` for a file that is opened, `foldclose=all` (fcl) closes a fold when the cursor leaves it, `foldminlines` (fml) is how many lines a fold can have and still not close, and `foldnestmax` (fdn) how deep the folds by indent and by syntax can be. `foldcolumn` (fdc) is how many columns at the left show where folds start and end. `fillchars` has `fold:`, `foldopen:`, `foldclose:`, and `foldsep:` for what is after the text of a closed fold and in these columns. `foldtext` (fdt) is an expression for that text, with `v:foldstart`, `v:foldend`, `v:folddashes`, and `v:foldlevel`. The functions `foldlevel()`, `foldclosed()`, and `foldclosedend()` ask about a line, and `foldtext()` and `foldtextresult()` give the text.

## Windows and buffers

A buffer is a file that vi has read, with its marks and its undo. It has a number, and `:ls` lists them all. In that list `%` is the one in this window, `#` the one before it, which `Ctrl-^` goes to, `a` one that a window shows, `h` one that is hidden, `-` one that is read-only, and `+` one with changes. The option `hidden`, or `:hide` in front of a command, lets a text with changes wait without a window. Otherwise vi asks to save it first.

A window shows one buffer, and several can show the same one. Each has its own cursor, and its own values of `list`, `number`, `wrap`, and the other options that say how text is shown. Options such as `shiftwidth` belong to a buffer. `:set` changes the value here and the one for files that are opened later, `:setlocal` only the first, and `:setglobal` only the second.

Some options have a value for all files and can have another one for one file or one window: `autoread`, `backupcopy`, `completeopt`, `equalprg`, `fillchars`, `formatprg`, `keywordprg`, `listchars`, `path`, `scrolloff`, `showbreak`, `sidescrolloff`, `statusline`, `tagcase`, `tags`, `undolevels`, and `virtualedit`. `:setl` gives such a value of its own, `:set` takes it away and changes the one for all, and `:set OPTION<` takes it away too.

A terminal that is too small for all windows shows the one with the cursor, until there is room again. After `Q` the windows stay, and `:q` closes them one by one. `:cd` changes no file: a buffer with a relative name still saves where it did. `:lcd` goes to a folder only in this window, and `:tcd` in the windows of this page. A window that divides this one starts there too.

- **`Ctrl-W s`**, **`v`**, **`n`**, **`^`**\
  Divide the window into one above the other or side by side, or open one with an empty text or the file before.

- **`Ctrl-W h`**, **`j`**, **`k`**, **`l`**, **`w`**, **`W`**, **`t`**, **`b`**, **`p`**\
  Go to the window on the left, below, above, or on the right, to the next one or the one before, the first one, the last one, and the one where you were.

- **`Ctrl-W q`**, **`c`**, **`o`**\
  Leave the window, close it, or close all others. Leaving the last one leaves vi.

- **`Ctrl-W +`**, **`-`**, **`_`**, **`<`**, **`>`**, **`|`**, **`=`**\
  Make the window taller, shorter, or as tall as the count, narrower, wider, or as wide as the count, and give all windows the same size.

- **`Ctrl-W x`**, **`r`**, **`R`**, **`H`**, **`J`**, **`K`**, **`L`**\
  Exchange two windows, move them around, and move this one to an edge of the screen.

The second key can be typed with Ctrl too.

A tab page holds windows of its own, and all pages share the buffers. While there are several, the first line of the screen names them: how many windows a page has if there is more than one, `+` if a text in it has changes, and the name of the file with the cursor. The mouse can use these names. Closing the last window of a page closes the page.

- **`gt`**, **`gT`**, **`g Tab`**\
  Go to the next page, or to the one that the count names, go back by as many as the count, and go to the page where you were. They work after `Ctrl-W` too. `Ctrl-Page Down` is `gt`, and `Ctrl-Page Up` is `gT`.

- **`Ctrl-W :`**\
  Start a command line, as `:` does.

- **`Ctrl-W T`**\
  Move the window to a page of its own.

### The preview window

One window of a page can show something for a look while the cursor stays where it is. It is `previewheight` (pvh) lines tall, 12 at first.

- **`:ped[it] FILE`**, **`:pb[uffer] [N]`**, **`:ps[earch] PATTERN`**\
  Show a file there, as in `:pedit +/main prog.c`, a buffer, or the place of a word in this text and in the files that it includes.

- **`:pt[ag] NAME`**, **`Ctrl-W }`**, **`Ctrl-W g }`**\
  Show the definition of a name, or that of the word at the cursor. With g, a question comes where there are several, as `:ptjump` has it. `:ptselect`, `:ptnext`, `:ptprevious`, `:ptfirst`, and `:ptlast` go through them, and `:ppop` goes back.

- **`:pc[lose]`**, **`Ctrl-W z`**, **`Ctrl-W P`**\
  Close the window, and go to it. `:pclose!` also closes it with changes, which stay in a hidden buffer.

The option `previewwindow` (pvw) marks this window, and with `:setl` another one becomes it. `previewpopup` (pvp) shows a pop-up window in its place, as in `:set previewpopup=height:10,width:60`. Other parts are `highlight:` and a group of colors, and `border:off`.

## Lists of errors

A list has places in files, each with a line, a column, and a text, which come from the output of a compiler, from a search, or from a script. vi keeps the last ten lists for all windows, the quickfix lists, and ten more for each window, its location lists. The commands for these start with `l` where the others start with `c`: `:lnext` for `:cnext`, `:lopen` for `:copen`, and `:lmake`, `:lgrep`, and `:lvimgrep`. `:ltag` NAME makes one of all places of a tag.

- **`:make [ARGS]`**, **`:grep [ARGS]`**\
  Run the program of the option `makeprg` or `grepprg`, read what it prints into a new list, and go to the first error. With `!` the cursor stays. `:grepadd` adds to the list.

- **`:comp NAME`**\
  Set makeprg and errorformat for a compiler: bash, cargo, gcc, go, javac, perl, python, rustc, shellcheck, or tsc. With cargo and go, `:make build` and `:make test` run their commands of that name. A file compiler/NAME.vim in a folder of runtimepath goes first. Without a name the command lists them all, and with `!` it is for every text.

- **`:vimgrep /PATTERN/[g][j][f] FILE...`**\
  Search files for a pattern of vi, without a program. With `g` all matches of a line count, with `j` the cursor stays, and with `f` the letters of the pattern only have to come in that order. A number in front is how many matches are enough. `:vimgrepadd` adds to the list. `**` in a name is for all folders below. `:helpgrep` PATTERN searches the help.

- **`:cfile [FILE]`**, **`:cbuffer [N]`**, **`:cexpr EXPRESSION`**\
  Read a list from a file, which is that of the option `errorfile` without a name, from a buffer or some of its lines, or from a text or a list of lines. `:cgetfile`, `:cgetbuffer`, and `:cgetexpr` leave the cursor where it is, and `:caddfile`, `:caddbuffer`, and `:caddexpr` add to the list.

- **`:cc [N]`**, **`:cn`**, **`:cp`**, **`:cfir`**, **`:cla`**, **`:cnf`**, **`:cpf`**, **`:cNf`**\
  Go to an error by its number, to the next one, the one before, the first, or the last one, and to the first one of the next file or the last one of the file before. A number in front or behind says how many to pass. `:cbelow`, `:cabove`, `:cafter`, and `:cbefore` go to those that are next to the cursor.

- **`:cope [HEIGHT]`**, **`:ccl`**, **`:cw`**, **`:cbo`**\
  Open the window with the list, close it, open it only if there are errors, and go to its last line. In the window, Enter goes to the error in the line of the cursor, as a double click does, and `Ctrl-W Enter` shows it in a new window.

- **`:cl [FROM][`**, **`TO]`**\
  List the errors. With `!` the lines without a place show too. +N and `-N` count from the current one.

- **`:col [N]`**, **`:cnew [N]`**, **`:chi`**\
  Go back to an older list or on to a newer one, and show all of them.

- **`:cdo COMMAND`**, **`:cfdo COMMAND`**\
  Run a command at each error, or once in each file that has one: `:cdo s/old/new/ | update`.

The option `errorformat` says how a line of output looks, in patterns with a comma between them, where `%f` is the name of the file, `%l` the line, `%c` the column, and `%m` the text. The value from the start knows gcc, make with the folders that it enters and leaves, and others that write FILE:LINE:COLUMN: TEXT. All items of Vim are known: %b, %o, %e, %k, %n, %t, %r, %p, %v, %s, %#, and %\*, with the prefixes for messages of several lines, for names of files that hold for later lines, and for folders, %D and %X. `grepformat` is the same for `:grep`. `switchbuf` says which window shows the error.

The entries of a file that is open move with its lines while you edit it. A list that vi reads from a program or a file stays a text: nothing in it is run, whatever it says.

## Comparing texts

`vi -d OLD NEW` opens two files side by side, or three to eight, and shows where they differ. A second name that is a folder stands for the file of the first one's name in it. Lines that only one text has, lines that differ, and in these what differs have colors of their own. Rows of --- stand for lines that another text has more, so that what is the same is side by side. Lines that are the same are folded but for six around each change, the windows scroll together, and the cursors move together.

- **`[c`**, **`]c`**\
  Go to the start of the change before or behind the cursor. A number says how many to pass.

- **`do`**, **`dp`**\
  Get the change at the cursor from the other text, or put it there. With more than two texts, the number of the other buffer comes before it. `u` takes it back in the text that changed.

- **`:difft`**\
  Compare the text of this window with the others of this page that are compared. `:windo diffthis` does it for all.

- **`:diffs FILE`**, **`:vert diffs FILE`**\
  Open a file in a new window and compare it with this one. Without `:vert` the new window is above, unless `diffopt` has `vertical`.

- **`:diffp FILE`**\
  Open the text as the patch in FILE makes it, and compare it with this one. The option `patchexpr` can do it in another way. The new text counts as changed, so that `:q` does not lose it.

- **`:diffo`**\
  Compare this text no more, and with `!` none of this page. The options of the window are what they were before.

- **`:[RANGE]diffg [BUFFER]`**, **`:[RANGE]diffpu [BUFFER]`**\
  Get or put the changes in some lines, as in `:%diffget`, or the one at the cursor. BUFFER is the number of the other text or a part of its name. `:1,$+1diffget` also gets lines that are missing at the end.

- **`:dif[!]`**\
  Look at the texts again. This happens by itself when a text changes. With `!` vi looks first whether other programs have changed the files.

The option `diffopt` (dip) says how: `filler` shows the rows for missing lines, `context:N` leaves N lines open around a change, `foldcolumn:N` gives the fold column a width, `horizontal` and `vertical` say how windows open, and `closeoff` ends the comparison when only one of the windows is left, `hiddenoff` for a text that no window shows, and `followwrap` leaves wrap as it is. `icase`, `iblank`, `iwhite`, `iwhiteall`, and `iwhiteeol` leave out what the `-i`, `-B`, `-b`, `-w`, and `-Z` of [diff(1)](diff.md) do. `algorithm:NAME` is `myers`, `minimal`, `patience`, or `histogram`, `indent-heuristic` has a change start where a block of code does, and `linematch:N` puts lines beside those that are most like them in changes of up to N lines. `diffexpr` (dex) is an expression that finds the changes: it compares the files `v:fname_in` and `v:fname_new`, and writes a listing of diff to `v:fname_out`.

In a script, `&diff` says whether the text is compared, also in a vimrc for `vi -d`. The event DiffUpdated comes when the changes are known. `vimdiff` is the same as `vi -d`.

## Spelling

`:set spell` marks the words that no list has, those that need a capital at the start of a sentence, rare words, and words of another region, each with a color of its own. In a text with colors of its type, only comments and strings are looked at, and in prose all of it. The word that is being typed gets no mark.

- **`]s`**, **`[s`**\
  Go to the next word with a mark, or to the one before. `]S` and `[S` pass over rare words and those of other regions. `]r` and `[r` stop only at rare ones.

- **`z=`**\
  List words that may be meant, and put the one whose number is typed. With a count, as in `1z=`, that one is put without a question. `:spellr` does the same with all others of that word.

- **`zg`**, **`zw`**\
  Take the word at the cursor, or the selected text, as a good one or as a wrong one, and write that to the file of `spellfile`. With a count, as in `2zg`, it is the second one of its files. `zug` and `zuw` take it back.

- **`zG`**, **`zW`**\
  Do so until vi ends, without a file. `zuG` and `zuW` take it back.

- **`Ctrl-X s`**\
  While text is inserted, complete the wrong word before the cursor with what may be meant.

- **`:spe WORD`**, **`:spellw WORD`**, **`:spellra WORD`**, **`:spellu WORD`**\
  Take WORD as good, as wrong, or as rare, or take that back. With `!` this is only until vi ends.

- **`:spelld`**, **`:spelli`**\
  Show all words of the lists in a new window, or which lists are in use.

- **`:mksp[!] [-ascii] NAME FILE...`**\
  Put the lists FILE together in one, NAME.utf-8.spl. A FILE is a plain list, or a pair FILE.aff and FILE.dic, and two FILEs that end with `_us` and `_gb` are two regions.

The option `spelllang` (spl) names the languages, as in `en_us,de`. For each one vi reads LL.utf-8.spl of `:mkspell` in a folder spell/ of `runtimepath`, or else LL.dic and LL.aff in it or in a folder of the system: `~/.local/share/hunspell`, `/usr/local/share/hunspell`, `/usr/share/hunspell`, `/usr/share/myspell`, /opt/homebrew/share/hunspell, `~/Library/Spelling`, or /Library/Spelling. Those are the dictionaries of hunspell(1), which most systems have as a package, such as hunspell-en-us. Of `LL_XX.dic` each XX is a region. For English, `/usr/share/dict/american-english`, british-english, and canadian-english do as well. Words in LL.utf-8.add beside the list are added to it. If there is no list, `:set spell` says so.

`spellfile` (spf) names the files of `zg`, which end with `.add`. Without it, the first `zg` makes `~/.vim/spell/LL.utf-8.add`. Such a file has one word in a line, and `/!` behind it makes it wrong, `/?` rare, `/=` needs its case, and `/1` is only for the first region.

`spellcapcheck` (spc) is a pattern for the end of a sentence, and empty asks for no capitals. `spelloptions` (spo) can be `camel`, where each part of "ThisWord" is a word. `spellsuggest` (sps) says how `z=` finds its words: `best`, `double`, or `fast`, a number for how many, `timeout:MS`, `file:NAME` with lines such as `teh/the`, and `expr:EXPRESSION`. With `verbose` above 0, z= shows how far each word is from the wrong one. In rules of your own, `contains=@Spell` and `@NoSpell` say where words are looked at.

## Terminals

- **`:[COUNT]ter[minal] [OPTIONS] [COMMAND]`**\
  Run COMMAND, or the shell, in a new window that is a terminal of its own. The program gets the keys, and vi goes on beside it. COUNT is how many lines the window has, or columns after `:vert`. `++shell` has the shell look at COMMAND, `++curwin` takes the window with the cursor, `++hidden` shows none, `++rows=N` and `++cols=N` give the size, `++close` closes the window when the program ends, `++open` opens one then, `++eof=TEXT` is what the program gets at the end of a range that it reads, and `++kill=SIGNAL` says how `:q!` may end it. A line with a RANGE gives the program those lines.

These keys are for vi, and `termwinkey` (twk) can name another one than `Ctrl-W`:

- **`Ctrl-W :`**, **`Ctrl-W w`**, **`...`**\
  Type a command, go to another window, and whatever else `Ctrl-W` does.

- **`Ctrl-W N`**, **`Ctrl-\ Ctrl-N`**\
  Stop to look around: the screen and all that left it at the top is text, in which the cursor moves, searches, selects, and copies. `i` and `a` give the keys to the program again. The program runs on meanwhile.

- **`Ctrl-W`**, **`Ctrl-W .`**, **`Ctrl-W Ctrl-\`**, **`Ctrl-W Ctrl-C`**\
  Give the program what a register has, a `Ctrl-W`, or a `Ctrl-\`, and end it.

When the program ends, its text stays and can be changed like any other. `termwinscroll` (twsl) is how many lines that left the screen stay, 10,000 unless it says something else, and `termwinsize` (tws) sets the size: `24x80` for good, `24*80` as the least, with 0 for that of the window. `:tmap` and `:tnoremap` make mappings for the keys of the program. TerminalOpen and TerminalWinOpen come when a terminal starts. `:q` and `:qa` ask for a `!` while a program runs. The program finds `TERM=xterm-256color`, or xterm where vi shows few colors. It can change its colors and the name of its window, and it gets the mouse if it asks for it. A program can call a function of a script whose name starts with `Tapi_`, or open a file, with the sequence `ESC ] 51 ; JSON BEL`. The functions whose names start with `term_` are in [vimscript(5)](vimscript.5.md).

## Pop-up windows

Scripts show texts on top of the windows, as menus, questions, and notes, and mark parts of the text with properties, with which they can also show texts that are not in the file. The functions for both are in [vimscript(5)](vimscript.5.md).

With the mouse, a pop-up window can be moved at its border, made larger at its lower right corner, scrolled with the wheel or at its bar, and closed with the X, if the script allows it. `Ctrl-C` closes the one on top that takes keys.

## Menus

A menu has items, which type keys, and other menus. vi comes with none. There is no row of menus at the top, as in a terminal with Vim. What you make shows at the pointer, in the first line of a window, or below the command line.

- **`:me[nu] PATH KEYS`**\
  Make an item, as in `:menu File.Save :w<CR>`. A dot divides the names of PATH, and a dot or a blank in a name has a \\ in front. `&` is in front of the letter that picks it, text after `<Tab>` only shows, and a name with `-` at both ends is a line between others. A number in front, as in `:10.20menu`, says where it goes: 500 is usual, and smaller ones come first. `<silent>`, `<script>`, and `<special>` are as for `:map`, and `icon=FILE` shows nothing. Without KEYS the command lists what is there.

- **`:am`**, **`:nme`**, **`:vme`**, **`:xme`**, **`:sme`**, **`:ome`**, **`:ime`**, **`:cme`**, **`:tlm`**\
  Do so for all modes, for commands, for selections of both kinds or of one, after an operator, for inserting, for the command line, and for a terminal. `:menu` is for commands, selections, and operators, and `:menu!` for the other two. `:noremenu`, `:anoremenu`, and their relatives type the keys without mappings.

- **`:aun PATH`**, **`:unme PATH`**, **`:menu disable PATH`**, **`:menu enable PATH`**\
  Take an item or a whole menu away, or have it stay without being picked. `*` is all menus.

- **`:em[enu] [MODE] PATH`**\
  Do what an item says. Tab completes PATH. With a range, such as the one of a selection, it is the item for selections.

- **`:popu[p] NAME`**\
  Show a menu at the cursor, or with `!` at the pointer. The arrow keys and the mouse go through it, Enter or a click picks a row, and Escape or a click beside it closes it. In a function, a script, or an event, the commands after it run before the menu opens.

- **`:tm PATH TEXT`**, **`:tu PATH`**\
  Give an item a text that explains it, which only `:tmenu` lists, and take it away.

- **`:menut NAME OTHER`**\
  Show another name for NAME in menus that are made after that. `:menutrans clear` forgets all.

The right button shows the menu `PopUp` where the option `mousemodel` is `popup` or `popup_setpos`. Commands for the event MenuPopup run before it. It stays open when the button goes up where it went down, and with the button held, letting go over a row picks that. Items in `WinBar`, as in `:nnoremenu WinBar.Build :make<CR>`, show in the first line of this window, and a click does what they say. Some names at the top show nowhere: `ToolBar`, and those that start with `]`. With `wildmenu`, Tab after `:emenu` shows the names in a row, the down arrow goes into a menu, and the up arrow leaves it.

## The mouse

The terminal tells vi of the mouse where `mouse` has the letter for what vi does: `n` for commands, `v` for a selection, `i` for inserting, `c` for the command line, `r` for messages that wait for a key, and `a` for all of these. A user without a startup file has `a` in an xterm or a terminal like it, and `nvi` elsewhere. With a startup file `mouse` is empty until the file sets it, and the mouse is the terminal's own, as it is with Shift held in most terminals.

- **`Left button`**\
  A click moves the cursor there, also into another window. Dragging selects characters, and with Alt held it selects nothing. Two clicks select a word or a text in brackets, three a line, and four a block, and dragging then adds whole words, lines, or columns. After an operator such as `d`, a click is its motion. Ctrl with a click goes to the tag under the pointer. While you insert text, a click ends that change, as a cursor key does, and the next text starts where the click was.

- **`Right button`**\
  Extend the selection from the end that is nearer to the pointer, or select from the cursor to there. Alt makes it a block, Shift searches back for the word under the pointer, and Ctrl goes back from a tag. With another `mousemodel` it shows a menu, as [Menus](#menus) says.

- **`Middle button`**\
  Put the text of the unnamed register where the pointer is, as `gP` does. A count puts it that often. While you insert text, it goes in at the cursor.

- **`Wheel`**\
  Scroll the window under the pointer by three lines, or by a page with Shift or Ctrl. The other direction of the wheel scrolls sideways with `nowrap`. After an operator, Ctrl with the wheel is a motion over a page.

- **`Lines around windows`**\
  Dragging a status line or the line between two windows changes their size. The lowest status line changes `cmdheight`. A click there goes to the window above it or on its left.

- **`Names of pages`**\
  A click goes to the page, and dragging moves it. A click beside the names goes to the next page. Two clicks open a new page there, and `X` closes this one.

In a command line, a click moves the cursor. The clicks have names for `:map`, such as `<LeftMouse>`, `<2-LeftMouse>`, `<LeftDrag>`, `<LeftRelease>`, `<RightMouse>`, `<MiddleMouse>`, and `<ScrollWheelUp>`.

At the end, after `Ctrl-Z`, while a command of the shell or a filter runs, and when a signal ends vi, the terminal has its own mouse again. After SIGKILL it does not, and the command `reset` gives it back.

## Command line

A command takes the lines that a range names: `5`, `2,8`, `%` for all lines, `.` for this one, `$` for the last, `'a` for a mark, and `/PATTERN/` for a match, each with `+` and `-` to go further. If its first line is after its last one, vi asks whether to swap them: y does, and n runs nothing. In a `:g`, in a file that `:so` reads, and in a command given with `-c` or + it is an error, and `:sil` swaps them without a question. In an empty text, a range can name line 1, which is empty.

Tab completes a command, also one of your own, the name of a file, a folder, a buffer, a tag, a type of files, or an option, and what comes after `:!` and `:set` `OPTION=`. Where several fit, Tab and `Ctrl-N` go to the next one, Shift-Tab and `Ctrl-P` to the one before, `Ctrl-E` brings back what was typed, and any other key takes the name and does what it always does. With the option `wildmenu`, a row shows the names, the right and left arrows go through them, the down arrow goes into a folder, and the up arrow leaves it. `Ctrl-D` lists the names, `Ctrl-A` puts all of them on the line, and `Ctrl-L` what they have in common. Characters of a name that the command or the shell would act on get a \\ in front. After `:!`, `:r !`, and `:w !` nothing is completed inside quotation marks, and no name with a newline, because the shell would run what comes after it.

The up and down arrows go to earlier and later lines that start with what was typed, and `Ctrl-P` and `Ctrl-N` to all of them. Searches have a list of their own. `Ctrl-B` and `Ctrl-E` go to the start and the end of the line, and Shift with an arrow goes over a word. `Ctrl-W` and `Ctrl-U` erase a word and all before the cursor. `Ctrl-V` takes the next key as it is, or a character by its number. `Ctrl-R` and a register's name put its text there, and `Ctrl-R Ctrl-W`, `Ctrl-A`, `Ctrl-F`, and `Ctrl-L` the word, the text between blanks, the file's name, and the line at the cursor. These keys work in a search too, except for those that complete.

- **`:w`**, **`:w!`**, **`:w FILE`**, **`:w >>FILE`**, **`:w !COMMAND`**, **`:sav FILE`**, **`:up`**, **`:wq`**, **`:x`**, **`ZZ`**\
  Save, also over a read-only file, to another file, at the end of one that exists, or as the input of a command, save under a new name, save if something changed, and save and leave. A command's input is not a saved file. Without ! a text replaces a file only if all of it was read from that file or saved there. So only `:w!` writes it after `:f` with a name that exists, and after `:w` >> or a part of the text went there. Where another program has changed the file, each of these asks first, also with !: y writes over what it did, and n saves nothing. A file that you may not write takes `:w!`. If it is yours, it keeps its mode. If it is another user's, a file of your own takes its place where you may write in its folder, except for a file with several names and a symbolic link.

- **`:q`**, **`:q!`**, **`:qa`**, **`ZQ`**\
  Leave, and leave without saving.

- **`:cq`**, **`:N cq`**\
  Leave without saving with status 1, or N, so that the program that started vi, such as git, knows that you gave up.

- **`:e FILE`**, **`:e!`**, **`:e #`**, **`:r FILE`**, **`:r !COMMAND`**\
  Edit another file, read this one again, go back to the last file, and read a file or the output of a command into the text. `u` takes back `:e!`, in a text of up to 10000 lines.

- **`:checktime`**, **`:N checktime`**\
  Look whether another program has changed, removed, or replaced a file, or that of buffer N. vi does so by itself after `:!` and `:sh`, when it goes on after `Ctrl-Z`, and when a buffer that was hidden is shown. It asks what to do about a file that changed: `o` or Enter keeps the text here, `l` reads the file again with the encoding and the line ends it had, which `u` takes back, and `a` finds these out again, as for a new file. With the option `autoread` a text without changes is read again without a question.

- **`File names`**\
  Names can have the patterns `*`, `?`, `[abc]`, and `**`, and `%` and `#` with changes such as `%:h`, which [ex(1)](ex.md) describes under FILE NAMES.

- **`:n`**, **`:N`**, **`:fir`**, **`:la`**, **`:rew`**, **`:args`**\
  Go to the next file, the one before, the first one, or the last one, and list the files. `:args NAMES` makes a new list.

- **`:argl [NAMES]`**, **`:argg [NAMES]`**\
  Give this window a list of its own, or take the one that windows share again. `:wn` and `:wN` save this file first.

- **`:arga FILE`**, **`:arge FILE`**, **`:argd PATTERN`**, **`:argded`**, **`:argu N`**\
  Add files to that list after the one you are in, or after number N with `:Narga`, add one and go to it, take names off the list, also by number as in `:2,3argd`, take off names that are there twice, and go to number N.

- **`:ls`**, **`:b`**, **`:bn`**, **`:bp`**, **`:bf`**, **`:bl`**, **`:bm`**\
  List the buffers, and go to one by its number or a part of its name, the next one, the one before, the first one, the last one, or the next with changes. `:ls!` lists those that were deleted too.

- **`:bad FILE`**, **`:balt FILE`**, **`:bd`**, **`:bun`**, **`:bw`**\
  Add a file to the list, take a buffer off it, forget its text but keep it listed, and forget all of it. With ! they drop changes. They take numbers, names, and a range.

- **`:sp`**, **`:vs`**, **`:new`**, **`:vne`**, **`:sv`**, **`:sb`**\
  Divide the window, one above the other or side by side, and open the file that is named, with `:sv` read-only. `:vie` FILE opens it read-only in this window. `:new` and `:vne` start an empty text, and `:sb` shows a buffer. A count is the size. `:vert`, `:abo`, `:bel`, `:to`, and `:bo` in front say where the new window goes.

- **`:sn`**, **`:sN`**, **`:sa`**, **`:sfir`**, **`:sla`**, **`:sbn`**, **`:sbp`**, **`:sbf`**, **`:sbl`**, **`:sbm`**\
  Divide the window for a file of the argument list or for a buffer. These go where `:n`, `:N`, `:argu`, `:fir`, `:la`, `:bn`, `:bp`, `:bf`, `:bl`, and `:bm` go.

- **`:al`**, **`:ba`**, **`:unh`**\
  Show each file of the argument list, each buffer, or each buffer whose text is here in a window of its own, and close the other windows. A number, as in `:al` 3, is how many at most. `:vert al` puts them side by side, and `:tab al` gives each a page. Where there are as many pages as `tabpagemax` says, one more is made, and the files that are left share the last one.

- **`:dr FILE`**\
  Go to the window that shows a file, or open the file here. The files that are named become the argument list.

- **`:clo`**, **`:hid`**, **`:on`**, **`:res`**, **`:winc KEY`**\
  Close this window, close it and keep its text, close the others, set its height or with `:vert` its width, and do what `Ctrl-W KEY` does. `:clo!` and `:on!` drop nothing: a text with changes stays as a hidden buffer.

- **`:tabe FILE`**, **`:tabnew`**, **`:tab COMMAND`**\
  Open a file, or an empty text, on a new page after this one, and put the window that COMMAND opens on one, as in `:tab sp` and `:tab sb 2`. A number in front is the page that the new one comes after, 0 for the first place.

- **`:tabn`**, **`:tabp`**, **`:tabfir`**, **`:tabl`**, **`:tabm`**, **`:tabs`**\
  Go to the next page or to page N, back by N, to the first, and to the last, move the page after page N or by +N or `-N`, and list the pages with their windows.

- **`:tabc`**, **`:tabo`**\
  Close the page, and close all others. They take a page's number too. A text with changes that no other window shows is not closed, unless hidden is set. With ! it stays as a hidden buffer.

- **`:bufdo`**, **`:argdo`**, **`:windo`**, **`:tabdo`**\
  Run a command in each buffer, for each file that was named, in each window of this page, or on each page. A range names some of them by their numbers, as in `:2,4bufdo` or `:.,$argdo`. A `:s` that asks gets its answers in one before the next one's turn. Where the command fails, vi says so and goes on with the next one. It stops at a text with changes that it would have to leave, unless hidden is set. `:bufdo!` keeps such a text, and `:argdo!` loses its changes.

- **`:s/PATTERN/TEXT/FLAGS`**\
  Replace the first match in each line, or all of them with `g`. `c` asks before each: `y` replaces it, `n` does not, `a` replaces it and the rest, `l` replaces it and stops, and `q` stops. What comes after `|` runs when that is done. `i` and `I` ignore or respect case, `n` only counts, and `e` does not mind when nothing matches. `&` and `:&` repeat it.

- **`:g/PATTERN/COMMAND`**, **`:v/PATTERN/COMMAND`**\
  Run COMMAND on each line that matches, or on each that does not. A `:g` or `:v` in COMMAND looks at that line alone, so `:g/PATTERN/v/OTHER/d` deletes the lines that match PATTERN and not OTHER.

- **`:norm KEYS`**, **`:RANGE norm KEYS`**\
  Type KEYS as commands, once or on each line of the range. `:norm!` uses no mappings.

- **`:sor`**, **`:le`**, **`:ce`**, **`:ri`**, **`:ret`**\
  Sort lines, set their indent, center them, align them on the right, and change tabs to blanks or back. `:sort u` keeps one of equal lines, `n` sorts by number, `l` as the locale has it, and `!` reverses the order.

- **`:uni[q] [i][l][r][u] [/PATTERN/]`**\
  Delete lines that are like the one before them. `i` ignores case, and `l` asks the locale. `u` keeps only lines that are not repeated, and `!` only those that are. What comes after a match of PATTERN counts, or with `r` the match itself.

- **`:sil`**, **`:keepj`**, **`:keepp`**, **`:keepalt`**, **`:keepma`**, **`:lockm`**, **`:nos`**, **`:noa`**, **`:leg`**, **`:filt /PATTERN/`**, **`:verb`**\
  In front of another command: say nothing, note no jump, keep the last pattern, keep the file that `#` names, keep the marks in their rows, make no copy for `-r` of a file whose text is read, show only the lines that match of what `:p`, `:ls`, `:reg`, `:marks`, `:map`, `:set`, and `:mes` list, or with `:filt!` the others, and say where an option got its value, as in `:verb set ts?`. After `:sil`, `:uns` has a command speak all the same. `:noa` runs none of the commands of `:au`. `:keepma` and `:leg` run a command as it is: marks stay when lines pass through a command.

- **`:redir >FILE`**, **`:redir @a`**, **`:redir END`**\
  Keep what the next commands say in a file or a register too, and stop that. >> and `@A` add to what is there. When the file cannot be written, as on a full disk, vi says so and stops that. Vim says nothing. Vim keeps some notes twice, such as that of `:w`, and also what keys such as `u` say. vi keeps each note of a command once, and none of a key.

- **`:star`**, **`:startr`**, **`:startg`**, **`:stopi`**\
  Start to insert as `i` does, or with ! as `A`, replace as `R` or `gR`, and stop that, for a command that a key maps to.

- **`:as`**, **`:sw`**, **`:cle`**, **`:mod`**\
  Show the character at the cursor as `ga` does, name the copy that is kept for `-r`, forget the jumps of this window, and draw the screen again.

- **`:sm`**, **`:sno`**\
  Replace as `:s` does, with the option magic on, or off.

- **`:sl N`**, **`:sl Nm`**\
  Wait N seconds, or N thousandths, which `Ctrl-C` ends.

- **`:is[earch]`**, **`:il[ist]`**, **`:ij[ump]`**, **`:isp[lit]`**, **`:ds[earch]`**, **`:dli[st]`**, **`:dj[ump]`**, **`:dsp[lit]`**\
  Do what the keys `[i`, `[I`, `[ Ctrl-I`, and `Ctrl-W i` do, and those with d, for a word, or for a pattern between slashes: `:ilist /get_/`. A range names the lines of this text to look in, a number in front of the word is that of the match, and with `!` comments count too.

- **`:*COMMAND`**\
  Run a command for the lines that are selected, or were last: `:*s/a/b/`.

- **`:lan[guage] [KIND] [NAME]`**\
  Show or set the locale of `messages`, `ctype`, `time`, or `collate`, or of all of them. It is for the names of days in `strftime()`, for sorting with `l`, and for programs that run from here. The messages of vi are in English.

- **`:opt[ions]`**\
  Open a window with all options, their values, and a few words on each. Enter on a line with `:set` sets what it says.

- **`:int[ro]`**, **`:sync[bind]`**, **`:fix[del]`**\
  Show the first words of vi, put the windows with scrollbind at the same place again, and have the key Delete work where the terminal and the option `t_kb` disagree on it.

- **`:reg`**, **`:marks`**, **`:ju`**, **`:changes`**, **`:mes`**\
  List the registers, the marks, the jumps, the changes, and the messages so far.

- **`:d`**, **`:y`**, **`:pu`**, **`:ip`**, **`:co`**, **`:m`**, **`:j`**, **`:>`**, **`:<`**\
  Delete, copy to a register, put, put with the indent of this line, copy, move, join, and shift lines.

- **`:a`**, **`:i`**, **`:c`**\
  Add text after a line or in front of it, or put it in place of lines. The text is typed on the lines after the command, and a line with only a dot, or Escape, ends it. After a `|`, as in `:$a|TEXT`, the text is on the command line.

- **`:!COMMAND`**, **`:RANGE!COMMAND`**\
  Run a command, or pass lines through one.

- **`:map`**, **`:map!`**, **`:unmap`**, **`:ab`**, **`:una`**\
  Map keys in command mode or insert mode, and define abbreviations. `:nmap`, `:vmap`, `:omap`, `:imap`, and `:cmap` do so for one mode, as do `:xmap` and `:smap` for the two kinds of selections, `:noremap` and its relatives map to keys as they are without mappings, and `:mapc` forgets all. `<buffer>` in front of the keys makes a mapping for this file only, which goes before one for all files, `<unique>` refuses one that is there already, `<nowait>` with `<buffer>` waits for no longer one, and `<silent>` shows nothing of its command line. Special keys have names such as `<CR>`, `<Esc>`, `<Space>`, `<C-W>`, `<C-Left>`, `<F2>`, and `<Leader>`, which `:let mapleader` sets.

- **`:set OPTION`**, **`:set noOPTION`**, **`:set OPTION=VALUE`**, **`:set OPTION?`**\
  Change or show an option. `:set` shows the ones that were changed, `:set all` shows all, and `:set all&` gives them their usual values. `:setl` and `:setg` set the values that [Windows and buffers](#windows-and-buffers) explains.

- **`:find NAME`**, **`:sf NAME`**, **`:tabf NAME`**\
  Open a file from the folders of the option path here, in a new window, or on a new page.

- **`:e FOLDER`**, **`:Ex`**, **`:Sex`**, **`:Vex`**, **`:Tex`**\
  Show what is in a folder, as `vi FOLDER` does: the folders first, which end with a /, and then the files, both in the order of their bytes. Enter opens the file or the folder of a line, `-` goes up, and the keys that move and search do that here too. After a name, `*` is for a program, `@` and `-->` for a link, `|` for a pipe, and `=` for a socket. Enter opens no pipe, socket, or device. Nothing in the list can be changed, renamed, or deleted. `:Ex[plore]` takes the folder of this file, or the one that is named after it, `:Sex[plore]` and `:Vex[plore]` do that in a new window above or on the left, and `:Tex[plore]` on a new page.

- **`:tag NAME`**, **`:tag /PATTERN`**, **`:stag NAME`**, **`:pop`**, **`:tags`**, **`:tn`**, **`:tp`**, **`:tfirst`**, **`:tlast`**\
  Go to the definition of a tag, or of the first one that a pattern matches in any case, here or in a new window, go back, list the way back, and go through the definitions where there are several. Those in this file come first, and a name with the same case comes before the others.

- **`:ts NAME`**, **`:tj NAME`**, **`:sts NAME`**, **`:stj NAME`**\
  List the definitions of a tag or a pattern and ask for the number of one. With `:tj` the only one of a name needs no question, and `:sts` and `:stj` open a window for it. Without a name they take the last tag again, and `>` stands before the one that you are at. In the list, F is for a name with the same case, S for one that only its own file can use, and C for one in this file.

- **`:ol`**, **`:bro ol`**, **`:e #<N`**\
  List the files of earlier sessions with their numbers, do so and ask for one of them, and open the one with a number.

- **`:pre`**, **`:rec`**, **`:sh`**, **`:so`**, **`:noh`**, **`:undo`**, **`:red`**, **`:ear`**, **`:lat`**\
  Save the edits for `-r`, recover them, start a shell, run commands from a file, end the highlighting, undo, and redo. All that a command line did is one change, except that the answers to a `:s` that asks make one for each line.

- **`:conf COMMAND`**, **`:bro COMMAND`**\
  Run a command and ask, where it would fail for a text with changes or for a file that exists. `y` saves or replaces, `n` goes on without that, and `c`, or Escape, does not run the command. For several texts, `a` saves all, and `d` saves none. `:browse` runs a command as it is, except for `:ol`.

- **`:h`**, **`:h NAME`**, **`:helpc`**\
  Open the help in a window, at the top or at what it says of NAME, and close that window. NAME is a key, a command with a colon, an option in ', a function with (), or another word, and Tab completes it. In the help, `Ctrl-]` on a word between two bars goes to it, and `Ctrl-T` goes back. The option `helpheight` (hh) is the least height of the window. The help is what these manual pages say, in the words of vi and not of Vim, and to it belong the `.txt` files in the `doc` folders of `~/.vim` and of plug-ins, whose names `:helpt[ags] FOLDER`, or `:helpt ALL`, puts into the file `tags` beside them.

- **`:go N`**\
  Go to a byte of the text, as `go` does.

- **`:rv FILE`**, **`:wv FILE`**\
  Read a file of the kind that [Between sessions](#between-sessions) describes, or write it.

- **`:undoj`**\
  Make what follows one change with the last one, for `u`.

- **`:sil COMMAND`**, **`:sil! COMMAND`**\
  Run a command and show nothing that it says or prints. An error still shows, except with !, and then the rest of a script goes on.

- **`:his`**, **`:his /`**, **`:his a`**, **`:his : -5,`**\
  List the command lines, the searches, both, or only some of them, by their numbers or from the newest back.

- **`:redr`**, **`:redr!`**\
  Draw the screen now, or draw all of it again.

- **`:undol`**, **`:undo N`**, **`:ear`**, **`:lat`**, **`g-`**, **`g+`**\
  Changes that were undone stay as a branch when another change follows. `:undol` lists the ends of all branches. `:undo` N goes to the text after change N on any of them, and `:undo 0` to the text before all changes. `g-` and `g+` go through the states of the text in the order in which they were made, and so do `:ear` and `:lat`, which also take a time, such as `10s`, `5m`, `2h`, or `1d`, or with an `f` a number of times that the file was written.

`Ctrl-C` ends a search or a command that takes long. What it changed until then stays, and `u` takes it back.

Output that is longer than the screen stops at `-- More --`. The space bar shows the next page, `d` half of one, `Return` a line, `b`, `u`, and `k` go back, `G` goes to the end, and `q` leaves it. After the last line, any key goes back to the text, and `:` starts another command.

## Commands of startup files

A startup file, a file that `:so` reads, and the command line can have these commands too. So can they have those of the script language: `:let`, `:if`, `:for`, `:while`, `:function`, `:try`, `:echo`, `:execute`, and others, which [vimscript(5)](vimscript.5.md) explains with its expressions and functions.

- **`:au EVENT PATTERN COMMAND`**, **`:au!`**, **`:aug NAME`**, **`:aug END`**, **`:do EVENT`**, **`:doautoa EVENT`**\
  Run COMMAND each time that EVENT comes for a file whose name fits PATTERN, take such commands away, put those that follow into a group, and run them now, with `:doautoa` for each buffer. PATTERN is as for files, with commas between several, and `<buffer>` is this file. The events are listed below. `++once` runs a command one time, and `++nested` lets it lead to other events. BufWritePre and BufWritePost come only for a write of the whole text to a file. When a command for BufWritePre ends with `:throw`, nothing is written, and `:wq` and `:x` stay in vi. What a command for BufWritePost or BufReadPost changes counts as not saved. So vi stays when such a command changes a text that `:wq`, `:wn`, `:wqall`, or `autowriteall` just saved, or goes to another file or window, also after a `!`, which was for the text before that. A file that is left for another runs BufLeave, and with its window WinLeave. Then WinEnter, BufEnter, and BufWinEnter come, but for the first file BufWinEnter is before BufEnter. The options `eventignore` (ei) and, for one window, `eventignorewin` (eiw) name events whose commands do not run, and `all` stands for each of them.

- **`:com NAME COMMAND`**, **`:delc NAME`**, **`:comc`**\
  Make a command of your own, whose name starts with a capital letter, take it away, and take all away. In COMMAND, `<args>`, `<q-args>`, `<f-args>`, `<bang>`, `<count>`, `<line1>`, `<line2>`, `<range>`, `<reg>`, and `<mods>` stand for what was typed. In front of the name, `-nargs`, `-range`, `-count`, `-addr`, `-bang`, `-bar`, `-register`, `-buffer`, `-keepscript`, and `-complete` say what it takes. In `<f-args>` a backslash is in front of a blank that belongs to an argument. `-complete=WORD` is what Tab offers for its argument, such as `file`, `dir`, `buffer`, `command`, `function`, `help`, `option`, or `shellcmd`. With `custom,NAME` and `customlist,NAME` it is what a function gives: it is called with the start of the word, the line, and the place of the cursor, and has a text of lines, or a list.

- **`:filet on`**, **`:filet plugin indent on`**, **`:filet off`**, **`:setf TYPE`**\
  Find out the type of each file by its name, or by the first line of a script, and set the options `comments`, `formatoptions`, `textwidth`, and others that go with it, and with indent those of indentation. With plugin and indent the files for the type that PLUG-INS names come after them. Another type takes back what the first one set. The files `filetype.vim` and `ftdetect/*.vim` of these folders can tell more types. `:setf` says the type itself, if none is known yet.

- **`:fini`**, **`:ru FILE`**\
  Read no more of this file, and read a file below the folders of `runtimepath`, with ! each one of that name. The files that come with Vim are not here, and `:ru` for one of them does nothing.

- **`:colo NAME`**\
  Read the file colors/NAME.vim of these folders, or take one of vi's own. `:scripte` NAME says which encoding a script is in.

These events have commands of their own to run:

- for buffers and files, BufAdd, BufDelete, BufEnter, BufFilePre, BufFilePost, BufHidden, BufLeave, BufNew, BufNewFile, BufReadPre, BufRead, which is BufReadPost, BufReadCmd, BufUnload, BufWinEnter, BufWinLeave, BufWipeout, BufWritePre, which is BufWrite, BufWritePost, BufWriteCmd, FileType, FileReadPre, FileReadPost, FileReadCmd, FileWritePre, FileWritePost, FileWriteCmd, FileAppendPre, FileAppendPost, FileAppendCmd, FileChangedRO, and Syntax;
- for windows and pages, WinNew, WinNewPre, WinEnter, WinLeave, WinClosed, WinResized, WinScrolled, TerminalOpen, TerminalWinOpen, TabNew, TabEnter, TabLeave, TabClosed, and TabClosedPre;
- for the text and the cursor, CursorHold, CursorHoldI, CursorMoved, CursorMovedI, InsertEnter, InsertLeave, InsertLeavePre, InsertChange, InsertCharPre, ModeChanged, TextChanged, TextChangedI, TextChangedP, TextYankPost, CompleteChanged, CompleteDone, and CompleteDonePre;
- for the command line, CmdlineEnter, CmdlineLeave, CmdlineChanged, CursorMovedC, CmdwinEnter, CmdwinLeave, CmdUndefined, FuncUndefined, SourcePre, SourcePost, SourceCmd, ShellCmdPost, and ShellFilterPost;
- and for the editor, VimEnter, VimLeavePre, VimLeave, VimResized, VimSuspend, VimResume, QuitPre, ExitPre, DirChangedPre, DirChanged, OptionSet, ColorSchemePre, ColorScheme, SafeState, and `User NAME`, which comes only from `:do User NAME`.

An expression also stands in a mapping with `<expr>`, whose keys are its value, in `\=` at the start of a replacement of `:s`, in `:put =`, and in the register `=`, as in `"=` and `Ctrl-R` `=`. While vi looks for the value of a mapping or of a replacement, the text, the file, and the windows stay as they are, and a command that would change them is the error E565. The expressions of a status line and of the line of the pages can only read: they can set variables and run programs with `system()`, but a command or a function that would change the text, a file, an option, a mark, or a window is an error. In a mapping, `<SID>` is the `s:` of the file that made it, and `<Plug>` starts keys that nobody types.

Besides % and #, these names stand for something in `expand()`, in the name of a file, and in a command for the shell: `<cword>` and `<cWORD>` for the word at the cursor, `<cexpr>` for the name of a variable with what is in front of it, and `<cfile>` for the name of a file there. In a command for an event, `<afile>` is the file, `<abuf>` its number, and `<amatch>` its whole name, or for FileType the type. In a file that `:so` reads or that vi reads at the start, `<sfile>` and `<script>` are that file, for a command of an event they are the file that has it, and `<slnum>` and `<sflnum>` the line.

### Plug-ins

A plug-in is a folder with files of the script language. vi reads those of your own folders, and never one of the current folder or of another user:

- `~/.vim/plugin/` and the folders in it, at the start, after your settings
- `~/.vim/pack/ANY/start/NAME/`, a package, whose folders count as `~/.vim` does, so that unpacking a plug-in there installs it
- `~/.vim/after/plugin/`, last of all
- ftplugin/TYPE.vim, `ftplugin/TYPE_*.vim`, ftplugin/TYPE/, and indent/TYPE.vim in these folders, for each text of a type, if `:filet` has plugin or indent on
- autoload/NAME.vim, when a script calls a function `NAME#...`

`runtimepath` (rtp) and `packpath` (pp) name other folders than `~/.vim`. Nothing of this is read with `--clean`, `--noplugin`, or `:set noloadplugins` (lpl) in a startup file. A file that another user owns or can write is not read, and vi says so.

- **`:pa NAME`**, **`:packl`**\
  Read the plug-in in `~/.vim/pack/ANY/opt/NAME`, with ! only make its folders count, and read those of the start folders now.

Plug-ins that keep to what is here run as they do in Vim. [Limits](#limits) and [vimscript(5)](vimscript.5.md) name what some of them need and do not find. A key of your own for an operator is one like this, after which `gsip` sorts a paragraph:

```
function! SortText(kind) abort
  '[,']sort
endfunction
nnoremap <silent> gs :set operatorfunc=SortText<CR>g@
```

### Colors

Code of about 35 kinds is colored by what its words are, and so are messages, matches, and the other parts of the screen. The type of the file decides how, and without a startup file, or after `:syntax` on in one, the colors are on. The languages are those of shells, Python, C, C++, JSON, YAML, JavaScript, TypeScript, HTML, CSS, Markdown, make, CMake, Rust, Go, Java, SQL, Lua, awk, diffs, commit messages of Git, INI and other files of settings, those of systemd and nginx, Terraform, TOML, Dockerfiles, Vim scripts, Perl, Ruby, PHP, and the windows of `:copen` and `:lopen`. HTML has CSS and JavaScript in it, and PHP has HTML.

- **`:sy on`**, **`:sy enable`**, **`:sy off`**\
  Color the text by its type, or no longer. on gives the groups below the looks of the color scheme again, and enable leaves those that you gave them. `:set` `syntax=TYPE` colors one text as if it had another type, and `:set` `syntax=OFF` does not color it.

- **`:sy sync fromstart`**, **`:sy sync minlines=N`**\
  What is open at the start of the window, such as a long comment, is known from the start of the text, or in a place far down from some hundred lines above it. These say to read all of the text, or at least N lines.

- **`:sy keyword GROUP WORD...`**, **`:sy match GROUP /PATTERN/`**, **`:sy region GROUP start=/PATTERN/ end=/PATTERN/`**\
  Color these words, what fits PATTERN, or all from a start to the next end as `:hi` and `:hi` link have GROUP. The rules are for one text, and lie over the colors of its type. Of rules for the same place a keyword counts before the others, and else the last one. A region can have several starts and ends, and `skip=` for what is no end, and `\z(` and `\z1` carry a part of the start to its end. After a pattern, such as `/"/hs=s+1`, `ms`, `me`, `hs`, `he`, `rs`, `re`, and `lc` move where it counts from `s` or `e`, its start or its end. `matchgroup=OTHER` gives what the start and the end fit another group.

- **`contained`**, **`contains=GROUP,...`**, **`containedin=`**, **`nextgroup=`**\
  These in a rule say where it counts: only in another item, which items can be in it, in which it can be, and which come right after it, with `skipwhite`, `skipnl`, and `skipempty` after blanks, in the next line, or after empty lines. In place of groups they take ALL, ALLBUT, TOP, CONTAINED, a pattern of names, and `@CLUSTER`, a name for several groups from `:sy cluster CLUSTER contains=GROUP,...`. `transparent` shows the item as the one around it, `oneline` keeps a region in its line, `keepend` ends what is in a region with it, `extend` does not let that happen to an item, `excludenl` ends a region with a pattern for the end of the line, and `fold` makes a fold for `foldmethod=syntax`.

- **`:sy case ignore`**, **`:sy iskeyword SET`**, **`:sy include @CLUSTER FILE`**, **`:sy foldlevel minimum`**\
  Do not tell capitals from small letters in the rules that follow, have other characters in words for the rules, take the rules of a file into a cluster, and fold a line by the least of its levels.

- **`:sy`**, **`:sy list GROUP`**, **`:sy clear`**, **`:sy clear GROUP`**\
  List the rules of the text, or take them away. Rules for a type go into a file: `~/.vim/after/syntax/TYPE.vim` adds to the colors that vi has for the type, and `~/.vim/syntax/TYPE.vim` with `:let b:current_syntax = "TYPE"` stands in for them.

- **`conceal`**, **`cchar=C`**, **`concealends`**\
  These in a rule let the text of the item, or only the start and the end of a region, be hidden. `conceallevel` (cole) says how: 0 not at all, 1 with one character in place of each, which is C, that for `conceal` of listchars, or a blank, 2 only C, and 3 nothing. The line with the cursor shows all, but for the modes in `concealcursor` (cocu): `n`, `v`, `i`, and `c`. A match of the group Conceal hides text too: matchadd("Conceal", "->", 10, `-1`, {"conceal": "→"}).

- **`:hi`**, **`:hi GROUP`**\
  List how groups of words look, or one of them. The groups of code are Comment, Constant, String, Character, Number, Boolean, Float, Identifier, Function, Statement, Conditional, Repeat, Label, Operator, Keyword, Exception, PreProc, Include, Define, Macro, PreCondit, Type, StorageClass, Structure, Typedef, Special, SpecialChar, Tag, Delimiter, SpecialComment, Debug, Underlined, Error, and Todo. Those of the screen are, among others, Normal, LineNr, CursorLine, CursorLineNr, CursorColumn, ColorColumn, Search, IncSearch, CurSearch, MatchParen, Visual, StatusLine, StatusLineNC, TabLine, VertSplit, Pmenu, NonText, SpecialKey, SignColumn, ErrorMsg, WarningMsg, ModeMsg, MoreMsg, Question, Title, and Directory.

- **`:hi GROUP KEY=VALUE...`**\
  Give GROUP a look. `cterm` has attributes, bold, underline, reverse, italic, and others with commas between them, or NONE. `ctermfg` and `ctermbg` are the colors of the letters and behind them: a number from 0 to 255, a name such as DarkBlue, fg, bg, or NONE. `guifg` and `guibg` are the colors that `termguicolors` shows, by name or as #rrggbb. `term` is for a terminal without colors. With `:hi` default, GROUP gets the look only if it has none.

- **`:hi link GROUP OTHER`**, **`:hi! link GROUP OTHER`**, **`:hi clear GROUP`**, **`:hi clear`**\
  Let GROUP look like OTHER, with ! also if it has a look of its own, take the look of GROUP away, and give all groups their first looks.

- **`:colo NAME`**, **`:colo`**\
  Take a color scheme, or say which one this is. The schemes are default, desert, elflord, habamax, and slate, and those in `~/.vim/colors/NAME.vim`.

- **`:mat GROUP /PATTERN/`**, **`:2mat`**, **`:3mat`**, **`:mat none`**\
  Show what fits PATTERN in this window in the colors of GROUP. There are three of these at a time. In a script, matchadd("GROUP", "PATTERN", PRIORITY, ID) adds as many as you want and returns the number that matchdelete takes, and `clearmatches()` takes all away. A match with a priority above 0 lies over those of a search.

- **`:NoMatchParen`**, **`:DoMatchParen`**\
  Do not show the bracket that belongs to the one at the cursor, or show it again. `:let` `g:loaded_matchparen` = 1 in a startup file does the first too.

### Signs

A sign is a mark of one or two characters beside a line, with looks for the mark, the line, and its number.

- **`:sig define NAME text=>> texthl=GROUP linehl=GROUP numhl=GROUP culhl=GROUP`**\
  Describe the sign NAME: its characters, and the groups for them, for the whole line, for the number of the line, and for the characters while the cursor is in the line. `:sig undefine NAME` forgets it.

- **`:sig place ID line=N name=NAME [group=G] [priority=P] [file=FILE | buffer=B]`**\
  Put it beside a line of a text, under a number that you choose. Without a group it is a global one. Of several beside one line the one with the highest priority shows, which is 10 without a word of yours, and of equal ones the newest. Signs move with their lines as you edit.

- **`:sig unplace ID`**, **`:sig unplace * [group=G] [file=FILE]`**, **`:sig jump ID file=FILE`**\
  Take one away, or all, and go to one.

- **`:sig list`**, **`:sig place`**\
  List what signs there are, and where they are.

The option `signcolumn` says where they show. A script has `sign_define()`, `sign_place()`, and others: see [vimscript(5)](vimscript.5.md).

### Modelines

With the option `modeline`, a line such as `# vim: set ts=4 et:` among the first or the last lines of a file, as many as `modelines` says, sets options for that file. A file can come from anywhere, so only options on a list can be set there: arabic, autoindent, binary, bomb, breakindent, cindent, cinkeys, cinoptions, cinscopedecls, cinwords, colorcolumn, comments, commentstring, concealcursor, conceallevel, copyindent, cursorcolumn, cursorline, cursorlineopt, endoffile, expandtab, fileformat, filetype, fixendofline, foldcolumn, foldenable, foldignore, foldlevel, foldmarker, foldmethod, foldminlines, foldnestmax, formatlistpat, formatoptions, iminsert, imsearch, indentkeys, infercase, iskeyword, linebreak, lisp, lispoptions, list, matchpairs, modifiable, nrformats, number, numberwidth, preserveindent, quoteescape, readonly, relativenumber, rightleft, rightleftcmd, shiftwidth, shortname, signcolumn, smartindent, smoothscroll, softtabstop, spell, spellcapcheck, spelllang, spelloptions, suffixesadd, synmaxcol, syntax, tabstop, textwidth, varsofttabstop, vartabstop, wincolor, wrap, and wrapmargin. The name that syntax, filetype, wincolor, or spelllang gets can have no blank and no sign that means something in a command. Any other one is the error E520, or E992 where its value is an expression, such as foldexpr, and one that has no effect in vi and that all files share is passed over. Vim allows some more, among them `bufhidden`, `buftype`, `swapfile`, `undolevels`, and eventignorewin, with which a file could make vi forget your edits, or keep your autocommands from running.

## Line ends

A file with a carriage return and a newline at the end of every line, as Windows writes them, has the format dos. vi says \[dos] when it opens one, shows the text without the carriage returns, and saves every line with one. If only some lines have one, the format is unix, and each carriage return is text and shows as `^M`. The old format mac has a carriage return alone. `Ctrl-Z` at the end of a dos file is left out.

A command gets lines that end like those of the file. What it prints loses its carriage returns if every line ends with one and a newline. In a mac file, output that has only carriage returns becomes lines too, where Vim makes one long line of it. An edit that is recovered has the format that it had.

- **`:set ff=dos`**, **`:set ff=unix`**\
  Save the text in another format from now on. The option fileformat (ff) belongs to each buffer.

- **`:set noeol`**, **`:set nofixeol`**, **`:set bin`**\
  A file whose last line has no newline opens with \[noeol], and the option endofline (eol) is off. The newline is written all the same, unless fixendofline (fixeol) is off or binary (bin) is on. With bin every byte is text, nothing is converted, and textwidth, wrapmargin, and expandtab are off until nobin. A file that is read again with bin has its bytes as they are, whatever format or encoding it had, and ++ff and ++enc change nothing for it. Vim takes the carriage returns away with ++ff=dos. ++bin and ++nobin do that for one `:e`, or for one `:r` or `:w`.

## Encodings

The text is UTF-8 in the editor and on the screen in every locale, also in the C locale. A file that is not is converted when it opens, vi says \[converted], and `:w` writes it as it was.

- **`:set fencs=ucs-bom,utf-8,latin1`**\
  The encodings to try, in this order: ucs-bom, which is a mark at the start of the file, utf-8 or default, latin1, iso-8859-15, cp1252, utf-16, utf-16le, ucs-2, and ucs-2le. The first that fits the whole file is the one, and latin1 always fits. Without any that fits, vi says \[ILLEGAL BYTE in line N], keeps the bytes, and shows them as codes.

- **`:set fenc=latin1`**, **`:set bomb`**, **`:set nobomb`**\
  Save the text in another encoding from now on, and with a mark at the start or without one. A text with a character that the encoding lacks is not saved.

- **`:e ++enc=latin1`**, **`:w ++enc=utf-16le FILE`**\
  Read or write with an encoding, whatever fencs and fenc say. With ++bad=X a byte that is no character becomes an X, with ++bad=drop it goes away, and with ++bad=keep it stays, as it does without ++bad. Where bytes went away or became an X, readonly is on, so that only `:w!` puts the text in the place of the file.

- **`:e ++ff=dos`**, **`:w ++ff=dos FILE`**\
  Read or write a file in a format, whatever it looks like. ++ff comes before the file's name in `:r`, `:sp`, `:n`, and the other commands that open or save files too.

- **`:set ffs=unix,dos`**\
  The formats that vi looks for when it reads a file. With mac it finds such files too. The first is the one of a new file. With one name every file is read so, and with none each file has the value that `:setg` ff gives. With `-u` the option starts empty.

## Settings

Short names are in parentheses.

### Indentation

`autoindent` (ai), `copyindent` (ci), `preserveindent` (pi), `cindent` (cin), `cinkeys` (cink), `cinoptions` (cino), `cinscopedecls` (cinsd), `cinwords` (cinw), `equalprg` (ep), `expandtab` (et), `indentexpr` (inde), `lisp`, `lispoptions` (lop), `lispwords` (lw), `shiftround` (sr), `shiftwidth` (sw), `smartindent` (si), `smarttab` (sta), `softtabstop` (sts), `tabstop` (ts), `varsofttabstop` (vsts), and `vartabstop` (vts)

- `vartabstop` has the widths of the columns that tabs go to, one after the other, as in `:set vts=4,20,8`, and the last one goes on to the end of the line. `varsofttabstop` does so for the Tab key and Backspace. They come before tabstop and softtabstop, and `:ret` takes such a list too.

### Searching

`gdefault` (gd), `hlsearch` (hls), `ignorecase` (ic), `incsearch` (is), `magic`, `smartcase` (scs), and `wrapscan` (ws)

### Screen

`list`, `listchars` (lcs), `number` (nu), `numberwidth` (nuw), `relativenumber` (rnu), `report`, `ruler` (ru), `scroll` (scr), `scrolljump` (sj), `scrolloff` (so), `showcmd` (sc), `showmatch` (sm), `showmode` (smd), `signcolumn` (scl), `cursorline` (cul), `cursorlineopt` (culopt), `cursorcolumn` (cuc), `colorcolumn` (cc), `background` (bg), `termguicolors` (tgc), `t_Co`, `syntax` (syn), `synmaxcol` (smc), `conceallevel` (cole), `concealcursor` (cocu), `fillchars` (fcs), `title`, `titlestring`, `visualbell` (vb), `t_vb`, `more`, and `window`.

- `cursorline` underlines the line with the cursor, or gives it another background in most color schemes, and `cursorcolumn` does this for its column. `cursorlineopt` has it do so only for the `line`, only for the `number` in front of it, or for `both`.
- `colorcolumn=80,+1` colors columns, here the 80th and the one after `textwidth`.
- `background` is dark or light. The terminal is asked for it at the start.
- `termguicolors` shows the colors that guifg and guibg give, if the terminal has all of them. `t_Co` is how many others it has: 0, 8, or 256.
- `synmaxcol` is up to which column a long line is colored, and 0 is all of it, up to 10,000 bytes.
- `fillchars` has characters for the edges of windows and the rows below the text, as in `vert:|,eob:~`, and for folds.
- `matchpairs` (mps) has the characters that `%` and `showmatch` go between, as in `(:),<:>`, and `matchtime` (mat) is how many tenths of a second `showmatch` shows one.
- `scrolljump` is the least number of rows to scroll, or below 0 a percentage of the window.
- `title` puts the name of the file in the title of the terminal's window, if the terminal is one that can have a title. `titlestring` is what it is then, with the items of `statusline`.
- `signcolumn` has the two columns at the left for signs: `auto` only while the text has signs, `yes` always, `no` never, and `number` in place of the number of the line, if numbers show.
- `visualbell` flashes the screen for a beep, and not even that with an empty `t_vb`.
- With `nomore`, long output does not stop.

### Messages

`shortmess` (shm) has a letter for each thing that messages leave out or make shorter:

- `l` and `w` what is said of the size of a file and that it was written
- `i`, `m`, `n`, `r`, and `x` the words \[noeol], \[+], \[New], \[RO], and \[dos]
- `f` the place in the argument list
- `a` all of these
- `W` what follows the size when a file is written
- `F` what is said of a file that is opened
- `s` that a search went around the end of the text
- `S` which match of how many a search found
- `A` the question about a file that is open elsewhere.

The other letters of Vim change nothing.

### Moving the cursor

- `startofline` (sol) puts the cursor on the first text of a line after commands such as `G`, `Ctrl-D`, `dd`, and `:20`, and `nostartofline` keeps its column.
- `whichwrap` (ww) names the keys that go on to the next line or the one before: `b` and `s` for Backspace and the space bar, `h`, `l`, `<`, and `>` for the arrows, `~`, and `[` and `]` for the arrows while text is inserted.
- `virtualedit` (ve) is a list. With `onemore` the cursor can go to the place after the last character of a line. With `block` the corners of a selection of a block can be after the end of a line and inside a tab. Each line of its copy is as wide as the block then, and `c`, `r`, and `A` put blanks into a line that ends before the block.
- `tildeop` (top) makes `~` wait for a motion, as `g~` does.

### Saving

- `confirm` (cf) asks what to do about a text with changes where a command would fail, and whether to replace a file, as `:confirm` does for one command.
- `autowrite` (aw) saves a text with changes when `:n`, `Ctrl-^`, a tag, or `:!` leaves it, and `autowriteall` (awa) when any command does, such as `:e` and `:q`.
- `backup` (bk) keeps the file as it was before it is saved, with `backupext` (bex) after its name, in the first folder of `backupdir` (bdir) that takes it, where the dot is the folder of the file and two slashes at the end of a folder put the whole path in the copy's name. Without a copy nothing is saved, unless you say `:w!`. `backupskip` (bsk) has patterns of files that need none. The copy has the owner, the group, the permissions, and the access control list of the file, but it is never setuid or setgid. Where the copy cannot have the owner or the list, only who saves can read it, and a group that is not the file's may do no more than both the group and all others could.
- `writebackup` (wb), which is on at first, keeps such a copy only while a file is written in place, as `backupcopy` says, so that one whole version is always on the disk. The copy is on the disk before the first byte of the file changes, and goes once the new text is there. After a crash or a kill, the old text is in the file, or beside it in *NAME*\~, or in *NAME*\~.*NUMBER* if you have a file with that name. If the copy cannot be made, as on a full disk, nothing is saved, and `:w!` saves without one. If the disk fills up while the text is written, the old text comes back, and if it cannot, the message names the copy. With `nowritebackup` and `nobackup` there is no copy, and a crash in the middle of the writing can lose both texts. That is also so for the files of `backupskip`, which are those below `/tmp` at first. A new file in the place of the old one needs no copy.
- `backupcopy` (bkc) says how a file is saved. With `auto`, which it is at first, and with `no`, vi writes a new file with the owner, the group, the permissions, the access control list, and the extended attributes of the old one, and puts it in the old one's place, so that a file is never half written. `auto` writes into the old file where a new one could not be the same: when it is a link or has several names, when its owner, its list, or its attributes cannot be kept, or when the folder takes no new file. `yes` always writes into it, so that its links, attributes, and number in the file system stay. `breaksymlink` and `breakhardlink` put a file of its own in the place of a link.
- `autochdir` (acd) makes the folder of the file the current one, once the files and the commands of the command line are done.

### Keys

- `timeout` (to) and `timeoutlen` (tm) say how many thousandths of a second a key waits for the rest of a mapping, and `ttimeout` and `ttimeoutlen` (ttm) how long Escape waits for the rest of an arrow or another special key.
- `pastetoggle` (pt) is a key that turns `paste` on and off, such as `<F2>`.
- `mouse` is for what the mouse is used, as [The mouse](#the-mouse) says. `mousemodel` (mousem) says what the right button does: `extend` the selection, show a menu with `popup`, and move the cursor first with `popup_setpos`. With the last two, Alt and the left button extend the selection as a block.
- `mousetime` (mouset) is within how many thousandths of a second clicks count as one more.
- `ttymouse` (ttym) is how the terminal tells of the mouse: `sgr`, `urxvt`, or `xterm2` and `xterm`, which reach only 223 columns, and `xterm` only tells of clicks. vi sets it by the name of the terminal.

### Long lines

- `wrap` folds a line that is longer than the screen, and with `nowrap` the screen moves sideways, as `sidescroll` (ss) and `sidescrolloff` (siso) say.
- `linebreak` (lbr) folds at the characters of `breakat` (brk), and `showbreak` (sbr) is text that starts each row that continues a line.
- `breakindent` (bri) gives these rows the indent of their line. `breakindentopt` (briopt) moves it by `shift:N` columns, keeps `min:N` columns for the text, 20 at first, puts it at `column:N` for all lines, and with `sbr` has it come after showbreak.
- A last line that does not fit shows as rows of `@`, or in part with `display=lastline` or `truncate` (dy).

### Windows

`cmdheight` (ch), `cmdwinheight` (cwh), `cursorbind` (crb), `diff`, `diffexpr` (dex), `diffopt` (dip), `equalalways` (ea), `helpheight` (hh), `hidden` (hid), `laststatus` (ls), `patchexpr` (pex), `previewheight` (pvh), `previewpopup` (pvp), `previewwindow` (pvw), `rulerformat` (ruf), `scrollbind` (scb), `scrollopt` (sbo), `showtabline` (stal), `splitbelow` (sb), `splitright` (spr), `statusline` (stl), `switchbuf` (swb), `tabclose` (tcl), `tabline` (tal), `tabpagemax` (tpm), `termwinkey` (twk), `termwinscroll` (twsl), `termwinsize` (tws), `winfixbuf` (wfb), `winfixheight` (wfh), `winfixwidth` (wfw), `winheight` (wh), and `winwidth` (wiw).

- `winfixheight` and `winfixwidth` keep the size of a window when others come and go, and with `winfixbuf` it shows no other buffer unless the command has a !. A new window has none of the three, and not previewwindow.
- `tabclose` is where to go when a page closes: to the one on the left with `left`, or to the last one that was used with `uselast`.
- `laststatus=0` shows no status line for the last window, 1 one where there are several windows, and 2 always. `showtabline` does the same for the line with the names of the pages.
- `winheight` and `winwidth` are the least size of the window with the cursor, `cmdwinheight` is the height of the window of command lines, and `tabpagemax` how many pages `-p` and `:tab al` open.
- `cmdheight` is how many lines below the windows are for messages and the command line. Each page has its own.
- `switchbuf` has `:sb` and its relatives go to a window that shows the file already, on this page with `useopen`, and on any with `usetab`. The other words of Vim are for its lists of errors.
- The windows with `scrollbind` scroll together: up and down with `ver` in `scrollopt`, sideways with `hor`, and with `jump` they keep how far they are apart. In those with `cursorbind` the cursor moves together.
- [Comparing texts](#comparing-texts) explains `diff`, `diffexpr`, `diffopt`, and `patchexpr`.
- [Status line](#status-line) explains `statusline`, `rulerformat`, and `tabline`.

### Completing words

- `complete` (cpt) names where words come from: `.` is this text, `w` the other windows, `b`, `u`, and `U` the other buffers that are loaded, not loaded, and not listed, `i` this text and the files that it includes, `d` the macros that these define, `t` or `]` the tags, and `k` the files of `dictionary`. `kFILE` and `sFILE` are other files with words, or with the lines of a thesaurus, and `kspell` is the spelling.
- `completeopt` (cot) takes `menu`, `menuone`, `longest`, `noinsert`, and `noselect`. What is known of a word shows in the preview window with `preview`, and with `popup` in a pop-up window beside the list, which `popuphidden` leaves hidden until a script shows it. `completepopup` (cpp) says how that window looks, as in `height:10,width:60,highlight:Pmenu,border:off`, and with `align:menu` it stands at the top of the list and not at the word.
- `infercase` (inf) gives a word the case of what was typed, where `ignorecase` lets another one fit. `showfulltag` (sft) shows what a tag takes, from the line of its definition.
- `pumheight` (ph) and `pumwidth` (pw) are the greatest height and the least width of the list.

### Completing on the command line

- `wildmenu` (wmnu) shows the names in a row.
- `wildmode` (wim) has a part for each Tab with commas between them, and the last one goes on: `full` takes one name after the other, `longest` what all names start with, and `list` shows them all, as in `longest:full,full` or `list:longest`. `noselect` shows the row and takes no name yet.
- `wildchar` (wc) is the key instead of Tab, and `wildcharm` (wcm) the one that also works in a mapping.
- `wildignore` (wig) has patterns of names to leave out, such as `*.o,*/tmp/*`, here and where a pattern stands for files. With `wildignorecase` (wic) the case of names does not count.
- A file with an end of `suffixes` (su) comes last.

### Text

`beautify` (bf), `digraph` (dg), `edcompatible` (ed), `formatexpr` (fex), `formatprg` (fp), `joinspaces` (js), `nrformats` (nf), `paragraphs` (para), `paste`, `sections` (sect), `textwidth` (tw), and `wrapmargin` (wm)

- `iskeyword` (isk) has the characters of a word besides letters, as in `@,48-57,_,-`. `w`, `*`, `\<`, `Ctrl-N`, and abbreviations follow it. `isfname` (isf) has those of the name of a file in the same way, for gf, \<cfile>, and `\f` in a pattern.
- `formatexpr` is an expression that `gq` runs in the place of filling, for `v:count` lines from `v:lnum` on, and `includeexpr` (inex) one that makes another name of `v:fname` when `gf` finds no file.
- `comments` (com) has what comments start with, each part after its flags and a colon, as in `b:#,://`.
- `formatoptions` (fo) has letters for what happens to lines as they are typed and filled: `t` and `c` fill text and comments at textwidth, `r` and `o` go on with a comment after Enter and after `o`, `/` does so with // only where it starts the line, `q` lets gq fill comments, `n` keeps the indent of a numbered list, `2` takes the indent of the second line of a paragraph, `l` leaves lines alone that were long already, `1` breaks before a word of one letter, and `j` takes the marks of a comment away as lines are joined. With `w` a blank at the end of a line says that the paragraph goes on in the next one, `p` keeps a line whole at one space after a period, `v` breaks only at blanks that this insertion typed, `M` joins lines without a space next to a character after the first 256, and `B` without one between two of them.

### Undoing

- `undolevels` (ul) is how many changes can be undone. With 0 a second `u` takes the first one back, and with `-1` nothing can be undone and no text is kept for it.
- `undoreload` (ur) is the number of lines up to which `:e` of the same file can be undone, or `-1` for any number.
- `undofile` (udf) and `undodir` (udir) keep the changes for the next session, as [Between sessions](#between-sessions) explains.

### Files and commands

`autoprint` (ap), `autoread` (ar), `belloff` (bo), `binary` (bin), `bomb`, `bufhidden` (bh), `buflisted` (bl), `buftype` (bt), `directory` (dir), `endofline` (eol), `errorbells` (eb), `exrc`, `filetype` (ft), `fileencoding` (fenc), `fileencodings` (fencs), `fileformat` (ff), `fileformats` (ffs), `fixendofline` (fixeol), `modifiable` (ma), without which no text changes, `modeline` (ml), `modelines` (mls), `modified` (mod), which `:set` nomod turns off so that the text counts as saved, `write`, without which no file is written, `history` (hi), which is how many command lines and searches are kept, `keywordprg` (kp), `mesg`, `path` (pa), whose folders can have `*` for any folder in one and `**` for all folders below it, 30 deep or as deep as a number after the `**` says, `prompt`, `readonly` (ro), `redraw`, `remap`, `shell` (sh), `slowopen` (slow), `suffixesadd` (sua), which has endings that gf and `:find` try, `swapfile` (swf), `swapsync` (sws), `tagcase` (tc), which is `followic`, `ignore`, `match`, `smart`, or `followscs` and says when the case of a tag's name counts, `taglength` (tl), `tags` (tag), `term`, `terse`, `updatecount` (uc), `updatetime` (ut), `viminfo` (vi), `viminfofile` (vif), `warn`, and `writeany` (wa)

- `buftype` says that a text belongs to no file: with `nofile` and `nowrite` nobody is asked to save it and `:w` refuses it, and with `acwrite` a command for BufWriteCmd saves it. `bufhidden` says what becomes of a text that no window shows any more: `hide`, `unload`, `delete`, or `wipe`. Neither of them drops your edits: a text that came from a file, or was saved to one, is asked about whatever `buftype` says, and an edited text stays hidden after `:hide` whatever `bufhidden` says, until you save it or give it up with `!`. Only a text in no file goes at once, where `buftype` says that nobody saves it.
- `errorfile` (ef), `errorformat` (efm), `grepformat` (gfm), `grepprg` (gp), `makeef` (mef), `makeencoding` (menc), `makeprg` (mp), `quickfixtextfunc` (qftf), `shellpipe` (sp), and `switchbuf` (swb) are for the commands under [Lists of errors](#lists-of-errors). In makeprg and grepprg, `$*` stands for what is typed after the command, and `##` in makeef for a number.
- `tags` has names of files with commas between them. One that starts with `./` is in the folder of the text, and a `;` at the end, as in `./tags;`, looks in the folders above too.

### Settings that change nothing

A startup file that was written for Vim names options that mean nothing to vi. `:set` and `:let` take them without an error, and they have no effect. The two lists below have them all, and an option that no Vim knows is the error E518. The names of colors and keys of the terminal, `t_xx`, are taken in the same way, and only `t_Co` and `t_vb` mean something here. `key`, for encryption, is refused, so that nobody takes a file for encrypted.

These keep the value that they are given, so that a script finds it again, and exists("&OPTION") is 1 for them:

- **`Tags`**\
  tagfunc.

- **Running the shell**\
  shellcmdflag, shellquote, shellredir, shelltemp, shellxescape, shellxquote.

- **Completing words**\
  completefuzzycollect and completeitemalign.

- **Checking the spelling**\
  mkspellmem.

- **Editing text**\
  delcombine, formatlistpat, insertmode, isident, jumpoptions, quoteescape.

- **The screen**\
  aleph, highlight, isprint, messagesopt, redrawtime, showcmdloc, smoothscroll, titlelen, titleold, wincolor.

- **Windows and sessions**\
  cdhome, cdpath, cedit, eadirection.

- **Reading and writing files**\
  charconvert, cryptmethod, endoffile, fsync, helpfile, helplang, patchmode, shortname.

- **`Scripts`**\
  debug, findfunc, maxmapdepth, modelineexpr, verbosefile.

- **Letters of other languages**\
  allowrevins, arabic, arabicshape, casemap, imcmdline, imdisable, langmenu, revins, rightleft, rightleftcmd, termbidi.

- **The terminal, a desktop, and paper**\
  balloondelay, balloonevalterm, balloonexpr, guicursor, icon, iconstring, menuitems, printdevice, printencoding, printfont, printheader, printoptions, writedelay.

These are for other systems, for windows of a desktop, or for what Vim's own build in a terminal has only by name. For them exists("&OPTION") and exists("+OPTION") are 0, `:set OPTION?` answers with the error E519, and in an expression the value is 0 or empty, but for `&lines` and `&columns`, which are the size of the screen:

- **Files and the shell**\
  autoshelldir, completeslash, cscopepathcomp, cscopeprg, cscopequickfix, cscoperelative, cscopetag, cscopetagorder, cscopeverbose, osfiletype, shellslash, shelltype, textauto, textmode.

- **Other languages, for scripts and for typing**\
  altkeymap, fkmap, hkmap, hkmapp, imactivatefunc, imactivatekey, imstatusfunc, imstyle, luadll, maxcombine, maxmem, maxmemtot, mzquantum, mzschemedll, mzschemegcdll, perldll, pythondll, pythonhome, pythonthreedll, pythonthreehome, pyxversion, rubydll, tcldll.

- **The terminal and paper**\
  bioskey, columns, conskey, keyprotocol, lines, printexpr, printmbcharset, printmbfont, restorescreen, termwintype, ttybuiltin, ttyscroll, ttytype, weirdinvert, winptydll, xtermcodes.

- **Windows of a desktop**\
  antialias, ballooneval, browsedir, clipboard, guifont, guifontset, guifontwide, guiheadroom, guiligatures, guioptions, guipty, guitablabel, guitabtooltip, linespace, macatsui, mousefocus, mousehide, mousemoveevent, mouseshape, opendevice, renderoptions, scrollfocus, toolbar, toolbariconsize, winaltkeys.

These options have one value here, and another one is taken and changes nothing: `backspace` (indent,eol,start), `cpoptions` (aABceFs), `splitkeep` (cursor), `ambiwidth` (single), `termencoding` (utf-8), `regexpengine` (0), `wildoptions` (empty), `winminheight` and `winminwidth` (1), `emoji`, `esckeys`, `tagbsearch`, `tagrelative`, and `tagstack` (on), and `fileignorecase` (off). `:set OPTION?` shows it. Only `nocompatible` and `encoding=utf-8` say so when they get another value.

In the options that vi has, a word that Vim knows and that means nothing here is left out, and the others count: `insert` and `all` of `virtualedit`, `fuzzy`, `nosort`, and `preinsert` of `completeopt`, `uhex` of `display`, `list` of `breakindentopt`, `screenline` of `cursorlineopt`, `number` of `signcolumn`, `stl` and `stlnc` of `fillchars`, `conceal` of `listchars`, a folder with `;` of `path`, `lastused` of `wildmode`, the letters a, b, m, and ] of `formatoptions`, and the single bells of `belloff`, which can be empty or `all`.

`lazyredraw` and `ttyfast` can have any value, and it changes nothing that you see. `secure` changes nothing either, because an `.exrc` of another user is never read. `nrformats` takes only the kinds above.

## Status line

`statusline` is what the line below each window shows, or with `:setl` the line of one window. `rulerformat` is for the ruler, and `tabline` for the line of the pages. In `:set` a blank in them has a \\ in front, as in `:set` `stl=%f\` %m%=%l,%c\\ %P. Each takes text and these items:

- **`%f`**, **`%F`**, **`%t`**\
  The name of the file, its whole path, or the last part of it.

- **`%m`**, **`%M`**, **`%r`**, **`%R`**\
  \[+] where text is not saved and \[-] without modifiable, or the same as ,+ and ,-, and \[RO] or ,RO for a file that is only read.

- **`%l`**, **`%L`**, **`%c`**, **`%v`**, **`%V`**, **`%o`**, **`%O`**\
  The line, how many lines there are, the byte in the line, the column on the screen, `-COLUMN` if that is another number, and the byte in the text, in decimal or hexadecimal.

- **`%b`**, **`%B`**, **`%p`**, **`%P`**, **`%n`**, **`%a`**\
  The code of the character under the cursor in decimal or hexadecimal, the part of the text above the cursor in percent, the part above the window or Top, Bot, or All, the number of the buffer, and (2 of 3) for a file of the argument list.

- **`%y`**, **`%Y`**\
  The type of the file, as in \[python] or ,PYTHON.

- **`%h`**, **`%H`**, **`%w`**, **`%W`**\
  \[Help] or ,HLP in a window with help, and \[Preview] or ,PRV in one with the option previewwindow.

- **`%k`**\
  The name of the keymap that is on, or of `b:keymap_name`.

- **`%{EXPRESSION}`**, **`%!EXPRESSION`**\
  The value of an expression, as [Commands of startup files](#commands-of-startup-files) has them, or the whole line from one. It can change no text, file, window, or option, and read no key. What fails in it shows in `:messages`.

- **`%#GROUP#`**, **`%1*`**, **`%*`**\
  What follows has the colors of the group, those of the group User1 up to User9, or its usual ones.

- **`%=`**, **`%<`**, **`%%`**\
  The rest is at the right end. A line that is too long is cut here, and not at its start. A percent sign.

- **`%5l`**, **`%-5l`**, **`%05l`**, **`%.20f`**, **`%(...%)`**\
  An item with a least width, on the left of it, with zeros, with a greatest width, or some items as one, which go away if none of them has a value. A group such as %30(...%) at the start of `rulerformat` gives the ruler its width, which is 18 else.

## Files

- **`/etc/vim/vimrc`**, **`/etc/vim/vimrc.local`**\
  Settings for all users, which come first.

- **`~/.vimrc`**, **`~/.vim/vimrc`**, **`~/.config/vim/vimrc`**, **`~/.exrc`**\
  Your settings, one command on a line. The first that there is of these is read: the commands in the variable VIMINIT, the first two files, the third one, where the variable `XDG_CONFIG_HOME` can name another folder than `~/.config`, the commands in the variable EXINIT, and `~/.exrc`. Without any of them, vi has the settings of Debian's: incsearch, showcmd, wildmenu, `scrolloff=5`, `history=200`, `nrformats=bin,hex`, Q for gq, and a `Ctrl-U` that is a step of undo by itself. The variable `$MYVIMRC` has the name of the file, as in `:e $MYVIMRC`, and `$MYVIMDIR` its folder `~/.vim` or `~/.config/vim`.

- **`.exrc`**\
  With the option exrc, the one of the current directory runs too.

A file that belongs to another user, or that others can write, is refused. So is one that its group can write, unless the group has the number of the account and that account alone is in it, by the rules of [sshd(8)](sshd.md). Only root can read `/etc/gshadow`, so for everybody else vi looks for a password and members of the group in `/etc/group` alone. A line that vi cannot use gives one warning with its file and line, and the rest still run. After several, the message line has the first and their number, and vi starts without a key, where Vim shows all and asks for Enter. `:messages` lists the warnings. A comment starts with ", and a line that starts with \\ continues the one before, also in the text of `:append`. With `-u` it does not, until `:set` nocompatible.

- **`~/.vim`**, **`~/.vim/after`**\
  Folders with files that vi reads by itself, as Plug-ins says, and with `colors`, `compiler`, and `doc`.

- **`/var/tmp`**\
  A copy of the edits is kept here for `-r` while a file has changes that are not saved. The option directory names other folders with commas between them, as in `.,~/.vim/swap//,$HOME/tmp`, where the dot is the folder of the file. The first one that exists and that no other user can change is used, and else `/var/tmp` or `/tmp`. When none takes a copy, vi says so and goes on, and a signal that ends it leaves each unsaved text in ed.hup, as [ex(1)](ex.md) says under `-r`. noswapfile keeps none, nor does `updatecount=0`.

  Each key adds its change to the copy, also in the middle of an insertion, so `-r` has everything after vi was killed. In case the whole system stops, the copy goes to the disk after as many keys as updatecount says, 200 at first, and when no key was typed for updatetime, 4000 milliseconds at first. With an empty swapsync the system chooses when that is. A change of more than 8 KB right after another such one is added at these times too, and not at once.

  If an error in vi itself ends it, the copies of all texts are completed first, also with such changes. Then the terminal is as it was before, and vi names the error, the texts that have a copy, and those whose changes, or the last of them, could not be copied, as on a full disk. In a copy only what the last key or command did can be missing.

  The copy of a file over 1 MB has only the edits, and needs the file as it was. If another program changed it and vi stopped before the next key, `-r` puts the edits where their lines were, and says so. `:pre` makes a copy of all of the text.

## Files that are open elsewhere

When another vi or ex has a file open, or ended without saving its edits, vi shows who has it and asks before you go on: `o` or `Enter` opens it only to read it, `e` or `Escape` edits it, `r` takes the edits of the other one, and `q` or `a` goes back to where you were, or leaves with status 1 at the start. When that vi has ended, `d` deletes its edits. If several ended so, each has its own question, the newest first. After `q` the command that wanted the file has failed: the rest of its line and the next turns of `:argdo`, `:bufdo`, and `:windo` do not run, but the next line of a script and the next `-c` do, on the text that stayed. So answer `a` where they were meant for the file that did not open: after `a` nothing more runs. Keys of a mapping or of `:normal` that were still to come are dropped by each answer. Nothing is asked with `-R`, with noswapfile, or for a file that you cannot write. For this each vi keeps an empty, locked file whose name starts with `.bu-ex-open` beside the copies for `-r`.

## Sessions and views

A session is a script that brings the windows, the tab pages, and the files back, and a view does that for one window. They have commands of the script language, so that you can read and change them, and Vim reads those of vi, and vi those of Vim.

- **`:mks [FILE]`**\
  Write a session, to Session.vim if there is no name. `!` writes over a file that is there. `vi -S Session.vim` starts with it, and `:source` reads it later.\
  The option `sessionoptions` (ssop) has the words for what it holds: `blank` windows without a file, `buffers` files that no window shows, `curdir` the folder, or in its place `sesdir` that of the session, `folds`, `globals` variables with a capital at the start and a small letter, `help`, `localoptions` the options and mappings of windows and files, `options` all of them, `skiprtp` that but for runtimepath and packpath, `tabpages`, and `winsize`. Texts that are not saved are not in it.\
  With Session.vim, a file Sessionx.vim is read after it. The variable `v:this_session` has the name of the session, g:SessionLoad is there while it is read, and then the event SessionLoadPost comes.

- **`:mkvie [N]`**, **`:lo [N]`**\
  Write a view of the file in this window, and bring it back: its folds, options, mappings, and the place in it. Up to nine views have a number. They are in the folder of the option `viewdir` (vdir), and `viewoptions` (vop) has the words for what is in one: cursor, curdir, folds, and options. These two lines in a startup file do it for all C files:

  ```
  autocmd BufWinLeave *.c mkview
  autocmd BufWinEnter *.c silent! loadview
  ```

- **`:mkvie FILE`**\
  Write a view to a file, with the command that opens the file of the window. `:source` reads it.

- **`:mk [FILE]`**, **`:mkv [FILE]`**\
  Write the mappings, and the options that are not what they are at the start, to `.exrc` or to `.vimrc`.

## Between sessions

- **`~/.viminfo`**\
  The last command lines and searches, the registers, the last pattern and substitution, the jumps, the marks in files, and where the cursor was in each of them. vi reads the file at the start and writes it at the end, together with what another vi wrote there meanwhile. It has the form of Vim's, which can read it. Only you can read it. A file that does not start as Vim or vi writes it, or has other lines too, is not read or written. Root does not write to one through a link that another user made, unless that user owns the file too. `` `0 `` to `` `9 `` go to where the last sessions ended, `` `" `` to the place where the cursor was when this file was left, and `:ol` lists the files. `viminfofile` names another file.

  The option `viminfo` says what to keep, at first `'100,<50,s10,h`: the marks of 100 files, the first 50 lines of each register of up to 10 KB, and no highlighting of the last search at the start. Registers in the file that this session did not change stay whole. `:` and `/` with a number are for the command lines and the searches, which are as many as history says without them, `!` keeps the global variables whose names are in capitals, `f0` keeps no marks from file to file, `r/tmp` none for files in a folder, and `n` and a name at the end is the file. An empty value keeps nothing. With `-u` it is empty at first, and ex with `-s` keeps nothing.

- **`.NAME.vi.un~`**\
  With the option `undofile`, the changes of the file NAME, so that `u` goes on after it was closed and opened again. `undodir` names folders for it with commas between them, the first that there is counts, and the dot is the folder of the file. In another folder the name has the whole path with % in place of /. It is as open as the file, with its access control list, or only you can read it, so it also has what was deleted from the text. If another program has changed the text since, or somebody else owns the file, it is not used.

  Make the folder yourself, or in the startup file:

  ```
  set undodir=~/.vim/undo undofile
  if !isdirectory(&undodir)
    call mkdir(&undodir, "p", 0700)
  endif
  ```

## Limits

- In [Comparing texts](#comparing-texts), the changes of three or more texts can be split at other lines than in Vim where they touch each other, and `linematch` chooses another pair in a few cases where two fit equally well. After changes of the texts, a fold can be open where it is closed in Vim, and the other way around.
- What is missing of the script language is in the [Limits](#limits) of [vimscript(5)](vimscript.5.md), among it other languages.
- The plug-ins that come with Vim are not here, among them netrw, matchit, and vimball. The list of a folder is vi's own: it shows the files of this machine, and it does not sort them another way, rename them, or delete them.
- The help is that of vi, and has no names of Vim's chapters beyond the common ones. `:helpfind` and help in other languages are missing. `:packadd`, `:packloadall`, and `:runtime` are refused where `:sandbox` and modelines have their rules.
- The events of Vim that never come here are taken too: their commands wait, `:do` runs them, and exists("##EVENT") is 0. They are EncodingChanged, FileChangedShell, FileChangedShellPost, FilterReadPre, FilterReadPost, FilterWritePre, FilterWritePost, FocusGained, FocusLost, GUIEnter, GUIFailed, KeyInputPre, RemoteReply, SafeStateAgain, SpellFileMissing, StdinReadPre, StdinReadPost, SwapExists, TermChanged, TermResponse, TermResponseAll, and TextChangedT. An event that no Vim knows is the error E216.
- Some events come at other times than in Vim, or once more or less often: ModeChanged for keys such as `x`, those of the command line for `input()` and around q:, and FileType when a file is read again.
- In an error that nobody catches, the number in `<SNR>12_Name` can be another one than in Vim, and the functions that led there are not all named.
- About 200 types of files are known, and Vim knows more. A type sets only the options that are named above, and has no keys or commands of its own but those of your ftplugin files.
- Vim colors some hundred more kinds of files, among them XML and assembler. The schemes of Vim that are not named above are missing. Of its groups, those of single languages, such as cComment and pythonString, are not here, so that a look for one of them shows nowhere, and `:syntax` lists only your own rules. A rule that names such a group in `containedin` is taken into what vi has for it: a comment, a string, or the like. `:ownsyntax` is missing. `:hi` takes ctermul and ctermfont without an effect. Markdown shows the code in a block without the colors of its language, also with `g:markdown_fenced_languages`. An empty `:set` syntax= gives the colors of the type and not none.
- On code as it is written, of 100 letters 98 to 100 have the color that they have in Vim. These differ. In shell scripts: options such as `-n` and variables in some commands that are in others, signs in (( )), the word after = in test, patterns after == in \[\[ ]], and the names after alias. In CSS: all after transition, functions of grid, and commas and points in the numbers of a color. In SQL: the names of rights after GRANT. In TypeScript: names after a colon that stand for values of an object. In a makefile: variables in the later lines of a recipe. In Lua: an end or a bracket too many, which Vim marks as an error. In awk: a / after a name that divides it. In the configuration of nginx: words in a value that are names of directives too. In Perl: code in the text after \<\<. In PHP: names of classes with \\ in front. In Markdown: links to a name, and signs such as \* between blanks. In Rust, C++, YAML, TOML, Ruby, and a Dockerfile it is single words. A word that is not complete yet, or a text whose end is missing, can look different while it is typed.
- No line has colors after its first 10,000 bytes, also with a synmaxcol of 0, and nothing after them starts or ends a comment or a text for the lines below. A word that ends a text in a later line, as after \<\< in a shell script, counts only if it has no more than 255 bytes. Code that is more than 100 deep in other code has no colors, and neither has the rest of its line. A modeline can make synmaxcol smaller, and not larger, which vi leaves out without a word, because a file could make the editor slow with it. Vim takes any number there.
- Of other lists than `:hi`, only titles and texts of the file have colors, and the names of keys such as `^[` in them do not.
- The rules of indentexpr are vi's own. For what is common they give the indents of Vim, and they can give others for chains of calls, lists in YAML, pipes in a shell script, and cells of tables. In SQL, CMake, awk, and Terraform, what is in a block goes deeper than its first line however deep that is. In a makefile, = leaves every line as it is. Below a rule, a typed line with one target before the colon loses the tab, as in test:, and so does one that only make knows, such as X = 1, X := 1, ifeq, and include. Vim leaves most of them the tab, and make takes them for commands of the rule above then. What can be a command of a shell keeps its tab: curl `http://x`, `X=1`, X+=1, several targets before a colon, and an else or endif without an ifeq above. `Ctrl-D` takes the tab away. `=` leaves each line of YAML and Python in the block that it is in, where Vim can change what the file says. An entry at the top level of a YAML file that would say something else with new indents, or that vi cannot read for certain, keeps those that it has. In Java, a line that starts with throws, extends, or implements can too. A type that is not named under indentexpr, and is not like C, keeps the indent of the line above, also where Vim has rules for it.
- In all languages with rules of indentexpr, and in C++, Java, C#, Lisp, and TOML, a line that starts within a string, a text that ends with a word, as after \<\< or python3 \<\<, or a comment in brackets such as /\* or #\[==\[ keeps its blanks byte for byte, and so does the line that ends it where blanks in front count. Vim moves most of them, which changes what the text says. The code of a function between two `$$` in SQL is such a text too. In a comment of /\* \*/, a line that starts with a \* goes along with the first line. In C, C++, Java, and C#, all lines of such a comment move as in Vim. In C, a string that goes on after a \\ at the end of its line moves as in Vim. A text has to end: where no end is found up to the end of the file, what looked like its start is taken for code, and the lines after it get their indents. While you type, a text that began in the last 50 lines needs no end yet. In SQL, a backslash in a string is a character or takes the next one, by what gives a statement whose strings end, and a comment can have others in it. A line of more than 10,000 bytes keeps its indent too.
- `Ctrl-W` T, q:, and `:sball` run fewer or other events than in Vim.
- When a timer changes the text while `:s` with c waits for an answer, the question ends with the next key, and vi says so. `win_execute()` cannot open the window of q:.
- A file for undo is not in the format of Vim, whose name for it is another one. `:wundo` and `:rundo` are missing. After such a file was read, `U` takes nothing back.
- viminfo refuses `%`, which keeps the list of buffers. What Vim has in its file for it stays there. The older name `"` of its part `<` is one here too, where Vim takes the rest for a comment.
- Vim drops what a command for BufWritePost or BufReadPost changed when it closes the file, and vi asks for `:q!` as for all changes. After a command for BufWritePre that goes to another folder, a name given to `:w` is still that of a file in the folder where it was typed, and in Vim it is in the new one. If such a command goes to another file, nothing is written, and if it sets readonly, `:w` needs a !.
- These commands of Vim are missing too, and a line fails at one: `:hardcopy`, for which `:w !lp` prints a text, and `:winpos` and `:winsize`, which only a window of a desktop has.
- Menus, keymaps, and lists of words of Vim's own do not come with vi. A menu that is taller than the screen shows as many rows as fit. The pairs of a keymap do not hold for the answer to `input()`.
- Of the options of Vim, `-C`, `-g`, `-l`, `-T`, `-V`, `-x`, `-y`, `--log`, `--remote`, and `--startuptime` are refused.
- These parts of Vim are not here: encryption, and commands from another vi, as with `--remote`.
- In a terminal, some keys with Ctrl, Alt, or Shift send the program another sequence than in Vim. With several windows for one terminal, it has the size of the smallest. A pop-up window can show a terminal, whose keys then come from `term_sendkeys()` or a filter alone.
- A pop-up window with a wrong option closes with the error. One in the middle that is larger than the screen is cut at its edges.
- A file that you may not read ends vi at the start with a message, and `:e` and `:n` then keep the text that is shown. Vim opens an empty text with the name of the file.
- Shift with the left button scrolls by a page, as Vim 9.1 does in a terminal, and not as Vim's manual says. vi knows no reports of the terminals of before xterm.
- An operator does nothing where a click after it goes to another window or page, or where there is no text. Vim then works on the other text, or from where the last motion went. Shift with the wheel only stops the operator, where Vim takes a page.
- Where `Ctrl-V` waits for a key, the mouse only stops the waiting, and Vim types the bytes of its report. A terminal that pauses for longer than ttimeoutlen right after Escape or `ESC [`, before the rest of a report, types that rest as commands, as in Vim. Later pauses do no harm.
- Text that is typed after the middle button put a selection there in insert mode is undone apart from it, and in Vim with it. A macro that was recorded with clicks has other bytes for them in its register than Vim's.
- Without rules of your own, folds of `foldmethod=syntax` are only for the types of files that [Folds](#folds) names, and in C an #if 1 and the lines after the #else of an #if 0 make none. When lines change, folds by indent, expressions, and markers are always what `zx` would make them, where Vim can keep what they were until then, also after `u`, `:g`, and `:m`. Scrolling counts a closed fold of one line as one row, also where that line would take several. In foldtext, line(".") is the line of the cursor.
- With a closed fold, `db`, `dh`, `X`, `d0`, and `d$` at the end of a line take the whole of it, as Vim's help says and as `dw` does, where Vim takes only the characters. `:foldd` and `:folddoc` with an address take the lines that it names, and Vim widens them to a closed fold. A number of a line that is too large for vi is the error "Number out of range". With `foldexpr`, a level of `-1` in the last lines is that of the line before them, where Vim drops their fold. After `:m`, `>>`, or `u` changed where folds by indent start and end, another one of them can be closed than in Vim. In syntax folds, Vim has a fold for a block of Objective-C in \[ ], for a JSX element, and for `var ( )` in one line, and lets some blocks go on to the end of the file, which vi never does. A buffer that comes back into a window has its folds as `foldlevel` says.
- The keys after `Ctrl-W` that are not named above are refused. Ctrl-Page Up and Ctrl-Page Down do nothing while text is inserted.
- winminheight and winminwidth are 1. Where windows that keep their size leave too little room for all, another one of them can give way than in Vim. The line of the pages follows the cursor, where Vim draws it again only now and then.
- `u` after `p` over a selection brings back the selection of that time for `gv`. Vim does so for every change.
- incsearch shows no match for the pattern of `:s` and `:g`. After `Ctrl-G` or `Ctrl-T` has gone around the end of the text, no note says so. Tab completes no mappings, and no commands that vi does not have. A line that is longer than the screen moves sideways, where Vim folds it. A list of names that is longer than the screen shows its end.
- wildignore has no {A,B}: write a pattern for each. Where wildignore leaves no file, `:e` says so, and Vim says nothing. `:his` lists no expressions, answers, or commands of a debugger.
- The lists of words that Vim's own `:mkspell` writes, and those that come with Vim, are files of its own kind, which vi does not read, and the other way around: give the same `.dic` and `.aff` to both. `:mkspell` shows no counts of memory, a file `.add` needs no `.add.spl` beside it, and `:spelldump!` shows no counts. For a long word, `z=` takes about a tenth of a second. Of words that are as far from the wrong one as each other, another can come first than in Vim. `:ownsyntax` is missing.
- In completion, a tag whose pattern does not start with ^ has no more to show with showfulltag.
- The registers "+ and "\* are missing, and each says so. After the question of `:ts`, an error shows with the text and not below the list. gf opens no address of the web and no folder, and gd knows the comments of C and of common scripts, whatever the file is.
- In the window of command lines, Tab completes nothing. ZZ closes it.
- cinoptions refuses the letters i, J, N, E, P, \*, and #. = and cindent can give another indent than Vim to a line after a JavaScript object, in a macro of several lines that opens more than it closes, and after a case with a conditional expression.
- With linebreak and showbreak both set, a row next to a tab can end a word earlier or later than in Vim.
- Only vi asks about a file that is open elsewhere, and only about one that it opens in the window with the cursor. ex does not ask, and `:w` to such a file does not either. An editor of another kind is not known, but the one that saves last is told that the file has changed.
- `:g` cannot run `:so` and `:e`. In an empty text, `:>`, :\<, and `:center` are no change that has to be saved, and in Vim they are. `:sil!` norm stops where one of its commands fails, and Vim goes on with the next. The text of `:append`, `:insert`, and `:change` gets no indentation of its own on the command line, and one that comes after another command and a |, as in `:2ka|a`, takes its text only from after a second one. A " in text after a | is kept, where Vim drops it and the rest.
- A number in front of `:clo`, `:hid`, `:on`, and `:q` can only be the one of the window with the cursor. After Q, `:sp` and the other commands that open a window are refused, and the lines that it writes stay on the terminal and not on the screen of vi.
- A string that goes on after a \\ at the end of a line is one string for %, however many lines it has.
- A mapping that maps to itself stops after 32 steps.
- The options of Vim that are not here are in the lists of Settings that change nothing. The backup of a file is always a copy of it, and in Vim it can be the old file itself or the link to it. On FreeBSD vi does not see access control lists, and a copy or a new file has none. `:setl ul?` shows the value for all while the file has none of its own, where Vim shows `-123456`.
- `t_vb` can only be empty or what it is. Signs have no icons. With ttimeoutlen below 0, Escape waits a tenth of a second, and not as long as timeoutlen.
- After the answer to a question of confirm, no key has to be pressed to go on. `:only` does not ask, and `:confirm` for a text without a name says that it has none, where Vim saves it in a file called Untitled. A message that is longer than the screen is cut in the middle, also without the letter T in shortmess.
- Encodings other than those that [Encodings](#encodings) names are refused, and so is ++edit for `:r`. Where bytes are no characters, Vim shows ? and makes the file read-only, and where a character does not fit the encoding, it writes another one and says so. vi keeps the bytes, and it does not save such a character. A character that takes the place of a line's end in the format mac shows as `^M`.
- A count is at most 100000, except before a command that goes to a line or a column or takes whole lines, such as G, j, and dd. A command that would make more than 1 GiB of text is refused.
- Control characters show as `^[`, and U+0080 to U+009F and bytes that are not UTF-8 as \<9b>, in the text and in messages. Text cannot change the terminal.
- A command that lines pass through, or that `:w` gives them to, gets them as UTF-8, and Vim gives it the bytes of the file's encoding. What a command prints is taken as UTF-8 wherever it can be that, whatever comes first in fileencodings, so that lines come back as they were.
- When a command that lines pass through fails, the lines stay as they were. Vim replaces them with what the command wrote.

In a few places vi does what the text shows and Vim does not:

- A text object that extends a selection can take a different amount of text at the start and the end of the file, and with a count at empty lines.
- A case operator changes nothing when its motion goes nowhere. Vim changes a character.
- U does nothing after a change that left the line as it was.
- Repeating the change of a selection that \$ extended takes the rest of each line. Vim takes as many characters as the first time.
- A block keeps the columns that the screen shows after O, across tabs, and across wide characters.
- A repeated J joins as many lines as its count asks for, also after one that reached the end of the text.
- In the format mac, a filter that changes nothing leaves the bytes of the text as they were.
- A line that starts with U+FEFF keeps it when it passes through a command. Vim drops it.
- With smartindent, text from a register is not indented again.

## Related

[ex(1)](ex.md), [view(1)](view.md), [ed(1)](ed.md), [nano(1)](nano.md), [vimscript(5)](vimscript.5.md)

[Manual page](../../userland/man/pages/man1/vi.1) · [All commands](README.md)
