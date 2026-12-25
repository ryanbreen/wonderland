<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/more.1. Do not edit it by hand. -->

# more

Read text one screen at a time.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [13 test cases](../../userland/more/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Limits](#limits) · [Exit status](#exit-status) · [Related](#related)

## Examples

Page through a file from line 5 on, 12 lines at a time.

```sh
more -n 12 +5 /etc/passwd
```

## Usage

```
more [-cdeflpsu] [-n LINES] [+LINE | +/PATTERN] [FILE]...
```

Show each FILE, or standard input, a screen at a time. The last row then says how much of the file went by. Press Space to go on, q to leave, and h for a list of the commands. What was read stays above on the terminal. After the last line of the last file, more ends by itself.

The options in the variable MORE come before those of the command line. When standard output is not a terminal, more copies the files to it.

## Options

- **`+LINE`**\
  Start at that line. For example, +10 skips the first nine lines.

- **`+/PATTERN`**\
  Start at the first line that matches, with two lines before it.

- **`-n`**, **`--lines LINES`**, **`-LINES`**\
  Show that many lines at a time. The usual number is the height of the terminal, less one.

- **`-s`**, **`--squeeze`**\
  Show several empty lines in a row as one.

- **`-d`**, **`--silent`**\
  Say in the prompt which keys go on and quit. A key that does nothing brings up a hint in place of the bell.

- **`-f`**, **`--logical`**\
  Count lines and not rows, so that a long line that takes several rows is one.

- **`-l`**, **`--no-pause`**\
  Do not stop after a line with a form feed.

- **`-p`**, **`--clean-print`**\
  Clear the screen before each one.

- **`-c`**, **`--print-over`**\
  Write each screen over the one before, from the top.

- **`-e`**, **`--exit-on-eof`**\
  End after the last line. That is so in any case, except when `POSIXLY_CORRECT` is in the environment. Then more waits at the end, and q leaves it.

- **`-u`**, **`--plain`**\
  Change nothing. The original has no more to do for this option either.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Print a summary, or the version, and exit.

## Commands

A number typed first is the N below. `^X` is `Ctrl-X`.

- **`Space`**, **`Down`**, **`Page Down`**\
  Show the next screen, or N lines.

- **`z`**\
  The same, and N stays the size of a screen.

- **`Return`**\
  Show the next line, or N lines.

- **`d`**, **`^D`**\
  Show half a screen, or N lines from now on.

- **`s`**\
  Skip a line, or N lines, and show a screen.

- **`f`**, **`^F`**\
  Skip a screen, or N screens, and show the one after.

- **`b`**, **`^B`**, **`Up`**, **`Page Up`**\
  Go back a screen, or N screens.

- **`/PATTERN`**\
  Find the next line that matches, or the Nth, and show a screen from two lines before it, or from fewer when the screen has no room for both. In a line that is longer than the screen, it begins at the match. PATTERN is a basic regular expression, as in [grep(1)](grep.md). Without one, the last one counts again.

- **`n`**\
  Search again.

- **`'`**\
  Go back to where the last search began.

- **`=`**\
  Show the number of the last line on the screen.

- **`:f`**\
  Show the name of the file and that number.

- **`:n`**, **`:p`**\
  Go to the next file or to the one before, or to the Nth from here.

- **`!COMMAND`**, **`:!COMMAND`**\
  Run a command with the shell in SHELL, or with `/bin/sh`. A % in it stands for the name of the file, and a ! for the last command. Put a backslash in front of one that stands for itself.

- **`v`**\
  Edit the file with the program in VISUAL or EDITOR, or with [vi(1)](vi.md), near the middle of the screen.

- **`^L`**\
  Show the screen again.

- **`.`**\
  Do the last command again.

- **`h`**, **`?`**\
  Show these commands.

- **`q`**, **`Q`**, **`:q`**, **`^C`**\
  Quit.

## Limits

From a pipe there is no way back, so b, ', v, and `^L` only ring the bell there, and so does `:p` when no file comes before it. After `:n` or `:p`, a pipe goes on where it was left. That is so for standard input and for a FILE that is a pipe or a terminal.

While more waits for text, q, Q, and `^C` quit at once, whatever was typed before them. The other keys count when the text is there.

When LESSSECURE is in the environment and not empty, ! and v only ring the bell, as in [less(1)](less.md). The original does not look at it.

When standard error is not the terminal, more leaves the settings of the terminal alone, and every command needs Return.

These differ from the original on purpose.

- A search without a match says so and stays where it is. The original goes on by a screen, or ends when that was the last one.
- After a screen of a pipe that has nothing more yet, more shows its prompt and takes commands. It ends by itself if the pipe then ends. The original waits without a prompt.
- On a screen of three lines or fewer, or with long lines, the original can stop a search before the line that matches, and n then finds that line again.
- Standard input is shown when there is no FILE, or for `-`. The original has no `-`, shows an input that is not a terminal besides the files, and then puts the name before a single file too.
- Control characters show as `^X`, so that text cannot change the terminal. Colors, bold text, and underlined text of manual pages pass, and so does a carriage return at the end of a line.
- `:n` and `:p` take a number, which the original ignores.
- With several files and `POSIXLY_CORRECT`, more goes on to the next file after the end of one.

## Exit status

0, also when a FILE cannot be read. 1 after a wrong option.

## Related

[less(1)](less.md)

[Manual page](../../userland/man/pages/man1/more.1) · [All commands](README.md)
