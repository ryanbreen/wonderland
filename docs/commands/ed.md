<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ed.1. Do not edit it by hand. -->

# ed

Edit a file with numbered line commands.

Compared with **GNU ed 1.21.1**, the version in Debian 13, in 79 of its [80 test cases](../../userland/ed/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Change a word throughout the file, print matching lines and save.

```
1,$s/one/ONE/g
g/ONE/p
w
q
```

## Usage

```
ed [-s] [-p PROMPT] [FILE]
```

Commands act on the current line unless given an address or range. Use \$ for the last line and 1,\$ for the whole buffer.

## Options

- **`-s`**\
  Omit file byte counts and shell completion notices.

- **`-p PROMPT`**\
  Print PROMPT before reading a command.

- **`-E`**\
  Use extended regular expressions.

## Commands

Use a to add lines after the address, i to insert before it or c to replace the selected lines. Finish input with a line containing only a period. Use p to print, d to delete, and u to undo a change.

x puts the lines behind the address that the last d, y, c, j, or s took away, copied, or replaced. Of several lines that one s changed, that is the last. Another file, read with e, leaves nothing to put. u goes back over the last command that can change the text, and over a u. After one that changed nothing, such as an a without lines or an s without a match, there is nothing to undo.

Run a shell command with ! followed by its text. A % in it is the name of the file, in single quotes where the shell would split the name or act on it, as it does with a number in front of > or \<; the original puts the bare name there. Write the buffer with w and leave with q. An unwritten change causes a warning on the first q.

A command after !, r !, or e ! reads its input where the script goes on, so !sort sorts the lines after it, and ed goes on after what the command read.

Commands in a file stop at the first error, and those from a pipe go on after it. Either way ed then ends with status 1. A last command without a newline runs, where the original leaves it out, and a w there writes nothing. A script that ends inside a command that goes on to the next line is an error, and that command does not run.

g/RE/COMMANDS runs its commands on each matching line, and one u then takes back all that g changed. A u or an e among those commands acts there. The commands after it in the list still run, for the text that is there then, and the lines after this one get no turn. V and G show each line and ask for its commands. They may be followed by p, l, or n, which says how a line is shown.

A backslash at the end of a line takes the list of g and v, the text of s, a shell command, and the name of a file on to the next line. Where the address of g, v, or s is wrong, it does not, and the next line is a command of its own. In a list, z and an empty line start at the line that was found, so g/RE/z3 shows two more lines after each match.

An I after a pattern, as in /two/I, g/two/I, and s/two/2/I, finds letters in either case. An empty pattern stands for the last one, and finds what that one does, so it takes no I.

A FILE that is not there gives the buffer its name, and w writes it. The first change to a file that cannot be written brings a warning. s/RE/TEXT/ takes the suffixes g, I, a count in place of g, and p, l, and n, each once. A match of no characters does not move on, so s/x\*/-/g is refused as an infinite loop on a line where one stands before the end. s alone repeats the last substitution, and there g and p turn those suffixes around. Another character can stand for the slashes. Inside, a backslash before it stays in the expression, so with | the pattern a\\|b is a or b.

## Environment

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first one that is not empty sets what a character is. In `C` and `POSIX`, and without any of them, each byte is one, and those outside ASCII are in no class. Otherwise text is UTF-8, also under a name that the original does not find installed and reads as C.

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose sequence says what is in a range such as \[a-c], as [grep(1)](grep.md) says, but \[0-9] also has the other digits and fractions that are between those two there.

## Limits

An equivalence class such as \[\[=a=]] has that letter in both cases and with its accents where the locale of a language is installed as a compiled file, as on Linux. On other systems it has its one character alone. An element of several characters, such as \[\[.ch.]] in Czech, is refused everywhere.

A file that e cannot read leaves the buffer as it is, where the original empties it.

w does not replace a file that is there and could not be read when it gave the buffer its name, not under another spelling of the name either, until e or r reads the file. The original replaces it. Write to another file, or add to this one with W.

w puts a new file in the place of the old one, with its owner, group, permissions, access control list, and extended attributes. Where that cannot be, as for a file with two names or in a folder where you cannot make files, it writes in place, and the old text is in a copy until the new one is on the disk. The copy is FILE\~, or FILE\~.NUMBER if there is one already, in the folder of the file, or in `/var/tmp` or `/tmp`, and only a crash or a kill leaves it there. If no copy can be made, w writes nothing. On FreeBSD access control lists are not kept.

[Manual page](../../userland/man/pages/man1/ed.1) · [All commands](README.md)
