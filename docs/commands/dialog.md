<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dialog.1. Do not edit it by hand. -->

# dialog

Ask questions in boxes on the terminal, from a shell script.

Compared with **dialog 1.3-20250116**, the version in Debian 13, in 144 of its [154 test cases](../../userland/dialog/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Boxes](#boxes) · [Keys](#keys) · [Files](#files) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Ask for a name.

```
name=$(dialog --stdout --inputbox 'Your name?' 0 0)
```

Ask a question.

```
if dialog --yesno 'Restart now?' 0 0; then reboot; fi
```

Write one tag on each line.

```sh
dialog --stdout --separate-output --checklist Install 0 0 0 vim Editor on gcc Compiler off
```

Show what a program writes.

```sh
make 2>&1 | dialog --title Build --programbox 0 0
```

Ask for a date, and write it as 2026-12-24.

```sh
dialog --stdout --date-format %Y-%m-%d --calendar 'Which day?' 0 0
```

Show a file that grows behind a question.

```sh
dialog --begin 0 0 --tailboxbg log 10 70 --and-widget --begin 12 20 --yesno 'Stop it?' 6 30
```

## Usage

```
dialog [OPTION]... BOX ARGUMENT... [[--and-widget] [OPTION]... BOX ARGUMENT...]...
dialog --create-rc FILE
dialog --print-maxsize | --print-version | --clear
```

Show boxes, one after the other, and wait for their answers. The exit status says which button it was, and what was written or chosen goes to standard error. An answer is written when its box is over, so that nothing that happens to a later one takes it back. Where answers go to a terminal, they wait for the last box. Any button other than OK ends dialog, unless `--and-widget` stands before the next box.

The arrow keys and Tab go from one part of a box to the next, Space marks an item, Enter answers, and Escape leaves. The mouse can press buttons and choose items too.

A HEIGHT or WIDTH of 0 is chosen so that the text fits, and `-1` is all of the screen. A box that is larger than the terminal is made smaller. In a TEXT, \\n starts a new line.

## Options

### Around the next box

Each of these holds for one box. Most that are about yes or no also exist with no- before them, or without it, to turn them off again.

- **`--title TEXT`**, **`--backtitle TEXT`**, **`--hline TEXT`**\
  Show a text in the frame of the box, in the first row of the screen, or in the lower line of the frame.

- **`--begin Y X`**\
  The place of the box, counted from 0.

- **`--aspect N`**\
  How many columns a box has for each row, when both of its sizes are 0. It is 9 otherwise.

- **`--no-shadow`**, **`--no-lines`**, **`--ascii-lines`**\
  Draw no shadow, no lines, or lines of ASCII characters.

- **`--clear`**, **`--keep-window`**\
  Remove the box before the next one comes, or paint it again when the last one is over. Without a box, `--clear` clears the screen.

- **`--sleep SECONDS`**, **`--beep-after`**\
  Wait after the box, or ring the bell.

- **`--timeout SECONDS`**\
  End a box that nobody answers. Each key starts the time again.

- **`--hfile FILE`**\
  Show FILE when someone presses F1.

- **`--no-mouse`**\
  Leave the mouse to the terminal.

### Buttons

- **`--ok-label TEXT`**, **`--cancel-label TEXT`**, **`--yes-label TEXT`**, **`--no-label TEXT`**, **`--extra-label TEXT`**, **`--help-label TEXT`**, **`--exit-label TEXT`**\
  The text of a button.

- **`--extra-button`**, **`--help-button`**\
  Show one more button.

- **`--no-ok`**, **`--no-cancel`**, **`--nook`**, **`--nocancel`**\
  Leave a button out. Without OK, Enter means OK on every button, while Space, a click, a letter, and `Ctrl-D` mean the button itself. A `--yesno` always has both of its buttons, and Enter means the one that it is on.

- **`--defaultno`**, **`--default-button NAME`**\
  Start on No or Cancel, or on the button NAME, which is ok, yes, cancel, no, help, or extra.

- **`--cursor-off-label`**\
  Do not put the cursor on the button, for terminals that show both in the same way.

### Text

- **`--cr-wrap`**\
  Keep the ends of the lines in a TEXT. Without it, they are blanks when the TEXT has a \\n.

- **`--no-collapse`**\
  Keep blanks that follow each other, and tabs. Without it, several are one.

- **`--no-nl-expand`**\
  Do not take \\n for a new line.

- **`--trim`**\
  In a TEXT without \\n, leave out the blanks at its start, and join its lines.

- **`--colors`**\
  Let \\Z and one more character change the text: 0 to 7 are black, red, green, yellow, blue, magenta, cyan, and white, b is bold, u is underlined, r is reversed, B, U, and R end these, and n ends all.

- **`--color-mode 2`**\
  The same in `--textbox` and in the output of programs.

- **`--tab-len N`**, **`--tab-correct`**\
  How many columns a tab has in a `--textbox`.

### Lists and forms

- **`--default-item TAG`**\
  Start on this item, or on the field with this label.

- **`--no-tags`**, **`--no-items`**\
  Do not show the tags, or have only a TAG and no ITEM on the command line.

- **`--item-help`**\
  Each item has one more argument, which the last row of the screen shows. The button Help then writes HELP and this text.

- **`--help-tags`**, **`--help-status`**\
  Write the tag with Help and not the text, or the state of the whole list too.

- **`--visit-items`**\
  Let Tab stop at the list too, which then has the keys first.

- **`--no-hot-list`**\
  Letters do not go to an item.

- **`--column-separator TEXT`**\
  The items are a table, with TEXT between the columns.

- **`--scrollbar`**\
  Show how far a list is scrolled.

- **`--reorder`**\
  Let a build list have the order in which the items were moved.

- **`--max-input N`**\
  How many bytes a line that is typed has at most, without half a character at its end. It is 2048 otherwise, and with 0. A longer line of an `--editbox` stays as it was.

- **`--insecure`**\
  Show a star for each character of a password.

### Dates

- **`--date-format FORMAT`**, **`--time-format FORMAT`**\
  How the answer looks, as in strftime(3).

- **`--week-start DAY`**, **`--iso-week`**\
  The first day of a week, as a number from 0 for Sunday or the start of its name, or weeks as ISO 8601 has them, which start on Monday.

### The answer

- **`--stdout`**, **`--stderr`**, **`--output-fd FD`**\
  Where it goes. The boxes are always on the terminal, also when standard output is a file.

- **`--separate-output`**\
  Write each tag on its own line, without quotes. Behind the answer of another box, nothing stands between the two.

- **`--output-separator TEXT`**, **`--separator TEXT`**, **`--separate-widget TEXT`**\
  Write TEXT between the parts of an answer, or between the answers of two boxes, which is a tab otherwise. The first two also stand before the first part of an answer, and the third one also where the box before had no answer.

- **`--quoted`**, **`--single-quoted`**\
  Quote every part of an answer, or use ' and not ". These quotes are no safe input for eval: a ' alone brings none, and between " a \\ stands before more characters than a shell takes it away from. `--separate-output` needs no quotes.

- **`--print-size`**, **`--last-key`**\
  Write the size of the box too, or the number of the last key.

### For the program

- **`--and-widget`**\
  Go on with the next box after any button. Escape still ends dialog.

- **`--input-fd FD`**\
  Read the keys from this file descriptor, which can be a terminal, a file, or a pipe. When they are over, a box that needs one ends dialog with the status 255, and a gauge, a pause, and the output of a program go on.

- **`--file FILE`**\
  Read more arguments from FILE, or from a file descriptor as &3. They are separated by blanks, and " and \\ protect them.

- **`--create-rc FILE`**\
  Write a FILE for DIALOGRC, with every setting, and with the keys that the one in use has. If there is a FILE already, the new one is written beside it and takes its name when it is whole. A FILE that you may not write stays as it is.

- **`--print-maxsize`**\
  Write the size of the screen, as in "MaxSize: 24, 80".

- **`--print-text-size TEXT [HEIGHT [WIDTH]]`**, **`--print-text-only TEXT [HEIGHT [WIDTH]]`**\
  Write how large a box for TEXT would be, or TEXT with the lines that it would have.

- **`--print-version`**, **`--version`**\
  Write the version, to where the answers go or to standard output.

- **`--erase-on-exit`**\
  Clear the screen at the end.

- **`--keep-tite`**\
  Go back to what the terminal showed before. That is so without this option too.

- **`--ignore`**\
  Do not mind options that are not known.

- **`--args`**\
  Write the arguments to standard error.

- **`--help`**\
  Print a summary of the options.

After `--`, the next word is no option but a text, a tag, or an item, whatever it starts with.

## Limits

`--trace` is refused, because it would write passwords into a file, and so is `--no-kill`: nothing stays behind when dialog ends. An unknown option, or an argument too few, is an error with the exit status 255. `--week-start` locale is Sunday.

Some boxes look different from those of the original, whose version is in the first row. When the terminal gets another size, the open box finds a new place, and the ones behind it are gone. A `--programbox`, a `--progressbox`, and a `--prgbox` of size 0 are as large as the screen. A click on an item only chooses it. In a box that is too small for its parts, they are cut.

A file for a box, for `--hfile`, for `--file`, or for DIALOGRC has at most 64 MiB, except in a `--tailbox`.

## Boxes

### Messages

- **`--msgbox TEXT HEIGHT WIDTH`**\
  A message, until someone presses OK. A long one scrolls.

- **`--infobox TEXT HEIGHT WIDTH`**\
  A message, without waiting.

- **`--pause TEXT HEIGHT WIDTH SECONDS`**\
  A message for some seconds, which a bar counts down. Then it is OK.

- **`--yesno TEXT HEIGHT WIDTH`**\
  A question with the buttons Yes and No.

### Text to write

- **`--inputbox TEXT HEIGHT WIDTH [INIT]`**\
  A line of text, which starts with INIT.

- **`--passwordbox TEXT HEIGHT WIDTH [INIT]`**\
  A line of text that is not shown. It is the answer only with OK: the other buttons, Escape, and a `--timeout` write nothing of it, and `--last-key` has no number for it.

- **`--form TEXT HEIGHT WIDTH FORM-HEIGHT [LABEL Y X ITEM Y X FLEN ILEN]...`**\
  Several lines of text, each with a LABEL. Y and X are places in the form, counted from 1. FLEN is how many columns a field has, and ILEN how many bytes it takes. An ILEN of 0 is the same as FLEN. The answer has a line for each field. With an FLEN of 0 or less the text only stands there and is not in the answer, and a negative one says how many columns of it are shown.

- **`--passwordform TEXT HEIGHT WIDTH FORM-HEIGHT [LABEL Y X ITEM Y X FLEN ILEN]...`**\
  The same, with fields that are not shown. Without OK, they are empty in the answer.

- **`--mixedform TEXT HEIGHT WIDTH FORM-HEIGHT [LABEL Y X ITEM Y X FLEN ILEN TYPE]...`**\
  The same, with a TYPE for each field: 1 is not shown, 2 cannot be changed, and 0 is neither.

- **`--editbox FILE HEIGHT WIDTH`**\
  A text of many lines, which starts as a copy of FILE. The new text is the answer, and FILE stays as it is. The last line of the answer has an end, also where that of FILE has none.

### Lists

- **`--menu TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM]...`**\
  One of several items. The answer is its TAG.

- **`--inputmenu TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM]...`**\
  The same, with a button Rename. The answer then is RENAMED, the TAG, and the new text.

- **`--checklist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...`**\
  Any of several items. STATUS is on or off. The answer is the tags of those that are on.

- **`--radiolist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...`**\
  One of several items that has the mark.

- **`--buildlist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...`**\
  Two lists. Space moves an item to the other one, ^ goes to the left list, and \$ to the right one, whose tags are the answer.

- **`--treeview TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS DEPTH]...`**\
  One item of a tree. DEPTH is how far it is from the root, which has 0.

### Numbers, dates, and files

- **`--rangebox TEXT HEIGHT WIDTH LEAST MOST START`**\
  A number from LEAST to MOST.

- **`--calendar TEXT HEIGHT WIDTH [DAY MONTH YEAR]`**\
  A date, which starts at this one, or today. The answer looks like 24/12/2026.

- **`--timebox TEXT HEIGHT [WIDTH HOUR MINUTE SECOND]`**\
  A time, which starts at this one, or now. The answer looks like 23:59:59.

- **`--fselect PATH HEIGHT WIDTH`**, **`--dselect PATH HEIGHT WIDTH`**\
  A file, or a directory. Space copies the name in a list to the line below, and what is written there is completed from the lists.

### Files and programs

- **`--textbox FILE HEIGHT WIDTH`**\
  What FILE says.

- **`--tailbox FILE HEIGHT WIDTH`**\
  The end of FILE, and what others add to it.

- **`--tailboxbg FILE HEIGHT WIDTH`**\
  The same, behind the boxes that follow. It ends with the last of them.

- **`--progressbox [TEXT] HEIGHT WIDTH`**\
  Standard input, as it comes. The box ends with it.

- **`--programbox [TEXT] HEIGHT WIDTH`**\
  The same, with OK at its end.

- **`--prgbox [TEXT] COMMAND HEIGHT WIDTH`**\
  What COMMAND writes, with OK at its end. `/bin/sh` runs it.

- **`--gauge TEXT HEIGHT WIDTH [PERCENT]`**\
  How far a job is. Each line of standard input is a new number, and the box ends with the input. After a line that is XXX come a number, a new text of one or more lines, and another XXX.

- **`--mixedgauge TEXT HEIGHT WIDTH PERCENT [TAG STATE]...`**\
  How far a job and its parts are, without waiting. A STATE is 0 for Succeeded, 1 for Failed, 2 for Passed, 3 for Completed, 4 for Checked, 5 for Done, 6 for Skipped, 7 for In Progress, 8 for nothing, and 9 for N/A. One that is negative is a number of percent, and any other text stands for itself.

## Keys

- **`Tab`**, **`Shift-Tab`**, **`Left`**, **`Right`**\
  Go to the next part of the box or the next button, or to the one before.

- **`Up`**, **`Down`**, **`+`**, **`-`**, **`Page Up`**, **`Page Down`**, **`Home`**, **`End`**\
  Move in a list, or change a date, a time, or a number.

- **`1 to 9`**, **`a letter`**\
  Go to an item of a list. A letter of a button in another color presses it where no list or line takes it.

- **`Space`**\
  Mark an item, or press a button.

- **`Enter`**\
  Press the button.

- **`Escape`**\
  Leave, without an answer.

- **`Ctrl-A`**, **`Ctrl-E`**, **`Ctrl-K`**, **`Ctrl-U`**\
  In a line of text, go to its start or its end, delete to its end, or delete all of it.

- **`/`**, **`?`**, **`n`**, **`N`**\
  In a `--textbox`, look for a text forward or backward, and for the next one or the one before.

- **`h`**, **`j`**, **`k`**, **`l`**, **`g`**, **`G`**, **`0`**\
  In a `--textbox`, scroll left, down, up, and right, or go to the top, the end, or the first column. Space and b turn pages there.

- **`F1`**\
  Show the file of `--hfile`.

- **`Ctrl-L`**\
  Paint the screen again.

## Files

The first one of `$DIALOGRC`, `~/.dialogrc`, and `/etc/dialogrc` that is there gives colors and defaults, one on each line. `--create-rc` writes one with all of them and a comment for each.

- **`aspect`**, **`tab_len`**, **`separate_widget`**, **`visit_items`**, **`use_scrollbar`**, **`use_shadow`**, **`use_colors`**\
  What the options of these names do. The last two are ON otherwise.

- **`dialog_color = (BLACK,WHITE,OFF)`**\
  The letters, what is behind them, and whether they are bold. Two more words, also ON or OFF, are for underlined and reversed. The name of another color can stand there too.

- **`bindkey WIDGET KEY ACTION`**\
  A key for one kind of box, or for all with \*. KEY is a character, `^X`, F1 to F63, or a name such as TAB, UP, and NPAGE. ACTION is `FIELD_NEXT`, `FIELD_PREV`, `FORM_NEXT`, `FORM_PREV`, HELPFILE, or LEAVE.

## Environment

- **`DIALOGRC`**\
  The file with colors.

- **`DIALOGOPTS`**\
  Options that hold for every box.

- **`DIALOG_OK`**, **`DIALOG_CANCEL`**, **`DIALOG_HELP`**, **`DIALOG_EXTRA`**, **`DIALOG_ITEM_HELP`**, **`DIALOG_TIMEOUT`**, **`DIALOG_ESC`**, **`DIALOG_ERROR`**\
  Other exit statuses.

- **`TERM`**, **`HOME`**, **`LC_ALL`**, **`LC_TIME`**, **`LANG`**, **`TZ`**\
  The kind of terminal, the home directory, the language of dates, whether the terminal shows UTF-8, and the zone for times.

## Exit status

0 for OK and Yes, 1 for Cancel and No, 2 for Help, 3 for Extra, and 255 for Escape, for a `--timeout`, and for an error.

## Notes

Text comes from outside: a control character in it is shown, as `^G` for instance, and does nothing to the terminal. A script that does not know what its text starts with puts `--` before each such word.

A signal that ends dialog leaves the terminal as it was before, and so does every other end.

A password does not get onto the screen, but the INIT of a `--passwordbox` is on the command line, where other users of the machine can see it.

## Related

[whiptail(1)](whiptail.md), [bash(1)](bash.md), [tput(1)](tput.md)

[Manual page](../../userland/man/pages/man1/dialog.1) · [All commands](README.md)
