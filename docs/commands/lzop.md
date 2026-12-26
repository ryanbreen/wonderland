<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lzop.1. Do not edit it by hand. -->

# lzop

Compress files quickly or restore lzop files.

Compared with **lzop 1.04**, the version in Debian 13, in 99 of its [118 test cases](../../userland/lzop/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Compress a file as well as possible.

```sh
lzop -9 notes
```

Check it, and list what is in it.

```sh
lzop -tv notes.lzo
```

Compress an archive while tar writes it.

```sh
tar -cf - project | lzop > project.tzo
```

Unpack that archive.

```sh
lzop -dc project.tzo | tar -xf -
```

## Usage

```
lzop [-dxtl1-9cfkUnNPqvFC] [-o FILE] [-p[DIR]] [-S SUFFIX] [FILE ...]
```

Compress each FILE into a new file with the suffix `.lzo`, and keep the input. The new file gets the permissions and the time of its input. With no FILE, or with a single dash, read standard input and write standard output.

An existing output file stops that conversion unless you give `-f`. Output gets its final name only after all checks pass. If the data is damaged, an existing file stays as it was, even with `-f`.

To restore, strip `.lzo` or `.lzop`, in any letter case, or change `.tzo` to `.tar`. A file can hold several members. When these go to separate files, their names come from the compressed file. If a later one has no name there, only the members before it are restored, and the exit status is 1. The rest is checked first, and if any of it is damaged, nothing is restored. The original restores the first member all the same.

## Options

### Operations

- **`-d`**, **`--decompress`**, **`--uncompress`**\
  Restore the original data.

- **`-x`**, **`--extract`**\
  Restore the stored paths below the current directory, like `-dPp`. With `-pDIR`, restore them below DIR.

- **`-t`**, **`--test`**\
  Check the data and write nothing. Each result goes to standard error.

- **`-l`**, **`--list`**\
  Print the method, sizes, ratio, and output name of each member. With `-v`, print its time as well. With `-vv`, print its permissions, time, compressed file, and output name, and no sizes. With `-q`, omit the headings and totals.

- **`--ls[=FLAGS]`**\
  Print each member in the form of ls `-ln`, with the size of its data and the stored permissions and time. The owner and group are those of the compressed file. FLAGS are letters: F puts a star after a file that can be run, G omits the group, and Q puts the name in quotes.

- **`--info`**\
  Print each member as `-lv` does, and below it the fields of its header: the versions of the program, of its library, and of the oldest program that can read it, then the flags (Fl), the mode (Mo), the method and level (Me), the operating system (OS), and the filter (Fi).

- **`-I`**, **`--sysinfo`**\
  Print the local time, the time in UTC, and the variable LZOP.

- **`-h`**, **`-H`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the release.

- **`-L`**, **`--license`**\
  Print the license.

### Compression

- **`-1`**, **`--fast`**\
  Use the fastest level.

- **`-2 through -6`**\
  Use the default level, which is `-3`. These five are the same.

- **`-7`**, **`-8`**, **`-9`**, **`--best`**\
  Search longer for smaller output. All levels restore at about the same speed.

- **`-C`**, **`--checksum`**\
  Store an Adler-32 sum of the data in each block. This is the default. Give it twice to store a sum of the compressed data too, except with `--filter`.

- **`-F`**, **`--no-checksum`**\
  Store no sums. When restoring, do not check them. A test still does.

- **`--crc32`**\
  Store CRC-32 sums in place of Adler-32 sums.

- **`--filter=NUMBER`**\
  Compress the differences between bytes that are NUMBER apart, from 1 to 16. This can help with samples of a fixed size, such as sound.

- **`-T`**, **`--threads=NUMBER`**\
  Accepted for compatibility. One thread does the work.

### Output files

- **`-c`**, **`--stdout`**, **`--to-stdout`**\
  Write to standard output.

- **`-o`**, **`--output=FILE`**\
  Write everything to FILE. It appears only after all inputs succeed. Data for an existing device or pipe waits in TMPDIR, or in `/tmp`, until then.

- **`-p[DIR]`**, **`--path=DIR`**\
  Put output files in DIR. Without DIR, use the current directory.

- **`-f`**, **`--force`**\
  Replace existing output files. If the name is a symbolic link, replace what it leads to. Also allow compressed data on a terminal. A file that is itself an input is never replaced. With `-U`, neither is a file that this run made, because it is the only copy of its input. The reference loses it.

- **`-S`**, **`--suffix=SUFFIX`**\
  Use SUFFIX in place of `.lzo`. Suffixes of other archive formats, such as `.gz`, are refused.

- **`-n`**, **`--no-name`**\
  Name each restored file after its compressed file. This is the default.

- **`-N`**, **`--name`**\
  Use the name stored in the compressed file, without its directories.

- **`-P`**\
  Store the path of each input, or restore it and create its directories. A stored path with an empty, dot, or dot-dot part is ignored.

- **`--no-mode`**, **`--no-time`**\
  Give a restored file the permissions or the time of the compressed file, not the stored ones.

### Input files

- **`-k`**, **`--keep`**\
  Keep the inputs. This is the default, and it overrides `-U`.

- **`-U`**, **`--unlink`**, **`--delete`**\
  Remove each input after its output is complete. With `-c`, this needs `-f`. An input with other bytes after its last member stays. With `-o`, all inputs then stay.

- **`--no-stdin`**\
  Fail if no FILE is named.

### Messages

- **`-q`**, **`--quiet`**, **`--silent`**\
  Print errors only. The later of `-q` and `-v` wins.

- **`-v`**, **`--verbose`**\
  Name each file. With `-t`, repeat it to print output names too.

- **`--no-warn`**\
  Print no warnings. The exit status stays the same.

- **`--ignore-warn`**\
  Print no warnings, and do not let them change the exit status.

- **`--color`**, **`--mono`**, **`--no-color`**\
  Accepted for compatibility. The messages have no color.

## Environment

LZOP can hold options, separated by white space. They apply before those on the command line. Options that select an operation or an output are refused.

## Exit status

Exit 0 on success, 1 after an error, and 2 after a warning. An input that ends too early stops the run. After other errors, the remaining inputs still run.

## Notes

Set-user-ID and set-group-ID bits are never restored.

If one member of a compressed file is damaged, or the output file of one exists already, no member is restored and existing files stay as they were. Use `-c` to see the members before the damage.

## Related

[gzip(1)](gzip.md), [bzip2(1)](bzip2.md), [xz(1)](xz.md), [tar(1)](tar.md)

[Manual page](../../userland/man/pages/man1/lzop.1) · [All commands](README.md)
