<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sed.1. Do not edit it by hand. -->

# sed

Edit a stream with addressed commands.

Compared with **GNU sed 4.9**, the version in Debian 13, in all of its [159 test cases](../../userland/sed/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Print lines 2 to 5.

```sh
sed -n '2,5p' notes
```

Replace a word in a file, and keep the old one as notes.bak.

```sh
sed -i.bak 's/draft/final/g' notes
```

Remove empty lines.

```sh
sed '/^$/d' notes
```

## Usage

```
sed [OPTION]... SCRIPT [FILE]...
```

Read a record into the pattern space, run the script and normally print the result. Use a line number, /pattern/ or a range before a command. 0\~3 selects every third line and an address followed by ,+N includes N more lines.

Use s/old/new/g to replace every match, y/abc/ABC/ to map characters, p to print and d to discard. Commands a, i and c append, insert and replace text. F prints the file name, z clears the pattern space and e runs a shell command.

## Options

- **`-e SCRIPT`**, **`-f FILE`**\
  Append instructions in option order in place of the positional script.

- **`-n`**, **`--silent`**, **`-E`**, **`-r`**\
  Disable automatic printing with `-n`. Use `-E` or `-r` for extended expressions. They count for the scripts after them, as `--posix` does, so give them before `-e` and `-f`.

- **`-i[SUFFIX]`**, **`--follow-symlinks`**\
  Replace each file. Attach a suffix for a backup. A star in it expands to the file name. Request link following to edit the target.

- **`-s`**, **`-z`**, **`--zero-terminated`**, **`-u`**, **`-b`**\
  Restart ranges for each file, read NUL records, flush promptly or select native byte streams.

- **`-l N`**, **`--debug`**, **`--posix`**\
  Set the wrap width of the l command, trace execution, or keep to what POSIX defines. The trace goes to standard output, also with `-i`, so the files get nothing of it. With `--posix` the commands e, F, Q, R, T, v, W, and z, the flags I, M, and e, the addresses FIRST\~STEP, 0, +N, and \~N, one-line text for a, c, and i, the case conversions, and the expression operators \\w, \\b, \\+, and their kind are not special, and N at the end of the input prints nothing. The commands =, a, i, l, q, and r take one address at most.

- **`--sandbox`**\
  Reject the commands e, r, and w, their variants R and W, and the flags e and w, before any input is read and before any file is opened for writing. It counts for the whole command line, wherever it stands. In the original, it counts only for the scripts after it, and one before it can empty a file or run a command.

## Environment

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first one that is not empty sets what a character is. In `C` and `POSIX`, and without any of them, each byte is one, and those outside ASCII are in no class and have no case. Otherwise text is UTF-8, also under a name that the original does not find installed and reads as C.

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose sequence says what is in a range such as \[a-c], as [grep(1)](grep.md) says.

## Limits

A search with a back-reference ends with an error when one pattern space takes more than 50 million steps, as pattern spaces of many thousand characters can. The original has no such limit.

Where each byte is a character, \\U, \\L, \\u, and \\l leave a byte outside ASCII as it is. The original can replace it with the byte 255. An expression that matches nothing matches between characters, and not inside one as in the original.

A range with an end outside ASCII, such as one from a-grave to u-umlaut, goes by the numbers of the characters in C.UTF-8. The original refuses it there.

An equivalence class such as \[\[=a=]] has that letter in both cases and with its accents where the locale of a language is installed as a compiled file, as on Linux. On other systems it has its one character alone. An element of several characters, such as \[\[.ch.]] in Czech, is refused everywhere.

A back-reference to a group that a repetition with a bound took from an empty text, as in (\$)+\\1 or (b\*){2}\\1, matches an empty text, as POSIX says. The original finds nothing for these, and does match (b\*)+\\1. A round without text right after one with text does not count, so \\2 is the last field in ((\[^,]\*)\*,){2}\\2. The original lets it be empty too. In the new text of an s command such a group is always empty there: s/((\[^,]\*)\*,){2}/\[\\2]/ makes \[]two of one,two,two, and \[two]two here.

With `--posix`, w `/dev/stdout` writes each line in its place among the others, as it does without that option. The original then opens the file behind it once more: in a pipe its lines come before those of p, and in a redirected file both write over each other, so that text is lost.

In UTF-8, no pattern matches the bytes of a surrogate (U+D800 to U+DFFF) or of a code above U+10FFFF. In the original an expression such as a\[^x]b matches the second kind.

With the flag I, the nine old shapes of Cyrillic letters, U+1C80 to U+1C88, are letters without case. In the original one of them in an expression also stands for the letter of today, and that letter stands for it only in a line that has the letter of today too.

`--debug` shows the commands as they are written. The original shows them as it reads them: with \\x41 as A, a new line in the new text as itself, and most backslashes of an expression twice. After g it shows the hold space, and here the pattern space.

A script with an error writes nothing. The original has by then made or emptied the files of the w commands before the error. After \$, F names the file of the line here. The original names the next one where the line is the last of its file.

With `-i`, a file with other text loses its set-user-ID and set-group-ID bits. The original keeps them. Its owner, its group, its other rights, and its access control list stay.

\\b, \\B, \\\<, and \\> take no operator such as \*. The original accepts one in a basic expression, and then finds nothing.

The options are those of GNU. So a script for the sed of macOS that has `-i` '' needs `-i` alone here.

## Related

[grep(1)](grep.md), [awk(1)](awk.md)

[Manual page](../../userland/man/pages/man1/sed.1) · [All commands](README.md)
