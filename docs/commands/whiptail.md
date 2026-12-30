<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/whiptail.1. Do not edit it by hand. -->

# whiptail

Ask questions in boxes on the terminal, from a shell script.

Compared with **newt 0.52.25**, the version in Debian 13, in 51 of its [60 test cases](../../userland/whiptail/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Boxes](#boxes) · [Keys](#keys) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Ask for a name. The numbers let the box go to the terminal and the answer to the variable.

```
name=$(whiptail --inputbox 'Your name?' 8 40 3>&1 1>&2 2>&3)
```

Ask a question.

```
if whiptail --yesno 'Restart now?' 8 40; then reboot; fi
```

Write the tag of what was chosen to a file.

```sh
whiptail --menu Kernel 15 50 5 a Newest b 'The one before' 2>choice
```

Write one tag on each line.

```sh
whiptail --separate-output --checklist Install 15 50 5 vim Editor on gcc Compiler off 2>list
```

Show how far a job is.

```
for i in 10 50 90; do echo $i; sleep 1; done | whiptail --gauge Copying 7 50 0
```

## Usage

```
whiptail [OPTION]... BOX TEXT HEIGHT WIDTH [ARGUMENT]...
```

Show one box, and wait for its answer. The exit status says which button it was, and what was written or chosen goes to standard error, because the box is on standard output.

The arrow keys and Tab go from one part of the box to the next, Space marks an item, Enter answers, and Escape leaves.

A HEIGHT or WIDTH of 0 is chosen so that the text fits. A box that is larger than the terminal is made smaller. In TEXT, \\n starts a new line.

## Options

- **`--title TEXT`**, **`--backtitle TEXT`**\
  Show a text in the frame of the box, or in the first row of the screen.

- **`--ok-button TEXT`**, **`--cancel-button TEXT`**, **`--yes-button TEXT`**, **`--no-button TEXT`**\
  The text of a button.

- **`--nocancel`**\
  Leave the button Cancel out.

- **`--defaultno`**\
  Start on the button No.

- **`--default-item TAG`**\
  Start a menu on this item.

- **`--notags`**\
  Do not show the tags. The answer is still a tag.

- **`--noitem`**\
  Do not show the items. A checklist and a radiolist then have only a TAG and a STATUS for each of them, and a menu still has a TAG and an ITEM.

- **`--separate-output`**\
  Write each tag of a checklist on its own line, without quotes.

- **`--output-fd FD`**\
  Write the answer to this file descriptor. With 1, it comes behind the box in the same output.

- **`--scrolltext`**\
  Let the text scroll, with a bar at its right.

- **`--topleft`**\
  Put the box into the upper left corner.

- **`--fb`**, **`--fullbuttons`**\
  Draw the buttons with frames.

- **`--clear`**\
  Clear the screen at the end.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-v`**, **`--version`**\
  Print the version.

After `--`, a word that starts with a dash is no option but the text, a tag, or an item.

## Limits

The mouse does nothing. A few boxes look different from those of the original, whose version is in the first row. A scroll bar leaves the frame whole, a box that is too large for the terminal is cut to it, long labels of buttons make the box wider, and an infobox of its own size shows its whole text. An unknown TERM is taken for a simple terminal. A file for a `--textbox` or for colors has at most 64 MiB.

## Boxes

- **`--msgbox TEXT HEIGHT WIDTH`**\
  A message, until someone presses Ok.

- **`--infobox TEXT HEIGHT WIDTH`**\
  A message, without waiting. It stays on the screen when whiptail has ended, unless the terminal goes back to what it showed before, as xterm does.

- **`--yesno TEXT HEIGHT WIDTH`**\
  A question with the buttons Yes and No.

- **`--inputbox TEXT HEIGHT WIDTH [INIT]`**\
  A line of text, which starts with INIT.

- **`--passwordbox TEXT HEIGHT WIDTH [INIT]`**\
  A line of text that is not shown. Each character of it is a star.

- **`--textbox FILE HEIGHT WIDTH`**\
  What FILE says. With `--scrolltext` it can be longer than the box.

- **`--menu TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM]...`**\
  One of several items. The answer is its TAG. A letter goes to the next item that starts with it.

- **`--checklist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...`**\
  Any of several items. STATUS is on or off. The answer is the tags of all that have a star, each in double quotes. A quote inside a tag stays as it is, so `--separate-output` is better for tags that can have one.

- **`--radiolist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...`**\
  One of several items. Space puts the star on another one, and the answer is the TAG of the one that has it. If several are on at the start, Space takes the last of these stars, and the answer is the last one with a star.

- **`--gauge TEXT HEIGHT WIDTH PERCENT`**\
  How far a job is. Each line of standard input is a new number, and the box ends with the input. After a line that is XXX come a number, a new text of one or more lines, and another XXX.

## Keys

- **`Tab`**, **`Shift-Tab`**\
  Go to the next part of the box, or to the one before.

- **`Up`**, **`Down`**, **`Page Up`**, **`Page Down`**, **`Home`**, **`End`**\
  Move in a list or a text. At its end, Down goes on to the buttons.

- **`Space`**\
  Mark an item, or press a button.

- **`Enter`**\
  Press a button. In a list or a line of text it is the same as Ok.

- **`F12`**\
  The same as Ok.

- **`Escape`**\
  Leave, without an answer.

- **`Ctrl-A`**, **`Ctrl-E`**, **`Ctrl-K`**, **`Ctrl-U`**\
  In a line of text, go to its start or its end, delete to its end, or delete all of it.

`Ctrl-C` and `Ctrl-Z` are no signals here, and do nothing.

## Environment

- **`NEWT_COLORS`**\
  Other colors, such as `'root=white,red` `button=black,cyan`'. Between them are blanks, new lines, or colons. Each has a part, the color of its letters, and the one behind them. The parts are root, roottext, border, window, shadow, title, button, actbutton, compactbutton, checkbox, actcheckbox, entry, listbox, actlistbox, actsellistbox, textbox, emptyscale, and fullscale. The colors are black, red, green, brown, blue, magenta, cyan, lightgray, gray, brightred, brightgreen, yellow, brightblue, brightmagenta, brightcyan, white, default, and color0 to color255.

- **`NEWT_COLORS_FILE`**\
  A file with them, when `NEWT_COLORS` is not set.

- **`NEWT_MONO`**\
  Use no colors.

- **`TERM`**, **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The kind of terminal, and whether it shows UTF-8.

## Exit status

0 for Ok and Yes, 1 for Cancel and No, and 255 for Escape. An option that whiptail does not know gives 1, and any other mistake 255.

## Notes

Text comes from outside: a control character in it is shown, as `^G` for instance, and does nothing to the terminal. A script that does not know what its text starts with puts `--` before it.

A signal that ends whiptail leaves the terminal as it was before, and so does every other end.

## Related

[dialog(1)](dialog.md), [bash(1)](bash.md), [tput(1)](tput.md)

[Manual page](../../userland/man/pages/man1/whiptail.1) · [All commands](README.md)
