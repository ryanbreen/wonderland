<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sort.1. Do not edit it by hand. -->

# sort

Order, merge or check records by key.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 119 of its [126 test cases](../../userland/sort/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

Sort the accounts by their number, which is the third field between colons.

```sh
sort -t: -k3,3n /etc/passwd
```

Show the ten largest things in a directory.

```sh
du -sh * | sort -rh | head
```

Sort lines and keep one of each.

```sh
sort -u names.txt
```

## Usage

```
sort [OPTION]... [FILE]...
```

Read files or standard input. Compare entire lines unless keys are specified. Use `-z` for NUL records and `--files0-from=FILE` for NUL-separated paths.

## Options

- **`-k START[,END]`**, **`-t SEP`**\
  Select fields separated by SEP. Each endpoint is a field number, optional dot and byte position, then optional ordering flags. Positions start at one. Repeat `-k` for tie breakers.

- **`-b`**, **`-d`**, **`-f`**, **`-i`**\
  Skip initial blanks, use dictionary order, fold case or ignore nonprinting bytes.

- **`-n`**, **`-g`**, **`-h`**, **`-M`**, **`-V`**\
  Compare decimals, floating point values, scaled sizes, months or versions.

- **`-r`**, **`-s`**, **`-u`**, **`-R`**\
  Reverse the order, preserve tied input order, emit one record per key or randomize key order. The first 16 bytes of `--random-source=FILE` decide the order when it is given: the same bytes and the same keys give the same order, which is that of the original. With the order of a language, that is so on Linux only.

- **`-c`**, **`-C`**, **`--debug`**\
  Report the first disorder, check silently or annotate key positions.

- **`-m`**, **`-o FILE`**\
  Merge already sorted inputs or send the result to a file. A merge writes while it reads, unless it has two or more inputs and its output is a file that is already there with `-o`, or its output is one of its inputs. It then reads all of them first, into temporary files if need be. So such a merge that fails leaves the file as it was, where the original can have begun to replace it.

- **`-S SIZE`**, **`-T DIR`**, **`--batch-size=N`**\
  Set the buffer budget, temporary directory, and number of runs per merge. `--compress-program=PROG` packs temporary runs, and with `-d` unpacks them. If it cannot run, sort stops with status two. The budget counts the text, the keys of `-V` and of keys with `-d`, `-f`, or `-i`, the weights of text in the order of a language, and 44 bytes for each record. Records beyond it go to temporary runs. Without `-S`, the budget is 12% of the memory of the machine, and up to 25% on Linux and Breenix while twice as much is free. Sort takes only what its input needs of it. With less memory than that, sort writes temporary runs sooner.

- **`-y[N]`**\
  Accepted for old scripts, and without effect. It once was a size of memory. The next word belongs to it only if that is a number.

- **`--parallel=N`**\
  Sort in up to N threads. The default is the number of processors that sort can use, and at most 8. The output is the same for every N. Each thread has at least 16384 records in memory to sort, so sort uses fewer for less.

- **`--sort=WORD`**, **`--check[=MODE]`**\
  Select numeric, general-numeric, human-numeric, month, random or version order. Check modes are diagnose-first, quiet and silent.

## Environment

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose order text has. In that of a language, such as `en_US.UTF-8`, the letters count first, then their accents, then their case, and last, in most languages, marks and blanks: a, B, c. On Linux, two lines can be equal there with other bytes. They stay in the order of the input, `-u` keeps the first one, and `-c` accepts them. In C, POSIX, and C.UTF-8 the bytes decide, so capital letters come before small ones and accented letters after both: B, a, c.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first one that is not empty names the locale whose letters `-d`, `-f`, and `-i` know. They look at single bytes, so in a locale with UTF-8 those are the letters of ASCII.

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale whose decimal mark `-n`, `-g`, and `-h` read. `-n` and `-h` also read its mark between groups of digits. A mark of more than one byte has no effect, as in the original.

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale whose short names of months `-M` knows.

[locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers and names are those of the C locale.

- **`WONDERLAND_ORDERS`**\
  A file to use before the ones below for the order of a language, on macOS, FreeBSD, and Breenix.

## Files

- **`/usr/local/share/wonderland/orders`**, **`/usr/share/wonderland/orders`**\
  The order of text in each language, on macOS, FreeBSD, and Breenix. The first one that is there counts. It is made from the data that Unicode publishes: the default order of Unicode Technical Standard 10, and the rules of CLDR for each language.

- **`LC_COLLATE`**\
  The file with the order in a locale, on Linux, in the format that [localedef(1)](localedef.md) writes.

## Limits

On macOS, FreeBSD, and Breenix, whose own locales do not give the order of a language, it comes from the file orders, for locales with UTF-8 that the system has. In another locale, or without that file, the bytes decide. They also decide between lines that have the same weights in that file, so only the same line is equal there.

The order in that file is close to that of Debian, and not the same. The two differ in

- Japanese, Korean, Lao, and Khmer, for which Debian has older rules. In Korean, only the symbols and the letters of other scripts are concerned
- Arabic letters with a hamza, Lithuanian, Slovak, and Vietnamese letters with an accent, two Macedonian letters, and a few signs of Hindi, Bengali, and Thai
- letters that are foreign to a language, such as ç in Serbian
- characters that are newer than Debian's table, or have no weight in it
- lines that are the same but for accents, case, and punctuation, when punctuation comes right before the letters concerned.

So a file that sort wrote in the order of a language on one system can be out of order on another. Set `LC_ALL=C` to get one order from every system.

Each record must fit in memory. Otherwise sort stops with status two, before it changes a file of `-o` that is already there. The original can empty that file and then run out of memory. sort never does: it has all the memory that it needs before it opens the file.

When the file of `-o` is an input too, or `-m` merges two or more files into one that is there, the whole result goes to a temporary file first, and stays there until the last byte is in the file of `-o`. So this needs that much room in the temporary directory, and without it the file stays as it was. Such a merge also needs one more file descriptor than in the original: with only 5, it fails, and the file stays as it was. A merge of one input that is another file is written over the file at once, as in the original, so an error can leave a part of it. After an error, such as a full disk, the temporary file is kept, and sort names it. A signal such as that of `Ctrl-C` waits until all is written. The original writes over the file at once, and an error or a signal can leave a part of the rows.

At most 64 threads run, however large `--parallel` is. Only the sort of the records in memory is in threads: one reads them, merges runs, and writes. A merge reads at most 32 runs at once, however large `--batch-size` is.

## Related

[uniq(1)](uniq.md), [join(1)](join.md), [comm(1)](comm.md)

[Manual page](../../userland/man/pages/man1/sort.1) · [All commands](README.md)
