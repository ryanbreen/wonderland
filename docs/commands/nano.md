<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nano.1. Do not edit it by hand. -->

# nano

Edit files in a terminal.

Compared with **GNU nano 8.4**, the version in Debian 13, in 81 of its [95 test cases](../../userland/nano/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Settings](#settings-1) · [Keys in the settings](#keys-in-the-settings) · [Files](#files-1) · [Saving](#saving) · [Checks](#checks) · [Limits](#limits) · [Related](#related)

## Examples

Open a file at line 40, with line numbers.

```sh
nano -l +40 notes.txt
```

Lines for `~/.nanorc` that save with Ctrl+S, leave with Ctrl+Q, and put a rule under a heading with F6.

```
bind ^S savefile main
bind ^Q exit all
bind F6 "{end}{enter}--------{enter}" main
```

## Usage

```
nano [options] [[+line[,column]] file ...]
nano [options] [[+[crCR](/|?)text] file ...]
```

The arrow keys, Ctrl+P, and Ctrl+N move the cursor. Ctrl+A and Ctrl+E go to the ends of a line. Ctrl+Left and Ctrl+Right move by words, and Ctrl+Up and Ctrl+Down by blocks of lines. Ctrl+/ jumps to a line and column, both counted from one. Ctrl+F searches forward, Ctrl+B searches backward, and Ctrl+backslash replaces. At the search prompt, Alt+C matches case and Alt+R takes a regular expression. Ctrl+K cuts a line, Ctrl+U pastes, and Alt+U and Alt+E undo and redo. Text that the terminal pastes shows when all of it is there. If its end is lost on the way, Ctrl+C with a second of quiet before and after it ends the paste, and what came goes in. Ctrl+^ or Alt+A sets the mark, and Alt+6 copies the marked text. Shift with a key that moves the cursor marks the text that it passes, until text is typed or the cursor moves without Shift.

Ctrl+O writes a file under a name you can change, and Ctrl+S saves the file. With marked text, Ctrl+O writes only that, and asks before it replaces a file, also the one that is open. Ctrl+R inserts another file. Ctrl+T runs a command and inserts its output, and Alt+backslash at its prompt sends the command the marked text, or all of the text. Ctrl+J justifies a paragraph. Ctrl+X closes a buffer and asks about unsaved changes. Ctrl+C cancels a prompt, and shows the position of the cursor elsewhere. At a prompt for a file, a name may start with \~/ or \~USER/, and Tab completes it. Ctrl+G shows the keys of the place where it is pressed.

A file named `-` is read from standard input. That text counts as unsaved, so leaving asks whether to save it, also after an undo, where the original does not ask.  A number after a plus sign, before a file, is the line to start at, and a negative one counts from the end. A slash after the plus sign, or a question mark for a backward search, starts at the text that follows, with c before it to match case and r for a regular expression.

## Options

### Files

- **`-B`**, **`--backup`**\
  Keep the file as it was under its name with a tilde added.

- **`-C DIR`**, **`--backupdir=DIR`**\
  With `-B`, keep a copy for each save in this directory, numbered after the first.

- **`-F`**, **`--multibuffer`**\
  Read files into buffers of their own.

- **`-G`**, **`--locking`**\
  Make a lock file as vim does, and ask before editing a file that another editor has locked. No opens nothing, and Ctrl+C does the same, or ends nano while it starts. Yes replaces the lock file of another nano. Any other program's lock file stays as it is, because vim keeps unsaved text in it, and the file is then edited without a lock of our own.

- **`-L`**, **`--nonewlines`**\
  Do not add a newline to text that ends without one.

- **`-N`**, **`--noconvert`**\
  Show the carriage returns of DOS and Mac files instead of converting them.

- **`-n`**, **`--noread`**\
  Start with empty text for each named file, to write a pipe or a log.

- **`-o DIR`**, **`--operatingdir=DIR`**\
  Read and write only below this directory, and start in it.

- **`-R`**, **`--restricted`**\
  Restrict the editor as [rnano(1)](rnano.md) does.

- **`-t`**, **`--saveonexit`**\
  Save changes on exit without a question, except for text without a name.

- **`-u`**, **`--unix`**\
  Save files in Unix format, also those read from DOS or Mac format.

- **`-v`**, **`--view`**\
  Open files for viewing only.

- **`-@`**, **`--colonparsing`**\
  Take name:line and name:line:column as a file and a place in it.

### Editing

- **`-A`**, **`--smarthome`**\
  Let Home go first to the first character that is not a blank, and then to the line's start.

- **`-b`**, **`--breaklonglines`**\
  Break a line that grows past the fill width while typing.

- **`-w`**, **`--nowrap`**\
  Do not break long lines, which is the default.

- **`-r N`**, **`--fill=N`**\
  Set the fill width for `-b` and Ctrl+J. Zero or less counts back from the width of the screen. The default is `-8`.

- **`-M`**, **`--trimblanks`**\
  Remove trailing blanks where `-b` breaks a line, and when justifying.

- **`-O`**, **`--bookstyle`**\
  Let an indented line start a paragraph.

- **`-Q REGEX`**, **`--quotestr=REGEX`**\
  Set the text at the start of a line that marks it as quoted.

- **`-E`**, **`--tabstospaces`**\
  Insert spaces for Tab.

- **`-T N`**, **`--tabsize=N`**\
  Set the width of a tab. The default is 8.

- **`-i`**, **`--autoindent`**\
  Start a new line with the indentation of the line before.

- **`-k`**, **`--cutfromcursor`**\
  Let Ctrl+K cut from the cursor to the end of the line.

- **`-W`**, **`--wordbounds`**\
  Count punctuation as parts of words.

- **`-X TEXT`**, **`--wordchars=TEXT`**\
  Count these characters as parts of words.

- **`-y`**, **`--afterends`**\
  Let Ctrl+Right stop at the ends of words.

- **`-Z`**, **`--zap`**\
  Let Backspace and Delete erase the marked text.

- **`-d`**, **`--rebinddelete`**\
  Exchange Backspace and Delete.

- **`-K`**, **`--rawsequences`**\
  Read the keys' own sequences, which turns the mouse off.

- **`-m`**, **`--mouse`**\
  Place the cursor and choose help entries with the mouse. A second click sets the mark. In a line that is scrolled sideways, the cursor goes to the character that the click shows.

- **`-p`**, **`--preserve`**\
  Leave Ctrl+S and Ctrl+Q to the terminal.

- **`-/`**, **`--modernbindings`**\
  Use Ctrl+C, Ctrl+X, and Ctrl+V for the clipboard, Ctrl+Z to undo, Ctrl+F to search, Ctrl+W to write, and Ctrl+Q to leave.

- **`-s PROGRAM`**, **`--speller=PROGRAM`**\
  Let Ctrl+T Ctrl+S give the text to this program, which changes the file it is named. SPELL in the environment names one too. [Checks](#checks) says what nano does without either.

### Display

- **`-c`**, **`--constantshow`**\
  Show the position of the cursor at all times.

- **`-l`**, **`--linenumbers`**\
  Number the lines.

- **`-S`**, **`--softwrap`**\
  Continue a long line on the next row.

- **`-a`**, **`--atblanks`**\
  With `-S`, continue lines at blanks.

- **`-J N`**, **`--guidestripe=N`**\
  Draw a stripe at this column.

- **`-q`**, **`--indicator`**\
  Show the place and the size of the window in the text at the right edge.

- **`-j`**, **`--jumpyscrolling`**\
  Scroll by half a screen instead of by a line.

- **`-e`**, **`--emptyline`**\
  Leave the row below the title bar empty.

- **`-x`**, **`--nohelp`**\
  Hide the two help lines.

- **`-_`**, **`--minibar`**\
  Show the name and the position in one bar at the bottom instead of the title bar.

- **`-0`**, **`--zero`**\
  Hide the bars and the help lines.

- **`-%`**, **`--stateflags`**\
  Show I, M, L, R, and S in the title bar for automatic indentation, the mark, breaking long lines, a recorded macro, and soft wrapping.

- **`-D`**, **`--boldtext`**\
  Use bold instead of reverse video.

- **`-g`**, **`--showcursor`**\
  Show the cursor in the help text and the file browser.

- **`-U`**, **`--quickblank`**\
  Clear a message at the next key instead of after twenty.

### Settings

- **`-f FILE`**, **`--rcfile=FILE`**\
  Read only this file of settings.

- **`-I`**, **`--ignorercfiles`**\
  Read no settings.

- **`-Y NAME`**, **`--syntax=NAME`**\
  Color the text by this syntax. The name none turns colors off.

- **`-z`**, **`--listsyntaxes`**\
  List the names of the syntaxes that the settings define.

- **`-H`**, **`--historylog`**\
  Keep the last hundred searches, replacements, and commands between sessions.

- **`-P`**, **`--positionlog`**\
  Keep the place of the cursor in the last two hundred files.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the version.

## Settings

nano reads `/etc/nanorc`, and then the first of `~/.nanorc`, `$XDG_CONFIG_HOME/nano/nanorc`, and `~/.config/nano/nanorc` that exists. For root, \~ is the home of the account and not `$HOME`, so that nano under sudo leaves the files of the calling user alone. A line of the form set NAME or unset NAME changes the option with that long name, and one that takes a value has it after the name, in double quotes when it holds blanks. Settings without an option are casesensitive, regexp, brackets, matchbrackets, punct, and whitespace. The lines syntax, header, magic, comment, tabgives, color, icolor, formatter, linter, include, and extendsyntax define the colors of files, and the programs that format and check them. Colors for the parts of the screen are set with titlecolor, statuscolor, errorcolor, promptcolor, minicolor, keycolor, functioncolor, numbercolor, selectedcolor, spotlightcolor, stripecolor, and scrollercolor, each with the names of a text color and a background, as in set titlecolor white,blue. The prompt and the minibar have the colors of the title bar until they get their own. The lines bind and unbind change keys, as [Keys in the settings](#keys-in-the-settings) describes.

A line with a mistake is named on standard error, with the file and its number, and has no effect. The other lines count, and nano starts and says that the file has mistakes.

## Keys in the settings

- **`bind KEY FUNCTION MENU`**\
  Give the function that KEY does in MENU.

- **`bind KEY "TEXT" MENU`**\
  Make KEY type TEXT. A name of a function in braces, as in {enter}, does that function, and {{} types a brace. TEXT can name other keys only by their functions.

- **`unbind KEY MENU`**\
  Make KEY do nothing in MENU.

KEY is ^ and a letter or one of @, \\, ], ^, /, `-`, and `_`, or ^Space; M- and a character or Space; Sh-M- and a letter; F1 to F24; Ins; or Del. Capital and small letters are alike. Once a file binds a key with Sh-M-, Meta with a capital letter is that key, and otherwise it is M- with that letter. `^[` is the start of other keys and cannot be bound. `^M` is Enter as well, `^I` is Tab, and most terminals send `^H` for Ctrl+Backspace.

MENU is main (the text), search, replace, replacewith, yesno, gotoline, writeout, insert, browser, whereisfile, gotodir, execute, help, spell, linter, or all, which is every menu that has the function.

The two lines at the bottom and the help text show the keys that a file binds. When no key is left for exit in main, or for cancel in yesno, nano names the function and does not start.

These functions are in main.

- **`Files`**\
  exit, writeout, savefile, insert, prevbuf, nextbuf, suspend

- **`Changes`**\
  cut, copy, paste, zap, chopwordleft, chopwordright, cutrestoffile, mark, delete, backspace, tab, enter, verbatim, complete, indent, unindent, comment, justify, fulljustify, undo, redo, replace, execute, speller, formatter, linter, recordmacro, runmacro

- **`Moves`**\
  left, right, up, down, prevword, nextword, home, end, beginpara, endpara, prevblock, nextblock, toprow, bottomrow, pageup, pagedown, scrollup, scrolldown, center, cycle, firstline, lastline, gotoline, findbracket, anchor, prevanchor, nextanchor, whereis, wherewas, findprevious, findnext

- **`Information`**\
  help, location, wordcount, refresh

- **Settings to turn on and off**\
  nohelp, zero, constantshow, softwrap, linenumbers, whitespacedisplay, nosyntax, smarthome, autoindent, cutfromcursor, breaklonglines, tabstospaces, mouse

The other menus have those of these functions that move in or change what they show, and these.

- **`search`**, **`replace`**\
  cancel, casesens, regexp, backwards, flipreplace, older, newer, and in search flipgoto

- **`replacewith`**, **`whereisfile`**\
  cancel, older, newer, and in whereisfile firstfile and lastfile

- **`gotoline`**\
  cancel, flipgoto, beginpara, endpara, firstline, lastline

- **`writeout`**\
  cancel, dosformat, macformat, append, prepend, backup, discardbuffer, browser

- **`insert`**\
  cancel, flipexecute, flipnewbuffer, flipconvert, browser

- **`execute`**\
  cancel, flippipe, flipnewbuffer, cutrestoffile, fulljustify, speller, formatter, linter, suspend, older, newer

- **`browser`**\
  gotodir, firstfile, lastfile

discardbuffer closes the buffer without saving it, and center, formatter, linter, suspend, and discardbuffer have no key in these menus until a file binds one, except in execute.

## Files

- **`~/.local/share/nano/search_history`**, **`~/.local/share/nano/filepos_history`**\
  The logs of `-H` and `-P`. `XDG_DATA_HOME` takes the place of `~/.local/share`.

- **`.NAME.swp`**\
  The lock file of `-G` for the file NAME.

- **`NAME.save`**\
  The text of a changed buffer when a signal or the loss of the terminal ends nano, also while it is stopped. Later ones are NAME.save.1, NAME.save.2, and so on, and text without a name goes to nano.PID.save. When the directory refuses the file, it goes to TMPDIR, or `/tmp`. Only the account that runs nano can read it, where GNU nano gives it the mode of NAME. With `-R` nothing is kept, as in [rnano(1)](rnano.md).

## Saving

nano saves a file by writing the new text to a temporary file beside it, syncing that file, and renaming it over the original, which keeps the original intact if the save fails, as on a full disk.

When the directory refuses the temporary file, or the file belongs to another account or has several hard links, nano writes the file in place instead, so its owner, mode, and links stay as they were. It first writes and syncs the new text to a private copy in TMPDIR (or `/tmp`), and only then overwrites the file, so the original is overwritten only once the new text exists in full elsewhere. The copy is then removed. If writing in place fails, the status line names the copy that holds the new text. If the copy cannot be made, the file is left unchanged.

With `-B`, the backup is made beside the file unless `-C` names a directory, so a directory that refuses new files also refuses the save.

## Checks

Ctrl+T Ctrl+Y runs the linter that the syntax of the file names, with the name of the file as its last argument, and offers to save a changed buffer before that. Each line of its output that reads FILE:LINE: TEXT or FILE:LINE:COLUMN: TEXT becomes a message. nano goes to its place and shows its text; Page Down (or Ctrl+V) and Page Up (or Ctrl+Y) go to the next and the previous message, and Ctrl+C or Enter goes back to the text. nano asks before it opens another file that a message names, and No leaves out all messages about that file.

Without a speller, Ctrl+T Ctrl+S gives the marked text, or all of it, to hunspell `-l`, or to spell when there is no hunspell. nano then shows each word that the program does not know, and takes a replacement for it: Enter alone keeps the word, and after a change nano asks about each place that has it. Ctrl+C ends the check.

At a prompt for a file, Tab completes a name, and lists the names where several fit.

## Limits

When the text to check for spelling is marked, only words in it are offered; GNU nano also goes to the same words after it. A line of a linter without a line number is left out alone, where GNU nano can leave out the line after it too. A mistake in the regular expression of a syntax is named when nano starts, where GNU nano names it when a file first needs the syntax, and the words about the expression differ. A key such as M-N that a file binds in yesno does what it is bound to, where GNU nano takes its letter as the answer, and so may close a file without saving it. A search in the help text leaves the pattern of the question below it as it was, where GNU nano goes on with the new one after a question for a search. Syntaxes are chosen by name and by first line, not by libmagic, so -! and `--magic` are not options, as in the Debian build of nano 8.4 that the tests compare with. `-1` (`--solosidescroll`) came after nano 8.4, and is not an option either. Justifying marked text can leave leading blanks that differ from GNU nano's when the mark starts within an indented line.

## Related

[rnano(1)](rnano.md), [vi(1)](vi.md)

[Manual page](../../userland/man/pages/man1/nano.1) · [All commands](README.md)
