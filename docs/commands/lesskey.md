<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lesskey.1. Do not edit it by hand. -->

# lesskey

Choose the keys and variables of less.

Compared with **GNU less 668**, the version in Debian 13, in 10 of its [13 test cases](../../userland/lesskey/suite).

> [!NOTE]
> **Limits:**
>
> - A section of more than 4096 bytes does not fit in a compiled file. lesskey says so, and writes nothing.
> - The original adds the VALUE of += to the last variable of the file, whatever its name. Here it goes to the one that is named.
> - less says that the osc8 actions are not available.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [The source](#the-source) · [Actions](#actions) · [Exit status](#exit-status) · [Related](#related)

## Examples

Give less two more keys, and let it start with line numbers.

```
$ cat ~/.lesskey
\ke      goto-end
x       toggle-option S\r
#env
LESS = -N
```

Compile the same file for `-k`.

```sh
lesskey -o keys ~/.lesskey
less -k keys document
```

## Usage

```
lesskey [-o FILE] [--] [SOURCE]
```

[less(1)](less.md) reads this form itself, from `~/.config/lesskey` or `~/.lesskey`, so lesskey is only needed for the `-k` option of less and for an older less. It reads SOURCE, or `.lesskey` in the home directory, or standard input if SOURCE is a dash, and writes a compiled file.

## Options

- **`-o FILE`**, **`--output=FILE`**\
  Write to FILE. Without this, the file is the one that LESSKEY names, or `.less` in the home directory.

- **`--help`**\
  Print a short help.

- **`-V`**, **`--version`**\
  Print the version.

## The source

A line #command, #line-edit, or #env starts a section. What comes before the first of them is a #command section. Empty lines and other lines that start with # are left out.

In #command and #line-edit, a line has the keys, a space, and the name of an action. What follows the name is typed in after it, but for quit its first character is the exit status of less. A line #stop turns off all other keys of its section.

A ^ makes a control key of the next character. `^?` is the same key as `^_`, and \\177 is Delete. \\b, \\e, \\n, \\r, and \\t are Backspace, Escape, a line feed, Return, and Tab, and up to three octal digits after a \\ give a byte. A \\ before another character takes it as it is, which a space, #, ^, and \\ need. These stand for the keys that send more than one character:

```
\ku \kd \kl \kr   the arrow keys             \kL \kR   the same with Ctrl
\kU \kD \kh \ke   Page Up and Down, Home, End
\ki \kx \kX       Insert, Delete, and Delete with Ctrl
\kb \kB \kt \k1   Backspace, the same with Ctrl, Shift-Tab, and F1
```

In #env, NAME = VALUE sets a variable for less, and NAME += VALUE puts VALUE behind what an earlier line of the file gave it. `${NAME}` in a VALUE is another variable, and `${NAME/OLD/NEW}` is that with NEW in every place of OLD.

A line can start with #version, a comparison, and a number, as in "#version >= 600 x quit". The rest of it counts only if that is true for 668, the version of less whose keys these are. The comparisons are =, !=, \<, >, \<=, and >=.

## Actions

In #command:

back-bracket back-line back-line-force back-screen back-scroll back-search back-window clear-mark clear-search debug digit display-flag display-option end-scroll examine filter first-cmd firstcmd flush-repaint forw-bracket forw-forever forw-line forw-line-force forw-screen forw-screen-force forw-scroll forw-search forw-until-hilite forw-window goto-end goto-end-buffered goto-line goto-mark help index-file invalid left-scroll next-file next-tag no-scroll noaction osc8-back-search osc8-forw-search osc8-open percent pipe prev-file prev-tag pshell quit remove-file repaint repaint-flush repeat-search repeat-search-all reverse-search reverse-search-all right-scroll set-mark set-mark-bottom shell status toggle-flag toggle-option undo-hilite version visual

In #line-edit:

abort back-complete backspace delete down end expand forw-complete home insert invalid kill-line left literal right up word-backspace word-delete word-left word-right

## Exit status

0 after the file was written, and 1 if a line is wrong or a file cannot be read or written.

## Related

[less(1)](less.md)

[Manual page](../../userland/man/pages/man1/lesskey.1) · [All commands](README.md)
