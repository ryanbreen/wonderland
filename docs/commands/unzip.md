<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unzip.1. Do not edit it by hand. -->

# unzip

List, test, or extract the members of a ZIP archive.

Compared with **UnZip 6.0**, the version in Debian 13, in 125 of its [157 test cases](../../userland/unzip/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [What to do](#what-to-do) · [Environment](#environment) · [Encrypted members](#encrypted-members) · [Archives in several parts](#archives-in-several-parts) · [Limits](#limits) · [Exit status](#exit-status) · [Related](#related)

## Examples

List what is in an archive.

```sh
unzip -l docs.zip
```

Unpack one directory without its backups, somewhere else.

```sh
unzip -q docs.zip 'notes/*' -x '*.bak' -d copy
```

Print one file.

```sh
unzip -p docs.zip notes/intro
```

Check all archives here.

```sh
unzip -t '*.zip'
```

## Usage

```
unzip [-cflptuvzT] [-abBCDjKLMnoqUVWX^] [-P password] archive [pattern...] [-x pattern...]
      [-d directory]
unzip -Z [option...] archive [pattern...]
```

With no options, extract the archive in the current directory. If there is no file with its name, `.zip` is added to the name. A name with wildcards that is no file itself stands for all archives that it matches, in sorted order, so quote it. A dash is standard input.

Patterns select members by their full names in the archive, or with `-x` leave them out. Quote them, too. A star matches slashes as well. Use `--` before a pattern that begins with a dash.

Before it replaces a file, unzip asks. The answers are `y` and `n` for this file, `A` to replace all that follow, `N` to replace none, and `r` to give the member another name. At the end of standard input no more files are replaced.

A damaged member is reported and the ones after it are still unpacked. The exit status then is 2.

Files and new directories get the Unix permissions in the archive, whatever the umask. The umask limits only members from a system with no such permissions, such as Windows. Directories that exist keep their own. An MS-DOS member can have Unix permissions too, which count if they allow the owner what its MS-DOS attributes do.

## Options

- **`-d directory`**\
  Extract into this directory, which is created if its parent exists. With `-f` it is not, and if it is missing or no directory, there is nothing to replace, and the exit status is 0. It may follow the option directly, and the option may also stand behind the archive.

- **`-x pattern ...`**\
  Leave out what these patterns match. They end at a `-d` or at the end of the line.

- **`-n`**\
  Never replace a file, and do not ask.

- **`-o`**\
  Replace files without a question. A member is written beside the old file, which it replaces when its size and checksum are right.

- **`-B`**\
  Keep a file that is replaced under its name with a tilde added. A directory in the place of a member is renamed, too. As in the original, unzip then replaces without a question, even with `-n`, since nothing is lost.

- **`-j`**\
  Leave out the directories, so that all files go to one place.

- **`-q`**\
  Leave out the heading and the names of the members. With `-l`, leave out the archive and its comment, and given twice, all but the lines of the members.

- **`-P password`**\
  Use this password for encrypted members. Other users can see it in the list of processes. Without this option, unzip asks on the terminal, at most three times for a member, and tries the last answer for the others too. An empty answer that is not the password leaves out all that follow. A password that does not fit is also tried as MS-DOS would have it: from Latin-1 to code page 850.

- **`-a`**, **`-aa`**, **`-b`**\
  Convert the ends of lines, CR LF and CR, to LF, and leave out Control-Z, in members that the archive marks as text, with `-aa` in all, or with `-b` in none.

- **`-C`**\
  Ignore case in patterns, for ASCII letters.

- **`-W`**\
  Let \* and ? in patterns match no slash. Two stars do.

- **`-L`**, **`-LL`**\
  Make names lowercase that come from systems without lowercase letters, or all names. Names in Unicode stay as they are.

- **`-M`**\
  Show a screenful at a time, if standard output is a terminal. At the prompt, Enter shows one more line, Space another screenful, and q ends unzip once the links and directories that are out are complete. If nobody can answer, the rest comes at once.

- **`-K`**\
  Keep the set-user-ID, set-group-ID, and sticky bits. If the archive names an owner, a file gets the set-user-ID bit only if it has that owner, and the set-group-ID bit only if it has that group. Without `-X` or the right to change owners the bits would be those of another user. The original sets them.

- **`-X`**\
  Give files the owner and group in the archive.

- **`-D`**, **`-DD`**\
  Leave the times of directories as they are, or of files as well.

- **`-U`**, **`-UU`**\
  Show characters outside ASCII as #U and hexadecimal digits, or ignore the names that an archive has in Unicode beside the others.

- **`-V`**\
  Keep the version number at the end of a VMS name, such as ;1.

- **`-^`**\
  Keep control characters in the names of files.

- **`-F`**\
  Nothing: it is about file types on Acorn's systems, and changes nothing here, as in the original.

- **`-h`**\
  Show a summary.

A dash in front of a letter turns the option off, as in `-q-q`.

## What to do

- **`-l`**\
  List sizes, local dates, times, and names, and the totals.

- **`-v`**, **`-ll`**\
  List methods, compressed sizes, ratios, and checksums too. Alone, `-v` shows the version.

- **`-t`**\
  Unpack to nowhere, and compare the checksums.

- **`-p`**\
  Write the data to standard output, one member after the other, without any messages about them. Look at the exit status before using the result: damage can show after data are already written.

- **`-c`**\
  The same, with the name of each member in front of it.

- **`-f`**\
  Replace files that are older than their members. Files that are not there stay away.

- **`-u`**\
  Replace older files, and create the ones that are not there.

- **`-z`**\
  Show the archive's comment.

- **`-T`**\
  Give the archive the time of its newest member.

- **`-Z`**\
  Work as [zipinfo(1)](zipinfo.md). This has to be the first option, and the letters behind it are zipinfo's.

## Environment

- **`UNZIP`**, **`UNZIPOPT`**\
  Options that go before the ones on the command line. The second counts if the first is not set or empty. Quotes hold words together.

## Encrypted members

The traditional encryption keeps out only a casual reader. The method that WinZip published as AE-1 and AE-2, with AES and keys of 128, 192, or 256 bits, is a strong one. The original unzip leaves such members out, so other programs need another tool for them, such as 7z. Their data have a code that shows any change. It is at the end, so with `-p` and `-c` the data are written before it is checked. Look at the exit status.

The strong encryption of PKWARE is not supported.

## Archives in several parts

[zip(1)](zip.md) with `-s` writes NAME.z01, NAME.z02, and so on, and NAME.zip as the last part. Name the last one, with the others in the same directory. A file with all parts one after the other works as well, if all but the last have the same size. The original unzip gets only at members that are wholly in the last part, and so does this one if a part is missing.

Some archives in parts do not open. If all disks of a set have a file of the same name, give the files the names above first. If a program just cut a whole archive in pieces, such as NAME.zip.001, join them with [cat(1)](cat.md).

## Limits

Members that are stored, or packed with deflate, Deflate64, bzip2, LZMA, or xz, are unpacked, and so are those from old archives that are packed with shrink or implode. Those packed with reduce, PPMd, WavPack, or a method of PKWARE or IBM are left out, with exit status 81.

The option `-:` is refused. So are `-O`, `-I`, and `-i`, which name a character set in some versions of unzip. Debian's does not have them.

Names keep the bytes that the archive has, whatever the locale, with one exception. The names and comments of members from MS-DOS, OS/2, and version 5.0 of Windows NT go from code page 850 to Latin-1, as in the original. Those that are UTF-8 or have a character that Latin-1 lacks stay as they are, while the original changes them to something else.

A directory of the destination that is a symbolic link already is followed, as in the original. unzip cannot know whether you made it or an archive that was unpacked before, so use a new directory for each archive that you do not trust. A link that takes the place of a directory while unzip is at work, after unzip has made that directory, is not followed. What belongs there is left out, with exit status 2.

LZMA and xz may use 72 MiB of memory. An archive on standard input is kept in memory, and may have 256 MiB. The targets of symbolic links to extract may take up to 64 MiB in all.

Where Info-ZIP's unzip can lose or misplace files, this one is stricter:

- A damaged file is not written, so an older file of that name stays. Use `-p` to get at what is left of the data. A size that is not the one in the directory is damage, too.
- No member leaves the extraction directory. Slashes in front of a name and parent directories in it are left out, with a warning. Symbolic links are made last, wherever they lead, and no member of the archive goes through one. Nor does a member of a later archive that the same command unpacks, which the original writes to the place where the link leads.
- If members share data in the archive, nothing is unpacked, and the exit status is 12.
- A name that is too long is an error, and is not shortened.
- A failure to write to standard output is reported.
- After q at the prompt of `-M`, or another failure that ends it early, unzip still makes the symbolic links that it has announced, and gives the directories their modes and times, with an exit status other than 0 if that fails. The original leaves a plain file in the place of each link.

When the caller ignores SIGPIPE and the reader of standard output goes away, `-p` and `-c` end with an error, because the reader did not get the whole of the members. The original says nothing and ends with status 0. Lists and messages that nobody reads are no error in either.

## Exit status

- **`0`**\
  Success.

- **`1`**\
  There were warnings, but the members are fine. This includes members with a wrong password if others were unpacked, and the end of standard input at a question.

- **`2`**\
  Something in the archive is damaged, or a file could not be written.

- **`3`**\
  The archive is damaged too much to go on.

- **`5`**\
  There was no terminal to ask for a password on.

- **`9`**\
  There is no such archive, or it is none.

- **`10`**\
  The command line can not be used.

- **`11`**\
  No member matches.

- **`12`**\
  Members share data, as in a ZIP bomb.

- **`50`**\
  The disk is full. The original asks whether to go on, and ends with status 0 when standard output is what has no room.

- **`81`**\
  A member has an unsupported method or encryption.

- **`82`**\
  No member could be unpacked with the password.

## Related

[cpio(1)](cpio.md), [funzip(1)](funzip.md), [gzip(1)](gzip.md), [tar(1)](tar.md), [zip(1)](zip.md), [zipinfo(1)](zipinfo.md)

[Manual page](../../userland/man/pages/man1/unzip.1) · [All commands](README.md)
