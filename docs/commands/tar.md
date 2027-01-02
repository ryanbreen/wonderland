<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tar.1. Do not edit it by hand. -->

# tar

Create, edit, compare, list, or extract archives.

Compared with **GNU tar 1.35**, the version in Debian 13, in 435 of its [451 test cases](../../userland/tar/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Operations](#operations) · [Creation metadata](#creation-metadata) · [Blocking](#blocking) · [Volumes](#volumes) · [Progress and output](#progress-and-output) · [Selection](#selection) · [Incremental backups](#incremental-backups) · [Compression](#compression) · [Reading members](#reading-members) · [Backups](#backups) · [Extraction](#extraction) · [Extended attributes](#extended-attributes) · [Environment](#environment) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Make an archive, compressed as its name says.

```sh
tar -caf work.tar.gz -C project src
```

List what is in it.

```sh
tar -tf work.tar.gz
```

List only the text files.

```sh
tar -tf work.tar.gz --wildcards --no-anchored '*.txt'
```

Unpack it into another directory, with the permissions that it has.

```sh
tar -xpf work.tar.gz -C copy
```

Unpack one with its extended attributes, except some.

```sh
tar -x --xattrs --xattrs-exclude='user.cache.*' -f work.tar -C copy
```

Add the files that are newer than those in the archive.

```sh
tar -uf work.tar -C project src
```

Compare the archive with the files.

```sh
tar -df work.tar -C project src
```

Save everything once, and later only what has changed.

```sh
tar -g history -cf base.tar src
tar -g history -cf changes.tar src
```

Restore both, the full one first.

```sh
tar -xGf base.tar -C restore
tar -xGf changes.tar -C restore
```

## Usage

```
tar operation [-f archive] [option...] [name...]
```

Choose one operation. Creation walks directories recursively. Listing and extraction select the named members and their descendants, or the entire archive if no names are given. A missing archive argument or a dash selects the standard stream for the operation.

## Options

- **`-f FILE`**, **`--file=FILE`**\
  Read or write FILE. A name with a colon before any slash means an archive on another host, which is unsupported. An uncompressed new archive that goes to `/dev/null` counts its files without opening them, as GNU tar does. Write to a pipe instead to find out whether all of them can be read. With `-g`, `--remove-files`, `--sparse`, or `--atime-preserve=replace`, the files are read there too, so that one that cannot be read is neither counted as saved nor removed. GNU tar reads none of them there either.

- **`--rmt-command=PROGRAM`**, **`--rsh-command=PROGRAM`**\
  Name the programs that would reach an archive on another host. They have no effect on local archives.

- **`--force-local`**\
  Treat a colon in an archive name as part of a local path. This applies to every volume even when the option follows the first archive name.

- **`-v`**, **`--verbose`**\
  Show names while copying. Add modes, ownership, sizes, and times to listings. Repeat the flag when creating or extracting to get the detailed listing.

- **`-C DIR`**, **`--directory=DIR`**\
  Resolve subsequent input names under DIR or unpack there. Each DIR is relative to the one before it. On extraction the members selected by the names after a `-C` go into its directory. A `-C` behind the last name of a new archive is reported, with status 2. An empty DIR is an error.

- **`-T FILE`**, **`--files-from=FILE`**\
  Read one member name per line. Use a dash for standard input. From the first NUL in a list on, names end with a NUL. Tar warns about it. An empty list allows creation of an empty archive. A line `-T` FILE in a list reads another list there. One that was read already is reported, with status 2. Each list may contain up to 8 MiB. Across lists and command arguments, tar allows 16 MiB for input names, one separator per name, and the directory paths retained by `-C`. Names under the same `-C` share its path.

- **`--add-file=NAME`**\
  Supply a single name, even if it starts with a dash.

- **`--null`**, **`--no-null`**\
  Read subsequent lists as NUL-separated names, including embedded newlines. This enables verbatim mode. The negative form restores newline separation and ordinary list processing.

- **`--verbatim-files-from`**, **`--no-verbatim-files-from`**\
  Take each entry literally, preserving backslashes and treating option lines as names. The negative form restores option and escape processing without changing the separator. In ordinary lists, `-CDIR` and `-C` DIR change the directory for following names, and so does `--directory`. A line can have several options, and quotes around a name, as in `-C` 'my files'. An option that no list can have is reported with its line number. Tar continues reading later names and exits with status 2.

- **`--unquote`**, **`--no-unquote`**\
  Decode backslash escapes in subsequent operands and ordinary list entries (the default), or leave backslashes intact. A backslash can introduce one to three octal digits. For example, \\377 represents the byte 255.

- **`--hard-dereference`**\
  Archive each hard link with its own copy of the file data.

- **`--exclude=GLOB`**, **`-X FILE`**\
  Omit matching paths. Use a single pattern or a file of patterns.

- **`--transform=EXPR`**\
  Rewrite paths with a substitution such as s,^old/,new/,. The path of a directory has no slash at its end, so s,^old,new, changes the directory old too. Use g for repeated matches, i to fold case, and x for extended expressions. In the replacement, \\U and \\L turn what follows into capitals or small letters until \\E, and \\u and \\l turn the next letter. \\a, \\f, \\n, \\r, \\t, and \\v stand for the control characters that they name in C. A name changed to nothing is reported and left out, with status 2. GNU tar stores the file under an empty name.

- **`-P`**, **`--absolute-names`**\
  Keep leading slashes and parent components in names and hard link targets. Without it, tar removes a prefix that ends with the last parent component or slash, and reports each prefix once.

- **`--strip-components=N`**\
  Drop N leading path components on extraction. Skip names with no component left. A dot counts as a component, and repeated slashes count as one.

- **`-p`**, **`--same-permissions`**\
  Restore permission bits irrespective of umask, and with them the set-user-ID, set-group-ID, and sticky bits. The superuser needs no flag for this. Without it, an ordinary user gets none of these bits from the archive, and a directory keeps those that it has. A file gets the set-user-ID bit only if it has the owner that the archive gives, and the set-group-ID bit only if it has that group. With `--no-same-owner`, or without the right to change owners, the bits would be those of another user. GNU tar sets them.

- **`--numeric-owner`**\
  Use numeric ownership in headers, listings, and privileged extraction.

- **`--format=FORMAT`**\
  Write gnu (default), ustar, pax (also posix), or v7. Short forms are `--posix` for pax, and `--old-archive`, `--portability`, and `-o` for v7. On extraction `-o` means `--no-same-owner` instead.

- **`-S`**, **`--sparse`**\
  Store the data extents of sparse files in GNU or pax archives.

## Limits

No archive is made or emptied when a list of names or of patterns, or the directory of `-C`, cannot be read. `-A` takes only archives, `--delete` makes none, and a member that is a hard link to itself stays as it is. `-A`, `-r`, and `-u` that have nothing to add leave the archive as it is, and a file after `-A` that is no archive is an error. A name has at most 65,536 bytes, and with `--listed-incremental` at most 4,096. A file to archive whose name is longer, as in folders that are very deep in each other, is reported as an error with status 2. The archive leaves it out, and has the others.

## Operations

- **`-c`**, **`-t`**, **`-x`**\
  Create, list, or extract, respectively. Traditional forms such as `tar xvf bundle.tar` also work. `--get` is another name for `-x`.

- **`-r`**, **`--append`**\
  Add files at the end of a named archive. Earlier copies remain in place.

- **`-u`**, **`--update`**\
  Append files missing from the archive and files newer than their archived copies. A directory operand also checks files below it. A directory that the archive has is not added again for its own time. When the archive has only some of the files below an operand, the others are added too, where the original leaves them out.

- **`-A`**, **`--catenate`**, **`--concatenate`**\
  Append archives in operand order. The destination loses its end marker. Each input keeps its own end marker, so a normal listing stops at the end of the first appended archive. Append one archive per invocation to keep all members visible to a normal reader. Skip sources without a complete first header or zero block, report their names, and exit with status 2.

  What `-A`, `-r`, or `-u` adds replaces the end marker, and what follows it. When there is nothing to add, as when no source can be read, the archive stays as it is, also what follows its end marker, such as a second archive. GNU tar then writes a new end marker over that. The totals and checkpoints count that record all the same, as in GNU tar.

- **`--delete`**\
  Remove the named members, including earlier copies and descendants. With `-f` `-`, read from standard input and write the edited archive to standard output. Editing a named archive needs space for a temporary copy. Try the archive directory first. If permission is denied, use the temporary directory selected by TMPDIR or the system default. Archive edits require uncompressed data.

- **`-d`**, **`--compare`**, **`--diff`**\
  Compare selected members with disk files. Check file data, permissions, ownership, times, and links. With no names, check the whole archive. Extra files on disk do not count as differences.

- **`--test-label`**\
  Print the volume label, if present. With operands, check whether any matches the label. Use `-v` to print the label while testing.

## Creation metadata

A file that is named twice is stored once, and the second time as a hard link to itself, except with `--hard-dereference`. If it has changed in between, it is stored again, where GNU tar still stores a link.

- **`-h`**, **`--dereference`**\
  Store the object reached through a symbolic link, and a hard link where that file is in the archive already. Reject directory cycles. With `--remove-files`, remove a followed file link itself. Refuse to remove files through a link to a directory.

- **`-l`**, **`--check-links`**\
  Warn when the archive contains fewer names for a file than its link count.

- **`--ignore-failed-read`**\
  Warn and continue when an input file cannot be read. Archive write failures remain errors. Without this option, too, tar only warns about a file that changes, shrinks, or disappears while it is read, and ends with status 1. A file that shrinks is filled up with zero bytes.

- **`--owner-map=FILE`**, **`--group-map=FILE`**\
  Read a source and destination per line. Use a name or a plus sign followed by a decimal ID. A destination may also be a name followed by a colon and an ID. Quoting protects spaces and comment characters. A matching mapping takes priority over the corresponding owner or group override.

- **`-W`**, **`--verify`**\
  Rewind the completed archive and compare it with the filesystem before removing sources. Use a seekable, uncompressed file on a single volume. A difference returns status 1, or 2 when an input file was missing or could not be read.

- **`--owner=USER`**, **`--group=GROUP`**\
  Set the stored owner or group. Use a name, a decimal ID, or a name and ID separated by a colon. An unknown name keeps the source ID.

- **`--mode=MODE`**\
  Change the stored permissions with an octal or symbolic mode. For example, go+u,go-w copies owner permissions and then removes write access for the group and others.

- **`--mtime=DATE`**, **`--clamp-mtime`**\
  Store DATE as the modification time. Use a date expression, `@seconds` with an optional fraction, or a reference path beginning with a dot or slash. Clamping preserves earlier times and requires a date.

- **`--sort=ORDER`**\
  Order each directory by name or inode. The default, none, keeps directory order. Explicit operands stay in command line order.

- **`--pax-option=LIST`**\
  Separate settings with commas. Use `delete=PATTERN` to omit matching keys, `KEY=VALUE` for global records, and KEY:=VALUE for per-file overrides. Use exthdr.name and exthdr.mtime to control the extended header name and timestamp. Use globexthdr.name and globexthdr.mtime for global headers. Global records go at the start of an archive, so `-A`, `-r`, and `-u` refuse them, as in GNU tar. Name templates accept %d for the directory, %f for the leaf, %p for the process ID, %n for the global header number, and %% for a percent sign. Enclose a date or reference path in braces to use its timestamp as a value.

- **`--remove-files`**\
  Remove archived sources after output succeeds, even when another file was missing or could not be read. A failed filter or snapshot commit keeps the sources. Remove children before their directories. A file that cannot be removed, that changed after it was read, or a directory that still has contents is reported, and stays. The others go, and the exit status is 2. A new mode, owner, or hard link counts as a change, because the archive does not have it. Below a directory that is named as an operand, no symbolic link is followed: a file goes only out of the directory that it was read from, also when another one has taken its name meanwhile. GNU tar also removes a file that changed after it was read.

- **`--atime-preserve[=METHOD]`**\
  Use replace (the default when supplied without a method) to restore access times after reading. Use system to request reads without access time updates. This can require ownership or extra privileges.

- **`--hole-detection=METHOD`**\
  Enable sparse output. Use seek to ask the filesystem for extents, falling back to raw if unavailable. Raw scans for zero blocks.

- **`--sparse-version=VERSION`**\
  Enable sparse output and choose the pax map layout. Use 0.0 for separate offset and length records, 0.1 for a comma-separated map, or 1.0 (the default) for a map at the start of the payload.

## Blocking

- **`-b N`**, **`--blocking-factor=N`**\
  Group N blocks of 512 bytes into each record. The default is 20. Write two zero blocks after the last member, then pad to a complete record.

- **`--record-size=SIZE`**\
  Set the record length in bytes. Use a positive multiple of 512. Suffixes b, c, and w count blocks, bytes, and two-byte words. B, k, and K count KiB. M, G, T, and P count successive powers of 1024. The last size or blocking factor takes effect. For example, `--record-size=4K` selects the same records as `-b8`.

- **`-B`**, **`--read-full-records`**\
  Combine short reads to fill each record. Standard input does this automatically. The last record may be short, but a member with missing data is still an error.

- **`-i`**, **`--ignore-zeros`**\
  Continue past zero blocks between members until the input ends. Use this to read archives joined end to end. A lone zero block does not cause a warning in this mode.

## Volumes

- **`-M`**, **`--multi-volume`**\
  Create, list, compare, or extract a set of uncompressed volumes. Give one `-f` per volume, in order. When the names run out, tar prompts for each further volume, and starts again with the first name. Enter n followed by a new path to switch files, q to quit, ! to open a shell, or ? for help. Press Return only after changing the medium. Only the first volume can be `-`, standard input or output. Reusing a regular file on output overwrites it. When a volume is missing, or is not the one that comes next, tar says what is wrong with it and asks again. Archive edits require a single volume. Reading can start at a later volume, with or without `-M`. The rest of a file from the volume before is listed, but not extracted.

- **`-L N`**, **`--tape-length=N`**\
  Enable `-M` and change volumes after writing N KiB, rounded up to a record boundary. A suffix replaces the KiB unit. For example, 8b means eight 512-byte blocks. Allow space for labels and continuation headers.

- **`-V TEXT`**, **`--label=TEXT`**\
  Write TEXT as the archive label. With `-M`, append a space, the word Volume, a space, and the volume ordinal starting at 1. On input, require a matching shell pattern. The base label also matches numbered volumes with `-M`. Use GNU or pax format when writing labels.

- **`--volno-file=FILE`**\
  Start the prompt and script counter at the decimal number in FILE. If FILE is missing, start at 1. Save the current number when finished. The counter does not change the labels.

- **`-F COMMAND`**, **`--info-script=COMMAND`**, **`--new-volume-script=COMMAND`**\
  Enable `-M` and run COMMAND through the shell instead of prompting. The command receives `TAR_ARCHIVE`, `TAR_VOLUME`, `TAR_FORMAT`, `TAR_SUBCOMMAND`, `TAR_BLOCKING_FACTOR`, `TAR_VERSION`, and `TAR_FD`. Write a new path followed by a newline to descriptor `TAR_FD`, or leave it empty to reuse the path. A failed command stops the operation. When reading, so does one that gives a wrong volume twice, or the volume that was just read, where GNU tar goes on forever. A file that changed since then is another volume, but tar also stops behind a volume with the same data as an earlier one.

For example, to split a file over two volumes and restore it, use

```sh
tar -c -L 10M -V backup -f first -f second data
tar -xM -V backup -f first -f second
```

## Progress and output

- **`--show-defaults`**\
  Print the default format, archive, blocking factor, quoting style, and conventional remote command names. Remote transport remains unavailable.

- **`--warning=CLASS`**\
  Enable a diagnostic class or prefix it with no- to silence it. Use all or none to set the group, then select individual classes such as failed-read, alone-zero-block, or xattr-write.

- **`--quoting-style=STYLE`**\
  Render listing names in literal, escape, c, c-maybe, shell, shell-always, shell-escape, shell-escape-always, locale, or clocale style. The default is escape. Index files retain raw names until a quoting option is given. On a terminal, control characters in owner names appear as escapes too.

- **`--quote-chars=BYTES`**, **`--no-quote-chars=BYTES`**\
  Add or remove forced escapes for the given characters.

- **`--checkpoint-action=ACTION`**\
  Perform actions in argument order, every ten records by default. Choose dot, bell, echo, `echo=TEXT`, `ttyout=TEXT`, totals, `sleep=SECONDS`, `wait=SIGNAL`, or `exec=COMMAND`. Text accepts %u for the checkpoint number, %s for the direction, %d for elapsed seconds, %t for the time, %T for transfer statistics, %\* for padding, and %c for a progress line. The shell receives `TAR_CHECKPOINT`, `TAR_ARCHIVE`, `TAR_SUBCOMMAND`, `TAR_VERSION`, `TAR_FORMAT`, and `TAR_BLOCKING_FACTOR`.

- **`--checkpoint[=N]`**\
  Report each Nth record on standard error. The default interval is ten records. Use a leading dot, as in `--checkpoint=.5`, to put a dot in the listing after each interval instead. With `-r`, `-u`, and `-A` the records that are read to find the end of the archive count too, before those that are written. With `--delete` there are no checkpoints, where GNU tar has them.

- **`--totals[=SIGNAL]`**\
  Print the archive byte count and average transfer rate on standard error. Counts use uncompressed records, including padding. Without an argument, print at completion. With HUP, INT, QUIT, USR1, or USR2 (optionally prefixed by SIG), report on request at a record boundary. Use both forms to request both reports. `-r`, `-u`, and `-A` count from the start of the record that held the old end of the archive. With `--delete` the count is 0. GNU tar prints there what it read, what it wrote, and what it deleted.

- **`--index-file=FILE`**\
  Write the listing to FILE. Ordinarily it goes to standard output, or to standard error when standard output carries the archive.

- **`-R`**, **`--block-number`**\
  Prefix listing lines with their position in 512-byte blocks, starting at block 0. Also identify the end of the archive.

- **`--show-transformed-names`**, **`--show-stored-names`**\
  Display rewritten paths. Combine with `-t` to preview substitutions and component removal before extraction, or with `-dv` to see the names that are compared.

- **`--utc`**\
  Show modification times in UTC regardless of the local time zone, in a listing with the details, as with `-vv`.

- **`--full-time`**\
  Include seconds and any fractional seconds in detailed listings.

- **`-w`**, **`--interactive`**, **`--confirmation`**\
  Ask before adding or extracting each member. A line beginning with y or Y approves the operation. Other replies skip it. When the archive or file list occupies standard input, read replies from the terminal.

## Selection

- **`--exclude-ignore=FILE`**, **`--exclude-ignore-recursive=FILE`**\
  Both options read FILE in each visited directory and apply its patterns throughout that subtree. A pattern without a slash matches a basename. A pattern containing a slash matches the full input path, including the directory operand. Wildcards do not cross slashes.

- **`--exclude-vcs-ignores`**\
  Load rules from `.cvsignore`, `.gitignore`, `.bzrignore`, and `.hgignore` when walking directories. Bazaar accepts RE: expressions. Mercurial starts in regular expression mode and accepts syntax switches. On creation, name existing paths. On listing and extraction, name archive members as stored, before rewriting or stripping components. Put matching options before the patterns they govern, including lists read with `-T` or `-X`. Quote patterns to keep the shell from expanding them.

- **`--wildcards`**, **`--no-wildcards`**\
  Use shell patterns or literal names. Member requests start literal. Exclusions start with pattern matching enabled. What a range such as \[a-c] has is up to `LC_COLLATE`, as [grep(1)](grep.md) says.

- **`--anchored`**, **`--no-anchored`**\
  Start matching at the beginning of the path or at any component. Member requests start anchored and exclusions start unanchored.

- **`--wildcards-match-slash`**, **`--no-wildcards-match-slash`**\
  Allow wildcards to span path separators or confine them to a component.

- **`--ignore-case`**, **`--no-ignore-case`**\
  Fold case for comparisons or restore case sensitivity.

- **`--no-recursion`**, **`--recursion`**\
  Select just the named directory or include its descendants. This choice applies to subsequent names and patterns.

- **`--one-file-system`**\
  Archive the mount point directory, but skip its contents on another device. Each explicitly named path starts a new walk.

- **`-N DATE`**, **`--newer=DATE`**, **`--after-date=DATE`**\
  On creation, include files whose data or status changed at or after DATE. Directories remain available for traversal. On input, compare the stored modification time. Use a date expression, `@seconds`, or a path starting with a dot or slash to take the reference file's modification time.

- **`--newer-mtime=DATE`**\
  Use the same cutoff as `-N` but compare only data modification times. A change to permissions alone does not qualify.

- **`--exclude-backups`**\
  Omit names ending in a tilde, enclosed by hash signs, or beginning with a dot followed by a hash sign.

- **`--exclude-vcs`**\
  Skip version control metadata such as `.git`, `.gitignore`, and CVS.

- **`--exclude-caches`**, **`--exclude-tag=FILE`**\
  On creation, keep the marked directory and its marker while skipping its other contents. Cache markers must be regular files named CACHEDIR.TAG with the cache directory signature. A custom marker needs only its name.

- **`--exclude-caches-under`**, **`--exclude-tag-under=FILE`**\
  Keep each marked directory without any of its contents, including the marker.

- **`--exclude-caches-all`**, **`--exclude-tag-all=FILE`**\
  Omit each marked directory and its entire subtree.

## Incremental backups

- **`--level=N`**\
  With a listed incremental backup, zero starts a full backup even when the snapshot exists. Positive levels use the previous snapshot.

- **`--check-device`**, **`--no-check-device`**\
  Compare both the device and inode of each saved directory by default. Disable the device check when device numbers can change between backups. The next snapshot records the current device either way.

- **`-g FILE`**, **`--listed-incremental=FILE`**\
  Create a full backup when FILE is absent or empty. On the next run, reuse FILE to save new files, files with changed data or status, and directory inventories. Keep the snapshot separate from the archive. Read snapshot versions 0, 1, and 2. Replace the snapshot in version 2 after successful creation, also with status 1, when a file changed or went away while it was read. The next backup then counts on this archive, as with GNU tar, so keep it. When a file could not be read, or shrank meanwhile, the snapshot stays as it was, also with `--remove-files` or `--ignore-failed-read`, so that the next backup has the file. With `--ignore-failed-read` the exit status is 0, and a warning says that the snapshot stays. GNU tar writes the snapshot there, and no later backup has the file until it changes. Listing and extraction ignore FILE.

- **`-G`**, **`--incremental`**\
  Create a full archive with directory inventories without keeping a snapshot. Both incremental options use GNU or pax format on creation.

With either option, use `-tvv` to see each directory's inventory. Y marks a stored file, N an omitted file, and D a subdirectory. R and T identify a rename, and X specifies where to stage a cycle.

**Warning:** Extraction with either option removes entries missing from the archived directory inventory. Use an isolated destination. Restore the full backup first, then apply the later archives in order. Omit both options to unpack stored members without pruning the directory. With `--strip-components` or `--transform`, directories can get the same name. An entry is then removed at the end, when no inventory of the archive lists it, where GNU tar lets each of these directories remove the files of the others. A directory that has a member of the archive below it stays, with all that it had. After an error nothing is removed. When `--strip-components` takes the whole name of a directory, nothing is removed in the destination itself, except with `--one-top-level`. A renamed directory takes along the files of others that have its old name.

## Compression

For a named input, tar inspects the first block before considering the file suffix. A plain archive can have a compressed suffix. On a pipe, specify the compression format when reading.

- **`-z`**, **`--gzip`**, **`--gunzip`**, **`--ungzip`**\
  Read or write gzip data.

- **`-j`**, **`--bzip2`**\
  Read or write bzip2 data.

- **`-J`**, **`--xz`**, **`--lzma`**\
  Choose xz with `-J` or `--xz`, or the older LZMA stream with `--lzma`. Large archives use several processors, as xz does.

- **`-a`**, **`--auto-compress`**\
  On creation, choose a filter by suffix, such as `.tgz`, `.tar.bz2`, `.tar.xz`, `.tar.lz`, `.tar.zst`, or `.tar.lzma`. Unknown suffixes give plain output. Use `--no-auto-compress` to cancel this choice.

- **`-Z`**, **`--compress`**, **`--uncompress`**\
  Read Unix compress data internally. Writing requires compress on PATH.

- **`--zstd`**\
  Read or write Zstandard frames in process.

- **`--lzip`**\
  Read or write lzip members in process.

- **`--lzop`**\
  Run lzop from PATH.

- **`-I COMMAND`**, **`--use-compress-program=COMMAND`**\
  Pass archive bytes through COMMAND. When reading, append `-d`. Quote the command as one argument and supply only trusted shell text. A missing filter or an unsuccessful child makes tar exit with status 2.

## Reading members

- **`-K NAME`**, **`--starting-file=NAME`**\
  When listing, extracting, or comparing, look for NAME first. Supply further names in archive order. Deletion rejects this option.

- **`-s`**, **`--same-order`**, **`--preserve-order`**\
  Match requests in order. A name passed over while waiting for an earlier request needs another copy later in the archive.

- **`--occurrence[=N]`**\
  Select copy N of each request when listing, extracting, comparing, or deleting. The default is the first copy. Zero disables the limit.

- **`--seek`**, **`--no-seek`**\
  Permit seeks over complete records or read them sequentially. Regular archive files normally permit seeks. Streams are read sequentially.

- **`--show-omitted-dirs`**\
  Report skipped directory members on standard error.

- **`--restrict`**\
  Disable shell escapes at volume prompts.

## Backups

- **`--backup[=METHOD]`**\
  Save the previous file before extracting a replacement or writing a new archive. Choose simple for a suffix, numbered for .\~1\~, .\~2\~, and so on, or existing for numbering only when a numbered backup exists. The default comes from `VERSION_CONTROL` and otherwise uses existing. Once tar saves an existing file, it extracts the replacement even with `--keep-old-files`, `--skip-old-files`, or `--keep-newer-files`.

- **`--suffix=TEXT`**\
  Enable backups and set the simple suffix. The default comes from `SIMPLE_BACKUP_SUFFIX` or uses a tilde. A suffix cannot contain a slash.

## Extraction

A member named . gives its mode, time, and lists to the extraction directory itself, once everything else is in place. With `-k`, `--skip-old-files`, `--keep-newer-files`, or `--no-overwrite-dir` the directory keeps its own.

Leading slashes are removed. A member whose name has a parent component is refused, and tar goes on and ends with status 2. By default, directory traversal rejects symbolic links.

With `-P`, a member goes exactly where its name says, including to an absolute path, above the directory, or through an existing link to a directory. Use it only with an archive you trust.

The target of a hard link is a file that is already in place, from the archive or from before. When it is missing, tar reports the link, and with `-U` it keeps the file that has the link's name. A link that would take the place of its own target, as `--strip-components` can make it, leaves the file as it is. GNU tar removes the file with `-U`.

Tar warns about a time stamp in the future or before 1970, except with `-m` or `--warning=no-timestamp`. Of a member that the archive cuts short, tar keeps the part that came.

A number in a header that is damaged is named, and the status is 2. The member is still read: with rights for its owner alone, where GNU tar gives every right to everyone, or with a time before 1970. After a damaged size, tar looks for the next header.

When a record of an extended header is malformed, tar says so, reads the member without it, and goes on. The status is 2. A sparse file with a damaged map is left out, where GNU tar writes a file with other contents. Keywords that tar does not know are named, except with `--warning=no-unknown-keyword`. `-r`, `-u`, `-A`, and `--delete` do not change an archive with a malformed extended header.

Symbolic links are created after data writes. Normally tar restores directory modes and times as it leaves each subtree. A directory awaiting a symbolic link stays writable until the link is installed.

- **`--one-top-level[=DIR]`**\
  Resolve DIR relative to the destination or use an absolute path. Parent components and existing links in DIR are followed. Member paths remain confined to the resolved directory. Use the archive basename without its recognized archive and compression suffixes if DIR is omitted. Specify DIR for standard input. A name already under DIR after rewriting and stripping keeps a single prefix. A file named exactly DIR is extracted as that file. Later members cannot descend through it.

- **`--keep-directory-symlink`**\
  Retain existing directory links whose relative targets resolve within the extraction directory. Reject absolute targets and escaping paths.

- **`--overwrite-dir`**\
  Apply saved attributes to existing directories.

- **`--no-same-owner`**\
  Leave ownership local, including when running with privileges.

- **`--no-delay-directory-restore`**\
  Resume restoring attributes as each subtree ends.

- **`-k`**, **`--keep-old-files`**\
  Keep existing files, report conflicts, continue extracting, and return status 2. An archived directory over an existing regular file leaves the file in place without reporting a conflict.

- **`--skip-old-files`**\
  Leave existing files alone. With `-v`, name them.

- **`--keep-newer-files`**\
  Keep a file whose modification time equals or exceeds the archived time. Print a notice when this happens. GNU tar also reports each existing directory as an inconsistency, and ends with status 2.

- **`--overwrite`**\
  Write in place to a regular file with one link. Replace symbolic links and names of multiply linked files to protect targets outside the tree. In a directory that does not allow a replacement, such a file is reported.

- **`-U`**, **`--unlink-first`**\
  Remove the old name before creating its replacement.

- **`--recursive-unlink`**\
  Allow removal of a whole directory tree, including files absent from the archive. Use with care. Traversal stops at a device change or 128 levels. The extraction directory itself is never emptied. GNU tar removes all that is in it when the archive has a member named . there.

- **`--no-overwrite-dir`**\
  Keep existing directory attributes while extracting children.

- **`--same-owner`**\
  Attempt to restore ownership even without privileges. Look up the recorded names locally unless `--numeric-owner` is set.

- **`--no-same-permissions`**\
  Apply the current umask and leave the sticky bit out, even when privileged. Cancels a preceding `-p`.

- **`--delay-directory-restore`**\
  Wait until extraction ends to set directory attributes. Use this when members of one subtree appear in several parts of the archive.

- **`-m`**, **`--touch`**\
  Leave modification times at extraction time.

- **`-O`**, **`--to-stdout`**\
  Concatenate selected regular files on standard output in archive order. Verbose names go to standard error unless an index file is selected.

- **`--to-command=COMMAND`**\
  Run a trusted shell command once per selected regular file, feeding its bytes on standard input. Read member details from the environment, including `TAR_FILENAME`, `TAR_SIZE`, `TAR_MODE`, `TAR_UID`, `TAR_GID`, and `TAR_MTIME`. Quote variable expansions in the command. A failing child makes tar return status 2. Both output modes leave extraction paths untouched.

- **`--ignore-command-error`**, **`--no-ignore-command-error`**\
  Ignore a child command's exit status or resume checking it. Archive read errors still cause failure.

## Extended attributes

- **`--no-xattrs`**, **`--no-acls`**, **`--no-selinux`**\
  Disable extended attributes, access control lists, or security contexts, respectively.

- **`--acls`**\
  Use pax format to store the access control lists of files and directories, including a directory's default list, and restore them on extraction. A list is stored with numeric IDs where a name is unknown. With `-tv`, a plus sign after the mode marks members with a list, and `-tvv` prints it. A host without these lists stores and restores none.

- **`--selinux`**\
  Store, list, and restore SELinux security contexts in pax format in the same way. With `-tv`, a dot after the mode marks members with a context. Restoring one usually needs privileges, and a failure is a warning.

- **`--xattrs`**\
  Use pax format to store the extended attributes visible on regular files and directories. When reading, list or restore only `user.*` by default. With `-tv`, a star after the mode marks members with selected attributes. With `-tvv`, each name and its value length in bytes follows the member. If a set fails, tar warns and continues restoring the member. With `--overwrite`, a file carrying attribute records replaces old user attributes even when the filters select no incoming values. Old attributes in other namespaces are cleared only when selected.

- **`--xattrs-include=GLOB`**\
  Select a complete attribute name, including its namespace. Repeat to accept matches of any pattern. An explicit include list replaces the default namespace selection. Only restore privileged attributes from a trusted archive on a compatible system.

- **`--xattrs-exclude=GLOB`**\
  Drop matching names after applying the include list, regardless of option order. Either filter enables extended attributes. Quote patterns to keep the shell from expanding them.

## Environment

- **`TAR_OPTIONS`**\
  Options to read before those of the command line. Blanks and newlines separate them. Quotes hold them together, and outside single quotes a backslash escapes the next character, or gives a byte by name, such as \\t, in octal, or in hexadecimal after x. Names and operands are errors here.

- **`GZIP`**, **`BZIP2`**, **`BZIP`**, **`XZ_DEFAULTS`**, **`XZ_OPT`**, **`ZSTD_CLEVEL`**, **`ZSTD_NBTHREADS`**\
  Settings for the compressors, as [gzip(1)](gzip.md), [bzip2(1)](bzip2.md), [xz(1)](xz.md), and [zstd(1)](zstd.md) describe. Set `XZ_OPT` to `-9` for a smaller `.tar.xz`, for example.

- **`TAPE`**\
  The archive when there is no `-f` option. Standard input or output is the archive when neither is given.

## Exit status

Status 0 indicates success. Status 1 indicates a difference, a label mismatch, or a file that changed while it was read. Status 2 indicates an error, including a requested member missing from the archive and an archive that ends inside a member. An archive that ends after a member or inside the next header is read up to there, without an error. A name too long for the format, such as a link's in ustar format, is reported, and the member is left out. So is a device or a FIFO in v7 format, which has no type for it. An empty name, as a variable without a value leaves it, is an error when an archive is written. In a list or an extraction it stands for all members. GNU tar passes over it without a word in `-r` and `-u`, and with `-g`. Status 64 indicates an option that tar does not have, that is ambiguous, or that lacks its value. A long option can be shortened to any prefix that fits no other option.

## Where it works

On macOS the names of owners come from the directory service. A device file whose number is too large for macOS is reported, and is not made.

On Linux, names also come from the other sources of `/etc/nsswitch.conf`, such as a directory. [id(1)](id.md) says how each is asked. If one cannot be asked and no other has the name, tar says so once for each name, because the number in the archive can be another account's here. The file is made and keeps the owner that it gets, without a set-user-ID or set-group-ID bit, and the status is 2.

On macOS, `--xattrs` `--xattrs-include='*`' keeps resource forks and the other attributes of a file. Without the second option, only those whose names start with user. come back. An archive that the tar of macOS made can have a file .\_NAME beside NAME with them, and keywords that this tar does not know: `--exclude='._*`' and `--warning=no-unknown-keyword` pass over both.

## Related

[bzip2(1)](bzip2.md), [cpio(1)](cpio.md), [gzip(1)](gzip.md), [xz(1)](xz.md), [zstd(1)](zstd.md)

[Manual page](../../userland/man/pages/man1/tar.1) · [All commands](README.md)
