<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zip.1. Do not edit it by hand. -->

# zip

Create, change, or repair a ZIP archive.

Compared with **Zip 3.0**, the version in Debian 13, in 102 and with **UnZip 6.0**, the version in Debian 13, in 3 of its [111 test cases](../../userland/zip/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Actions](#actions) · [Choosing files](#choosing-files) · [Storing](#storing) · [Output](#output) · [Messages](#messages) · [Environment](#environment) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Pack a directory.

```sh
zip -r docs.zip docs
```

## Usage

```
zip [ option ... ] archive [ file ... ] [ -x pattern ... ] [ -i pattern ... ]
```

Add the files to the archive, or replace the entries that it has for them. An archive name without a dot gains `.zip`. Use a dash as the archive for standard output, or as a file for standard input. If that is a regular file, its entry has the time and the mode of the file. An archive is replaced only after the new one has been written.

Options can stand anywhere, and long ones can be cut short. A value follows its option directly, after =, or as the next argument. Quote patterns, so that zip and not the shell expands them: ? is any character, \* any number of them with slashes too, and \[a-f] one of a list.

## Actions

- **`-u`**, **`--update`**\
  Replace entries that are older than their files, and add new files.

- **`-f`**, **`--freshen`**\
  Replace entries that are older than their files. Without names, look at every entry.

- **`-FS`**, **`--filesync`**\
  Make the archive match the files: replace changed entries, and delete those without a file. The entries of files that cannot be reached stay, as do those below a directory that cannot be read. A name matches in any spelling: ./a and .//a are the file a.

- **`-d`**, **`--delete`**\
  Delete the entries that match the names or patterns. A word such as `[Content_Types].xml` is a name when a file here has it, or when it matches no entry as a pattern. Bytes that a transfer has added behind the archive go too, as with every change. A date of `-t` or `-tt` limits what the names delete. Without a name nothing is deleted, but a copy that `--out` makes has only the entries of those dates. The options `-c`, `-m`, `-r`, `-R`, and `-z` have no use here, and zip says so.

- **`-U`**, **`--copy-entries`**\
  Copy the matching entries to the archive named by `--out`.

- **`-A`**, **`--adjust-sfx`**\
  Correct the offsets of an archive that stands behind other data, such as a self-extracting one.

- **`-J`**, **`--junk-sfx`**\
  Remove the data in front of an archive.

- **`-F`**, **`--fix`**\
  Repair an archive whose directory is mostly whole, and write it to `--out`.

- **`-FF`**, **`--fixfix`**\
  Search a damaged archive for entries, and write those that are whole to `--out`.

- **`-sf`**, **`--show-files`**\
  List the entries that the command would work on, and stop. Without files, list the archive.

- **`-su`**, **`--show-unicode`**, **`-sU`**, **`--show-just-unicode`**\
  The same, with the Unicode names escaped beside the plain ones, or instead of them.

## Choosing files

- **`-r`**, **`--recurse-paths`**\
  Descend into directories.

- **`-R`**, **`--recurse-patterns`**\
  Descend from the current directory, and take the files that match the patterns.

- **`-i`**, **`--include`**, **`-x`**, **`--exclude`**\
  Take only the names that match a pattern, or leave them out. A pattern is taken without / and ./ in front, as a name is, here and with `-d`, `-U`, and `-R`. A name with @ in front is a file of patterns, one on each line. The list ends at the next option or at a separate @. Without names of files, the patterns choose among the entries for `-f`, `-u`, `-U`, and `-F`, and for `--out` alone.

- **`-@`**, **`--names-stdin`**\
  Read names from standard input, one on each line.

- **`-t date`**, **`--from-date`**, **`-tt date`**, **`--before-date`**\
  Take files changed on or after the date, or before it. Write mmddyyyy or yyyy-mm-dd.

- **`-D`**, **`--no-dir-entries`**\
  Make no entries for directories.

- **`-y`**, **`--symlinks`**\
  Store symbolic links as links. Otherwise zip stores what a link leads to, so a directory that is reached in two ways is stored under both names. A directory that holds itself is left out there.

- **`-FI`**, **`--fifo`**\
  Read named pipes, which are skipped otherwise.

- **`-MM`**, **`--must-match`**\
  Stop when a name matches nothing or a file cannot be read.

- **`-nw`**, **`--no-wild`**\
  Take names and patterns literally.

- **`-ws`**, **`--wild-stop-dirs`**\
  Stop \* at a slash. Write \*\* to go across.

- **`-RE`**, **`--regex`**\
  Accepted; patterns always allow \[list], unless `-nw` is given.

## Storing

- **`-0 ... -9`**\
  Store without compression, or compress from the fastest to the smallest. The default is 6. After `-0`, only `-Z` turns compression on again. A file that would not shrink is stored.

- **`-Z method`**, **`--compression-method`**\
  Use store, deflate, or bzip2.

- **`-n suffixes`**, **`--suffixes`**\
  Store files with these suffixes, such as `.gif:.zip`.

- **`-j`**, **`--junk-paths`**, **`-p`**, **`--paths`**\
  Store only the last part of each name, or the whole. The whole is the default. The patterns of `-i` and `-x` are for whole names all the same. A name that no file has is a pattern for entries, and only its last part counts.

- **`-k`**, **`--DOS-names`**\
  Shorten names to eight characters and three, and mark the entries as made by MS-DOS.

- **`-l`**, **`--to-crlf`**, **`-ll`**, **`--from-crlf`**\
  Turn the line ends of text into CR LF, or CR LF into LF. The original `-ll` also drops a final `Ctrl-Z` or CR.

- **`-X`**, **`--no-extra`**\
  Leave out the owner and the times in seconds.

- **`-e`**, **`--encrypt`**, **`-P password`**, **`--password password`**\
  Encrypt the files that are added. `-e` asks for the password twice on the terminal. With `-P`, other users can see it in the list of processes; messages and the log don't show it. `-T` needs the same option to test an encrypted archive.

- **`-fd`**, **`--force-descriptors`**\
  Put the sizes and the checksum of each new file behind its data, as in a stream, where nothing can be written again. A file that would not shrink is compressed all the same.

- **`-fz`**, **`--force-zip64`**\
  Use the fields of ZIP64 for each new file, whatever its size. With `-fz-` a file of unknown size, such as standard input, gets none, and the command fails if it grows to 4 GiB.

- **`-c`**, **`--entry-comments`**, **`-z`**, **`--archive-comment`**\
  Read one line for each entry as its comment, or an archive comment up to a line with a single dot.

- **`-UN=action`**, **`--unicode`**\
  Say what to do when a Unicode name does not belong to its entry: quit, warn, ignore, or no. escape writes such characters as #U and their number, and utf8 stores names in UTF-8.

## Output

- **`-O file`**, **`--out`**, **`--output-file`**\
  Write a new archive, and leave the old one alone. The file cannot be the old archive or one of its volumes.

- **`-DF`**, **`--difference-archive`**\
  Write only new and changed files to `--out`.

- **`-g`**, **`--grow`**\
  Add to the archive.

- **`-s size`**, **`--split-size`**\
  Split the archive into volumes of this size, at least 64k. They are named `.z01`, `.z02`, and so on, and the last one `.zip`. `-s` 0 with `--out` joins them. No volume is kept when one would replace another, or a file named as an input, even one that is left out.

- **`-sv`**, **`--split-verbose`**\
  Report each volume.

- **`-sp`**, **`--split-pause`**, **`-sb`**, **`--split-bell`**\
  Wait for Enter before each new volume after the first, and ring the bell of the terminal too.

- **`-b dir`**, **`--temp-path`**\
  Put the temporary file in this directory.

- **`-o`**, **`--latest-time`**\
  Give the archive the time of its newest entry.

- **`-T`**, **`--test`**\
  Test the new archive before it replaces the old one.

- **`-TT command`**, **`--unzip-command`**\
  Use this command for `-T`. The archive's name goes in place of {}, or at the end. The volumes of a split archive stand beside it.

- **`-m`**, **`--move`**\
  Delete the files after the archive is in place. Nothing is deleted when the archive fails, or when its test does. A file that another program changed or replaced since it was read stays, and so does one that got a new mode, owner, or name: zip then ends with status 18. A link to a directory stays, also when the directory is deleted.

## Messages

- **`-q`**, **`--quiet`**, **`-v`**, **`--verbose`**\
  Say less, or more.

- **`-db`**, **`-dc`**, **`-du`**, **`-dv`**\
  Show the bytes, entries, original sizes, and volume numbers. A dash behind one turns it off.

- **`-dd`**, **`-dg`**, **`-ds size`**\
  Show a dot for each 10 MiB, or for each size, of every file or of the whole archive.

- **`-lf file`**, **`--logfile-path`**, **`-la`**, **`--log-append`**, **`-li`**, **`--log-info`**\
  Write a log, add to an old one, and include the messages.

- **`-sc`**, **`--show-command`**\
  Show the command line, and stop.

- **`-sd`**, **`--show-debug`**\
  Show each step of the work.

- **`-h`**, **`-h2`**, **`-L`**, **`-so`**, **`-v`**\
  Alone, show help, more help, the license, the options, or the version.

## Environment

The words in ZIPOPT and ZIP are read in front of the command line.

## Exit status

- **`0`**\
  The archive is complete.

- **`3`**\
  The archive is damaged.

- **`8`**\
  The test of the new archive failed.

- **`9`**\
  `-sc` ended the command.

- **`12`**\
  There was nothing to do.

- **`14`**\
  The archive could not be written, as on a full disk.

- **`15`**\
  The archive cannot be put in its place.

- **`16`**\
  The options are wrong.

- **`18`**\
  A file or a directory could not be read, or its reading failed on the way. The others are in the archive, except with `-MM`. Each one that is missing is named on standard output. A directory, and with `-q` every one of them, is named on standard error.

## Limits

File contents pass through fixed-size buffers. Memory for names and directory records grows with the number of members. Large files, large offsets, and long streams of unknown size use ZIP64. Use a ZIP64 reader for these archives.

With `-r`, zip takes the names in a folder in sorted order. The original takes them in the order in which the file system lists them.

Encryption is the traditional kind of PKWARE's APPNOTE, which every unzip can read. It is weak: whoever knows some of the plain data can find the rest. Use another program for secrets. Names, sizes, and times are not encrypted. Entries that are in the archive already stay as they are. AES is not supported.

Entries whose method or encryption zip cannot make or read move from archive to archive as they are. If the directory is lost, `-FF` takes what a reader needs to know about AES, and the names in Unicode, from the entries themselves. The original writes other bytes there.

`-A` also puts an archive right that has plain bytes in front of it, where the original finds no archive.

The original ends with status 0 when it cannot list a directory, and with `-FS` it deletes the entries below it. This zip ends with status 18, and keeps them. It does the same for a name that matches an entry whose file cannot be reached.

With `-FS` and `-MM`, a symbolic link that leads nowhere, or a name whose file is gone, ends the run with status 18, and the archive stays, also when an entry has the name. This goes for each entry that a pattern matches. The original deletes the entry.

`-FS` compares the time and the size of a file, and with `-y` also the target of a link. The original keeps the old target when the link has changed within a second and the new target is as long.

When a file has taken the place of a folder in the archive, or a folder that of a file, zip says so, keeps the entry as it is, and ends with status 18. The original can write a damaged entry there, and with `-FS` it loses the entry.

A name that starts with a slash can also match entries, which have no such slash. zip then takes their files from the root directory. The original takes them from the working directory, and with `-m` it deletes the wrong files there.

Zip stores no name with a leading ./ or a double slash, but other programs do. Here such an entry stands for the same file as the plain name: it is replaced in its place, keeps its name, and `-FS` keeps it while the file is there. The original adds a second entry for the file, and `-FS` deletes the first one.

When nobody reads the messages any more, as in zip a.zip \* | head `-1`, this zip goes on in silence and finishes the archive. The original ends, and leaves an unfinished temporary file behind.

An archive that goes to standard output and is cut short, because its reader has gone, is an error with status 14, and `-m` then deletes nothing.

All volumes go to the directory of the archive, so `-sp` accepts no other directory.

Other unzip programs may read only single files. Join the volumes for them: zip `-s` 0 big.zip `--out` whole.zip

## Related

[unzip(1)](unzip.md), [zipinfo(1)](zipinfo.md), [zipnote(1)](zipnote.md), [zipsplit(1)](zipsplit.md)

[Manual page](../../userland/man/pages/man1/zip.1) · [All commands](README.md)
