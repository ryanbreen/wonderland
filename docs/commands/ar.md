<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ar.1. Do not edit it by hand. -->

# ar

Build, inspect, and extract static libraries.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 55 of its [65 test cases](../../userland/ar/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Operations](#operations) · [Modifiers](#modifiers) · [Scripts](#scripts) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Make a library from two object files, with an index for the linker.

```sh
ar rcs libmath.a sum.o mean.o
```

List what is in it.

```sh
ar tv libmath.a
```

Take one file out, into the directory build.

```sh
ar x --output build libmath.a sum.o
```

## Usage

```
ar [-]OP[FLAGS] [OPTIONS] [POSITION] [COUNT] ARCHIVE [MEMBER ...]
ar -M [OPTIONS] < SCRIPT
```

Choose an operation letter and combine it with modifiers in either order. An initial dash is optional. Other options can stand anywhere before a double dash. Member names are byte strings. Updates follow archive symlinks and stage the result beside the target. The completed file replaces the target by rename, with its owner, mode, and attributes. A file with several hard links is written in place, and so is one whose owner or attributes a new file cannot get. If that fails, the message names the staged file, which stays.

## Operations

- **`r`**\
  Replace matching members in place and append new files.

- **`q`**\
  Append files even if their names already occur. Use qs for replacement.

- **`d`**\
  Remove named members. Like r, q, and m, it makes an archive that is not there.

- **`m`**\
  Move named members to the end or to a position selected below.

- **`s`**\
  Rebuild the ELF symbol index. This can also accompany an operation.

- **`t`**\
  List member names. Add v for permissions, owner, group, size, and UTC date. Add O to see hexadecimal data offsets. On a terminal, control characters in names appear as backslash escapes. Other output keeps the exact bytes.

- **`p`**\
  Copy selected member bytes to standard output in operand order.

- **`x`**\
  Extract selected members. Without names, x, p, and t use archive order. Extraction requires existing parent directories. Absolute paths, parent traversal, and symbolic links in member directory components are rejected. A replacement gets a new inode and only ordinary permission bits. An archive that may not be written to is not replaced.

## Modifiers

- **`a`**, **`b`**, **`i`**\
  Supply POSITION before ARCHIVE. Place members after that name with a, or before it with b or i.

- **`c`**\
  Suppress the creation notice.

- **`D`**, **`U`**\
  D is the default. New members get mode 0644, owner and group IDs of zero, and the Unix epoch. U records file metadata instead.

- **`u`**\
  With r, replace only if the file is newer than the stored member. The date of a member that D stored is the epoch, so any file is newer: without U, ar warns that u is of no use, and goes by the dates all the same.

- **`f`**, **`P`**\
  Use f to shorten names to 15 bytes. Use P to store and compare paths instead of base names.

- **`N`**\
  Supply a positive COUNT before ARCHIVE to delete or extract that occurrence of a repeated name. Counting starts at one.

- **`o`**\
  Restore member modification times during extraction.

- **`S`**\
  Omit the index. Run ar s before linking.

- **`v`**\
  Show actions, detailed listings, or headings before printed data.

- **`T`**, **`--thin`**\
  Create a thin archive. Keep the referenced files available relative to the archive. Thin archives support printing but cannot be extracted. Members are added to a thin archive with this option only, and to another without it only.

- **`l LIST`**, **`--record-libdeps LIST`**\
  Store linker arguments in a library dependency record, the member `__.LIBDEP`. It counts as one more file, after the first. Quote LIST as one argument.

- **`--output DIR`**\
  Extract under DIR with x.

- **`@FILE`**\
  Take more arguments from FILE. White space divides them, except in quotes and after a backslash. If FILE does not open, the word stands for itself.

- **`V`**, **`--version`**, **`h`**, **`--help`**\
  Print the version or a usage summary.

## Scripts

With M, ar follows the commands on standard input, one on a line, and takes no operands. A command is in capital or in small letters. Blanks or commas divide names. A line that ends with a blank and a + goes on in the next one, and a \* or a ; starts a comment.

- **`CREATE ARCHIVE`**, **`OPEN ARCHIVE`**\
  Start a new archive, or one with the members of an old one. Nothing is written yet.

- **`SAVE`**\
  Write the archive that was started. Without this, a script changes no archive. A script always writes an archive with the data in it, whatever `--thin` says, like GNU ar. The members of a thin archive are copied from their files.

- **`ADDMOD FILE ...`**\
  Add files, before the other members.

- **`ADDLIB ARCHIVE [(MEMBER ...)]`**\
  Add the members of another archive, or those that are named, before the others. When all are added, the last one comes first.

- **`DELETE MEMBER ...`**, **`REPLACE FILE ...`**, **`CLEAR`**\
  Remove members, put files in the place of the members with their names, or remove all.

- **`EXTRACT MEMBER ...`**\
  Write members to files in the current directory.

- **`LIST`**\
  List the members so far, those from an archive with their permissions, owners, sizes, and dates. The commands after it act as with VERBOSE.

- **`DIRECTORY ARCHIVE [(MEMBER ...)] [FILE]`**\
  List the members of any archive, to a file if one is named.

- **`VERBOSE`**\
  Turn longer lists and the names of extracted members on, or off again. The option v turns them on from the start.

- **`END`**\
  End the script.

## Exit status

The status is 0 when all went well, 1 for an error, and 9 when an archive, or a file or a member that a script names, is missing.

## Limits

The reader accepts BSD extended names and GNU long names. Member data streams through the command. The member directory, name tables, symbol index, and current object's ELF tables must fit in memory. Indexed member offsets must fit in 32 bits. On macOS, a new file does not get the access control list of the old one. `--target` takes the name of a format, and `--plugin` that of a file, for scripts that give them. Neither changes anything: the format is read from each member, and the names in objects that GCC made for link-time optimization are found without its plugin. Of an object made with `-ffat-lto-objects`, the index has also what only its machine code defines, such as a name from an asm statement. The original leaves that out, and a program that needs it does not link.

Some cases differ from GNU ar 2.44, which can lose members in them:

- **An archive that is cut off**\
  The members before the cut are listed, printed, and extracted. Then ar says what is wrong, and the status is 1. GNU ar is silent when the cut is in a header, and lists a member that is not whole without a word. Such an archive is never changed or added to another.

- **A script with a syntax error**\
  The script ends there with status 1. GNU ar goes on, and saves the archive without the member of that line, with status 0. It also leaves a temporary file behind when a script does not save.

- **A thin archive whose files have changed**\
  Where a script copies a member of one, it takes all that the file has now. GNU ar cuts a file that has grown to its old size, and one that has shrunk spoils the members after it, both with status 0.

- **Names in a script**\
  A name can have any character but a blank, a comma, a parenthesis, a quote, a \*, or a ;. Quotes are passed over. GNU ar passes over most other marks too, which takes them out of the name. On a terminal there is no prompt, and an error ends the script.

- **A reader that goes away**\
  When the caller ignores SIGPIPE, p ends with an error if its output was cut short. GNU ar does so only for more than it keeps in memory, and ends with status 0 for a small member.

## Related

[nm(1)](nm.md), ar(5)

[Manual page](../../userland/man/pages/man1/ar.1) · [All commands](README.md)
