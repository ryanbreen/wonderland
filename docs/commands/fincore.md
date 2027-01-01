<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fincore.1. Do not edit it by hand. -->

# fincore

Report how much of each file is in memory.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [7 test cases](../../userland/fincore/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Columns](#columns) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

See whether a database is in memory.

```sh
fincore /var/lib/app/data.db
```

Show how much of a log is still to be written.

```sh
fincore -o +DIRTY /var/log/syslog
```

## Usage

```
fincore [OPTION]... FILE...
```

Linux keeps the contents of files in memory, in pages, so that it does not read them again. fincore shows how much of each FILE is there. It does not read the files, and what it shows can change at any time.

A folder, a device, and anything else but a regular file has no such pages, and is passed over. The last page counts as a whole one, so that RES can be more than SIZE.

## Options

- **`-J`**, **`--json`**\
  Write JSON. It leaves out no column name, and `-r` has no effect on it.

- **`-b`**, **`--bytes`**\
  Write exact sizes, in bytes, and not with a unit such as 4.8M.

- **`-n`**, **`--noheadings`**\
  Leave out the column names.

- **`-o`**, **`--output LIST`**\
  Show the columns that LIST names, with a comma between them. With a + before them, show them after the usual ones, which are RES, PAGES, SIZE, and FILE.

- **`--output-all`**\
  Show every column.

- **`-r`**, **`--raw`**\
  Separate the values with one space, and write a space in a name as \\x20.

- **`-h`**, **`--help`**\
  Show a summary.

- **`-V`**, **`--version`**\
  Show the release.

## Columns

- **`PAGES`**, **`RES`**\
  What is in memory, as a count of pages and as a size.

- **`SIZE`**, **`FILE`**\
  The size of the file, and its name.

- **`DIRTY_PAGES`**, **`DIRTY`**\
  What is changed in memory and is not yet written to the disk.

- **`WRITEBACK_PAGES`**, **`WRITEBACK`**\
  What is being written to the disk now.

- **`EVICTED_PAGES`**, **`EVICTED`**\
  What was in memory and had to leave it.

- **`RECENTLY_EVICTED_PAGES`**, **`RECENTLY_EVICTED`**\
  What left it so recently that it would still be there with a little more memory.

## Exit status

1 if a file could not be opened, and for a wrong option. The other files are shown all the same.

## Limits

The counts come from cachestat(2), which Breenix has, and Linux since 6.5. It answers only a user who owns the file or may write to it. For any other user, a message says so, and mincore(2) gives RES and PAGES alone. The rest are then empty, or null in JSON. The original shows WRITEBACK as zero then. macOS and FreeBSD have only mincore(2). Breenix does not count what was evicted, so EVICTED and `RECENTLY_EVICTED` are 0 there.

cachestat(2) counts no pages for a file on an overlay file system, such as the one of a container, so the counts are zero there, as with the original.

For a file with changed pages the original shows the number of changed bytes in `WRITEBACK_PAGES`, and a size to match in WRITEBACK, though nothing is being written: 5001216 pages and 19.1G for a file of 4.8M. Here both are 0 then.

In JSON the original writes the sizes of DIRTY, WRITEBACK, EVICTED, and `RECENTLY_EVICTED` without quotation marks, which no JSON reader takes. Here they are strings.

## Related

[free(1)](free.md), [sync(1)](sync.md)

[Manual page](../../userland/man/pages/man1/fincore.1) · [All commands](README.md)
