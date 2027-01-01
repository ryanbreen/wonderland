<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/less.1. Do not edit it by hand. -->

# less

Page through text and follow growing files.

Compared with **GNU less 668**, the version in Debian 13, in 179 of its [185 test cases](../../userland/less/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Key bindings](#key-bindings) · [Environment](#environment) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Look at a table with its first line in view, and shift it with the arrow keys.

```sh
less -S --header=1 table.txt
```

Follow a log, also after it is replaced.

```sh
less --follow-name +F /var/log/messages
```

Keep some options for every session.

```
export LESS='-R -i -M'
```

## Usage

```
less [OPTION]... [+COMMAND] [FILE]...
```

Show each FILE, or what comes in through a pipe, a screen at a time. Press Space to go on, b to go back, q to leave, and h for a page with every command and option. less starts at once on long text, and reads the rest of a pipe while the first screen shows.

Options come before the first FILE. What follows it is taken as a file name. A `-` stands for standard input. Options in the LESS variable come first, and need no dash.

Without `-R`, control characters show as `^X` and ESC, U+0080 to U+009F as \<U+009B>, and bytes that are not UTF-8 as \<FF>. So do the names of files in messages. Text cannot change the terminal.

When standard output is not a terminal, less copies the files to it.

## Options

### Moving and searching

- **`-a`**, **`--search-skip-screen`**\
  Search from the line after the screen. `-A` searches from the line after the target line.

- **`-h N`**, **`--max-back-scroll=N`**\
  Draw the screen again instead of scrolling back more than N lines. `-y` *N*, `--max-forw-scroll=N` does so forward.

- **`-i`**, **`--ignore-case`**\
  Ignore case, unless the pattern has a capital letter. `-I` ignores it always.

- **`-j N`**, **`--jump-target=N`**\
  Show a match, a mark, or a line that was asked for on line N of the screen. A negative N counts from the bottom, and .5 is the middle.

- **`-p PATTERN`**, **`--pattern=PATTERN`**\
  Start at the first match.

- **`-z N`**, **`--window=N`**\
  Scroll by N lines, or by N less than a screen if N is negative.

- **`-# N`**, **`--shift=N`**\
  Shift by N columns, or by a part of the screen such as .5.

- **`--incsearch`**\
  Search while the pattern is typed.

- **`--match-shift=N`**\
  Leave N columns before a match that a shift brings into view, or a part of the screen. Half a screen is usual.

- **`--search-options=LETTERS`**\
  Start every search with these: E, F, K, N, R, and W stand for the control keys above.

- **`--no-histdups`**\
  Keep a pattern once among the earlier ones.

- **`--save-marks`**\
  Keep the marks for the next time, in the history file.

- **`--mouse`**\
  Scroll with the wheel of the mouse. A click with the left button sets the mark #, and one with the right button goes back to it. `--MOUSE` turns the direction of the wheel around, and `--wheel-lines=N` sets how many lines it moves. Without these options a click does nothing, and the wheel scrolls where another program left the reports of the mouse on.

- **`+COMMAND`**\
  Run a command at the start. `+G` starts at the end, `+F` follows the file, `+N` starts at line N, and `+/PATTERN` at a match. `++` does so for every file.

### The text

- **`-R`**, **`--RAW-CONTROL-CHARS`**\
  Let colors and links through. `-r` lets every control character through, which can change the terminal.

- **`-S`**, **`--chop-long-lines`**\
  Cut long lines at the right edge instead of folding them. `--wordwrap` folds at spaces.

- **`--rscroll=X`**\
  Mark a cut line with X instead of >. A `-` marks nothing.

- **`-N`**, **`--LINE-NUMBERS`**\
  Show line numbers. `-n` leaves them out of the prompts, and `--line-num-width=N` sets how wide they are.

- **`-J`**, **`--status-column`**\
  Show marks and matches in a column at the left. `--status-col-width=N` sets its width, and `--status-line` colors the whole line.

- **`-s`**, **`--squeeze-blank-lines`**\
  Show several blank lines as one.

- **`-x N,...`**\
  Set the tab stops. `--modelines=N` takes them from a vi modeline in the first N lines.

- **`-u`**, **`-U`**\
  Send backspaces and carriage returns to the terminal, or show them, and tabs, as control characters. `--proc-backspace`, `--proc-return`, and `--proc-tab` decide about each. The names in capitals show the character.

- **`--header=L,C,N`**\
  Keep L lines from line N, and C columns, in view. `--no-number-headers` gives those lines no number. `--no-search-headers`, `--no-search-header-lines`, and `--no-search-header-columns` keep searches out of them.

- **`-g`**, **`-G`**\
  Highlight only the match that a search found, or none.

- **`-w`**, **`-W`**\
  Highlight the first new line after a move of a screen, or after every move of more than a line.

- **`-~`**, **`--tilde`**\
  Show nothing after the end of the text, instead of \~.

- **`-D XCOLOR`**, **`--color=XCOLOR`**\
  Show X in COLOR. d, k, s, and u are bold, blinking, standout, and underlined text. With `--use-color`, B, C, E, H, M, N, P, R, S, W, and 1 to 5 are binary bytes, control characters, messages, headers, marks, line numbers, prompts, the mark of a cut line, matches, the new line, and the parts of a match. COLOR has letters or numbers for the text and the background, as in `-DSky`.

### Prompts and the terminal

- **`-m`**, **`-M`**\
  Show the percentage in the prompt, or the lines too.

- **`-P FORM`**, **`--prompt=FORM`**\
  Choose a prompt. %f is the file, %l the line, %L the number of lines, %p the percentage, and %b the byte. ?e, ?f, ?m, ?p, and others start a part that ends at a point and is there only at the end, with a file name, with several files, and so on. A first letter of m, M, h, =, or w sets the prompt of `-m`, of `-M`, of the help, of the = command, or of F.

- **`--file-size`**\
  Count the lines when a file is opened, for the prompt.

- **`-F`**, **`--quit-if-one-screen`**\
  Leave at once if the text fits on one screen.

- **`-e`**, **`-E`**\
  Leave when a command goes on at the end of the text, or as soon as the end shows.

- **`-X`**, **`--no-init`**\
  Do not use the terminal's other screen. `--redraw-on-quit` leaves the last page on the first screen.

- **`-c`**, **`-C`**\
  Draw each screen from the top.

- **`-q`**, **`-Q`**\
  Ring the bell less, or never. The screen flashes instead, unless `--no-vbell` is given.

- **`-d`**, **`--dumb`**\
  Do not complain about a terminal that cannot do much.

- **`-K`**, **`--quit-on-intr`**\
  Leave at `^C`, with status 2.

- **`--intr=X`**\
  Stop F with X as well as with `^C`. `^X` is usual.

- **`--no-keypad`**\
  Leave the keypad of the terminal alone.

### Files

- **`-f`**, **`--force`**\
  Open devices and other files that are not regular, and do not ask about a file that looks binary.

- **`-b N`**, **`--buffers=N`**\
  Keep N kilobytes of a pipe. `-B` keeps no more than that, so that earlier text is lost.

- **`-o FILE`**, **`--log-file=FILE`**\
  Copy what comes through a pipe to FILE too, and ask before it writes over a file. less reads the pipe to its end before it leaves it, unless `^C` ends that. `-O` does not ask. `--LOG-FILE` does, as in the original.

- **`-L`**, **`--no-lessopen`**\
  Do not run the command in LESSOPEN.

- **`--show-preproc-errors`**\
  Tell when the command in LESSOPEN ends with an error.

- **`--follow-name`**\
  With F, open a file of that name again when another one takes its place.

- **`--exit-follow-on-close`**\
  Stop F when the writer of the pipe is done.

- **`-t TAG`**, **`--tag=TAG`**\
  Start at a tag. `-T` *FILE* names the tags file.

- **`-"XY`**, **`--quotes=XY`**\
  Take X and Y as the quotes around a file name that has a space in it.

- **`-k FILE`**, **`--lesskey-file=FILE`**\
  Read keys that [lesskey(1)](lesskey.md) made. `--lesskey-src=FILE` reads them as text, and `--lesskey-content=TEXT` takes them from TEXT, with semicolons between the lines.

- **`--use-backslash`**\
  Take a backslash in the options after this one as the quote of the next character.

- **`-V`**, **`--version`**\
  Print the version.

- **`-?`**, **`--help`**\
  Print a short help.

## Commands

A number typed first is the N below. `^X` is `Ctrl-X`. ESC-x is Escape, and then x.

### Moving

- **`Space`**, **`f`**, **`^F`**, **`^V`**\
  Go a screen forward, or N lines.

- **`b`**, **`^B`**, **`ESC-v`**\
  Go a screen back, or N lines.

- **`z`**, **`w`**\
  Go a screen forward or back. N becomes the size of a screen.

- **`Return`**, **`j`**, **`e`**, **`^N`**, **`^E`**\
  Go a line forward, or N lines.

- **`k`**, **`y`**, **`^K`**, **`^P`**, **`^Y`**\
  Go a line back, or N lines.

- **`J`**, **`ESC-Space`**\
  Go a line or a screen forward, past the end of the text too.

- **`K`**, **`Y`**\
  Go a line back, past the start of the text too.

- **`d`**, **`^D`**, **`u`**, **`^U`**\
  Go half a screen forward or back. N lines stay for the next time.

- **`g`**, **`<`**, **`ESC-<`**\
  Go to the first line, or to line N.

- **`G`**, **`>`**, **`ESC->`**\
  Go to the last line, or to line N.

- **`ESC-G`**\
  Go to the end of what a pipe has sent, and do not wait for the rest.

- **`p`**, **`%`**\
  Go to the start, or N percent into the text. N can have a point, as in 12.5%.

- **`P`**\
  Go to the line that holds byte N.

- **`ESC-(`**, **`ESC-)`**, **`Left`**, **`Right`**\
  Shift the text half a screen to the side, or N columns from now on. Long lines are cut while they are shifted.

- **`ESC-{`**, **`ESC-}`**\
  Shift to the start or to the end of the longest line on the screen.

- **`F`**\
  Go to the end, and show what is added to the file. `^C` or `^X` stops that. `ESC-F` stops when a new line matches the last pattern, too.

A command waits until a pipe has sent the text that it needs. G, p, and % need all of it, and a line that you go to needs a full screen. A search needs a match and 7 kilobytes from there on, where other matches can show, or with `-g` or `-G` a full screen. Keys that you type meanwhile are done after that. `^C` or `^X` ends the wait and drops them, and q leaves.

- **`{`**, **`(`**, **`[`**\
  Find the bracket that closes the one in the first line on the screen, the Nth one if there are several, and show its line at the bottom.

- **`}`**, **`)`**, **`]`**\
  Find the bracket that opens the one in the last line, and show its line at the top.

- **`ESC-^F XY`**, **`ESC-^B XY`**\
  Do so for the brackets X and Y.

### Searching

- **`/PATTERN`**\
  Go to the next line that matches, or to the Nth. PATTERN is an extended regular expression as in [grep(1)](grep.md).

- **`?PATTERN`**\
  Search back.

- **`n`**, **`N`**\
  Search again, or again in the other direction.

- **`ESC-n`**, **`ESC-N`**\
  Search again, and go on in the other files.

- **`ESC-u`**, **`ESC-U`**\
  Hide or show the matches, or stop showing them.

- **`&PATTERN`**\
  Show only the lines that match. Each further & leaves some of those out, and & without a PATTERN shows every line again. The prompt has a & while lines are hidden.

These keys in front of a pattern change how it is searched for: `^N` or ! finds lines without a match, `^E` or \* goes on in the next files, `^F` or @ starts at the first file, `^K` stays in place and only shows the matches, `^R` takes the pattern as plain text, `^W` goes around the end, `^S` and a digit from 1 to 5 wants something in that part of the pattern, and `^L` takes the next character as it is. & knows `^N`, !, `^R`, and `^L`.

### Marks and files

- **`mx`**\
  Give the first line on the screen the mark x, a letter. `Mx` marks the last line.

- **`'x`**\
  Go to the mark, in another file too. '' goes back to where you were, '^ to the start, and '\$ to the end. `^X^X` does the same as '.

- **`ESC-mx`**\
  Remove the mark.

- **`:e FILE...`**\
  Show another file. The others go on the list behind it. E and `^X^V` do the same.

- **`:n`**, **`:p`**\
  Go to the next or the previous file, or to the Nth from here.

- **`:x`**\
  Go to the first file, or to file N.

- **`:d`**\
  Take the file off the list.

- **`:t TAG`**\
  Go to a place that the tags file names. t and T go to the next and the previous place of that tag.

- **`=`**, **`^G`**, **`:f`**\
  Tell the file, the lines, the bytes, and how far along they are.

### Links

A program can put links in what it writes for a terminal, and `-R` lets them through.

- **`^O^N`**, **`^On`**, **`^O^P`**, **`^Op`**\
  Go to the next or the previous link, or to the Nth from here, and tell its address.

- **`^O^L`**, **`^Ol`**\
  Go back to the link that was found.

- **`^O^O`**\
  Open it. With an address such as #part, this is the link of the text whose id is part. A link that starts with man: shows a manual page, and one that starts with file: a file of this computer, in less itself. For others, name a program with `LESS_OSC8_xxx`.

With `--mouse`, a click finds a link, and another one opens it.

### Commands of the shell

- **`!COMMAND`**\
  Run a command with the shell in SHELL. A % in it stands for the file on the screen, a # for the one before, and !! for the last command. ! alone starts a shell. No character of a name is special to the shell, so a % needs no quotes, and a name that starts with a `-` or a + gets a ./ in front.

- **`#COMMAND`**\
  Do so with the letters of prompts in place of % and #, as in #wc %f. `^P` in front of a command does not ask for Return at its end.

- **`|x COMMAND`**\
  Send a part of the text to a command: the screen for x a point, or what is between the screen and a mark. ^ is the start of the file, and \$ is the end.

- **`v`**\
  Edit the file with the program in VISUAL or EDITOR, or else with the one called editor, as Debian has it, or with vi.

- **`sFILE`**\
  Save what a pipe has sent in FILE.

### Options and the rest

- **`-x`**\
  Change an option while less runs, and say what it became. An option with a value asks for it. `--NAME` takes the long name. The first letters are enough: the rest fills in once no other name fits.

- **`-+x`**\
  Put the option back to what it is without any options.

- **`-!x`**\
  Choose the other setting.

- **`_x`**\
  Tell what the option is set to. `__NAME` takes the long name.

- **`+COMMAND`**\
  Run a command each time that another file comes up.

- **`r`**, **`^R`**, **`^L`**\
  Draw the screen again. R reads the file again, too.

- **`h`**, **`H`**\
  Show the help. V tells the version.

- **`q`**, **`Q`**, **`:q`**, **`ZZ`**\
  Leave.

### While something is typed

The arrow keys move, and bring back earlier lines that begin with what is there. Home, End, Delete, and Backspace work, too. With Ctrl or after Escape, Left, Right, Backspace, and Delete go by words. ESC-h, l, 0, \$, b, w, x, X, k, and j do the same as these keys.

Tab fills in the name of a file, and the next one with each more, and Shift-Tab goes back through them. `^L` fills in all of them. `^V` or `^A` takes the next key as it is, `^U` drops the line, and `^G` leaves the command.

## Key bindings

less reads the keys in `~/.config/lesskey` or `~/.lesskey` when it starts, and those of the whole system in `/etc/syslesskey`. The variables below name other files. [lesskey(1)](lesskey.md) has the form of these files, and the names of the actions. A line in one of them looks like this:

```
#command
Z       goto-end
\kh     toggle-option S\r
#env
LESS = -RS
```

A key file with a wrong line changes nothing, and less tells which lines those are.

## Environment

A key file can set these as well. Those of the user's file come before the environment, and those of the system's file after it.

- **`LESS`**\
  Options that come before those of the command line. A \$ ends the value of an option.

- **`LESSOPEN`**\
  A command that prepares each file, with %s for its name, with or without quotes. It writes the name of a file to show in its place. After a | it writes the text itself, as in "|filter %s", and after || a status of 0 without any text means that the file is empty. A `-` in front of the command prepares standard input, too. `Ctrl-C` ends the command, and the file is shown with what came until then, or as it is.

- **`LESS_OSC8_xxx`**, **`LESS_OSC8_ANY`**\
  A command for links whose address starts with xxx: (such as http), and one for all links without a variable of their own. It is in the form of a prompt, where %o is the address. What it writes is the command that opens the link, or \\:e and the name of a file to show in less. The whole address is one word for both shells, in quotes, without any, or as printf %q writes it, and no character of it is special:

  ```
  LESS_OSC8_http="echo \"firefox '%o'\""
  ```

  A `-` turns off what less does by itself with man or file.

- **`LESSCLOSE`**\
  A command to run when less is done with a file. The first %s is its name, and the second one is the name that LESSOPEN gave, or a `-`.

- **`LESSHISTFILE`**, **`LESSHISTSIZE`**\
  The file that keeps patterns and commands for the next time, and how many of them. The file is lesshst in `XDG_STATE_HOME`, `.local/state`, or `XDG_DATA_HOME`, or `.lesshst` in the home directory, and it keeps 100. A `-` or `/dev/null` keeps nothing. Only its owner can read a new one. A file with something else in it stays as it is.

- **`LESSKEYIN`**, **`LESSKEY`**, **`LESSKEY_CONTENT`**\
  A file with keys, one that [lesskey(1)](lesskey.md) made, which counts if there is no other, and keys as in `--lesskey-content`.

- **`LESSKEYIN_SYSTEM`**, **`LESSKEY_SYSTEM`**\
  The same for the keys of the whole system.

- **`LESSSECURE`**, **`LESSSECURE_ALLOW`**\
  Any value of the first turns off edit (v), examine (`:e`), glob (patterns and Tab in names), history, lesskey (key files), lessopen, logfile (s, `-o`), osc8 (`^O^O`), pipe (|), shell (! and #), stop (`^Z`), and tags. The second lists the names of those that stay, with commas between them.

- **`LINES`**, **`COLUMNS`**\
  The size of a terminal that does not tell its own. `LESS_LINES` and `LESS_COLUMNS` go before the size that it tells, and take that much off it if they are negative.

- **`LESSCHARSET`**, **`LESSCHARDEF`**\
  The character set of the text, such as utf-8, latin1, or ascii, or what each of the 256 bytes is. Without them, the locale says it: the text is UTF-8 if the first of `LC_ALL`, `LC_CTYPE`, and `LANG` that is set names UTF-8. In any other locale, and without one, a byte above 127 shows as \<E9>.

- **`LESSBINFMT`**, **`LESSUTFBINFMT`**\
  How a byte or a character that cannot be shown looks, as in \*s\<%02X>.

- **`LESSANSIENDCHARS`**, **`LESSANSIMIDCHARS`**\
  The characters that end a sequence which `-R` lets through, and those that can be inside one.

- **`LESS_TERMCAP_md`**, **`LESS_TERMCAP_us`**, **`LESS_TERMCAP_so`**\
  The sequence of colors and fonts that starts bold, underlined, and standout text.

- **`VISUAL`**, **`EDITOR`**, **`LESSEDIT`**\
  The editor of v, and the command that starts it, in the form of a prompt.

- **`SHELL`**\
  Runs the commands of !, #, and |.

## Exit status

0 after the text was shown, 1 when nothing could be shown on the terminal, 2 after `^C` with `-K`, or the number that the quit action of a key file gives.

## Limits

- The variables LESSUTFCHARDEF, `LESS_UNSUPPORT`, `LESS_IS_MORE`, `LESS_DATA_DELAY`, LESSGLOBALTAGS, LESSMETACHARS, LESSMETAESCAPE, and LESSSEPARATOR are not used. Of `LESS_TERMCAP_xx`, the three above are, and only if they have nothing but colors and fonts in them.
- A pipe is read on while its first part is on the screen, so the prompt and = tell more than the original does. "Waiting for data" shows at once, and not after four seconds. While a command waits for text, q leaves at once, also behind other keys. In the original it stays in line as they do, and only `^C` or `^X` helps. After that `^C` or `^X`, less still reads what the pipe sends, and the next G waits for its end again. The original takes what has come for all of the text. ESC-F stops at each new match. The original goes on if the pattern had a match before.
- `^S` and a digit looks at the part of the pattern that has this number. The original looks at another one, and finds other lines.
- A name for `:e` or s goes to no shell, so `$(COMMAND)` and ; in it are characters like others. The original runs them.
- In the commands of !, #, |, and v, the original runs what a ; or a \$ in the name of a file starts, and an editor gets a name such as +x as a command. Here a name that has such a character is in a variable of the command, as in `"$less_name_1"`. Inside sh `-c` '...', which runs a line of its own, use %g and not % or %f. Tab leaves out names with a line break in these commands.
- The original writes its history over any file that LESSHISTFILE names, and over a link. Here a file that is no history stays, and no history is kept, and a link stays a link to the history. Marks in a file with a line break in its name are not kept either.
- A link with one of the control characters U+0080 to U+009F in its address is left out, because some terminals act on them. The original sends it.
- In a handler of `LESS_OSC8_xxx`, the address is in a variable, as the name of a file is, and less puts that variable, in quotes, where the whole address stands in what the handler writes. The rest runs as it is written. If the whole address does not stand there, and the rest has a character of the address that a shell acts on, such as an & or a ; without quotes, the link is not opened, wherever in the address that character is. A handler that has a third shell read the address, as sh `-c` '... %o' does, has to quote it. A link with a quote or a control character is not opened, and a handler gets none with a backslash, or with a `-` at its start.
- Under `-X`, a click finds nothing while the text does not fill the screen, as only the terminal knows where it is.
- Several backspaces in a row are shown as `^H`, and do not go back several characters.
- While long lines are shifted, the original loses text of a line that starts above the screen. Here all of it shows.
- The original can write marks to the history file without `--save-marks`. Here only that option does.
- While a pipe in LESSOPEN has written nothing yet, q leaves less at once, and other keys wait for the text. In the original q waits as well.
- With several names for `:e`, the original opens each at once, and then a pipe such as the standard input can lose its start. Here a pipe is opened when it is its turn.
- A tags file has the lines of ctags, with a line number or a pattern. No other editor command in it is run.
- A link opens a file whose name has a space or, as addresses write it, a %20 in it. A link to a manual page whose name starts with a `-` does not open.

## Related

[lesskey(1)](lesskey.md), [more(1)](more.md), [tail(1)](tail.md)

[Manual page](../../userland/man/pages/man1/less.1) · [All commands](README.md)
