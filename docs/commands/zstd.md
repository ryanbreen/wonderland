<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zstd.1. Do not edit it by hand. -->

# zstd

Compress or restore Zstandard files.

Compared with **Zstandard 1.5.7**, the version in Debian 13, in 91 of its [93 test cases](../../userland/zstd/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Limits](#limits) · [Operation](#operation) · [Files](#files) · [Compression](#compression) · [Dictionaries](#dictionaries) · [Measurements](#measurements) · [Frames](#frames) · [Messages](#messages) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

Compress a file well, with all processors.

```sh
zstd -19 -T0 data.tar
```

Restore it.

```sh
zstd -d data.tar.zst
```

## Usage

```
zstd [ -dtlcfkqrv ] [ -LEVEL ] [ -o output ] [ file ... ]
```

Compress each file to a file with `.zst` behind its name, and keep the original. With no files, or with a dash, read standard input and write standard output. Use two dashes before names that start with a dash.

A file made from another keeps its times, access permissions, and, as far as the caller may set them, its owner and group.

unzstd is zstd `-d`, zstdcat is zstd `-dcf`, and zstdmt is zstd `-T0`. N may end in K, KiB, M, or MiB.

## Limits

Results differ in size from those of other encoders. Every Zstandard reader takes them. The three ways to train share one method, and choose other dictionaries than those of other programs. An input, a dictionary, or an output of the same run is never replaced, also with `-f`, and an output that joins several inputs is left out when one of them cannot be read. `-T`, `-B`, and `-M` without a number right behind them are refused. As in the original, the older format that lz4 `-l` writes is not read, and lz4 files are made and read without the dictionary of `-D`.

## Operation

- **`-z`**, **`--compress`**\
  Compress. This is the default for zstd and zstdmt.

- **`-d`**, **`--decompress`**, **`--uncompress`**\
  Restore the original, and check its size and checksum when the frame holds them. Files made by gzip, xz, lzma, and lz4 are read too, and one file can join parts in several of the formats.

- **`-t`**, **`--test`**\
  Restore the files without writing them.

- **`-l`**, **`--list`**\
  Describe compressed files: frames, sizes, ratio, and checksum. Add `-v` for more.

## Files

- **`-c`**, **`--stdout`**\
  Write to standard output, even when it is a terminal.

- **`-o file`**\
  Write to this file. The results of several inputs follow each other in it. When one of them fails, the file stays as it was.

- **`--output-dir-flat dir`**\
  Write the results into one directory.

- **`--output-dir-mirror dir`**\
  Write the results into a copy of the input's directory tree. Symbolic links below dir are not followed.

- **`--filelist file`**\
  Read names from a file, one on each line. An empty list is an error. The list can come from a pipe, which zstd 1.5.7 refuses.

- **`-r`**\
  Descend into directories.

- **`-f`**, **`--force`**\
  Replace existing files, follow symbolic links, and write to a terminal. A result never replaces an input, even one that is skipped, a dictionary, or an earlier result of the same run: that is an error, and its input stays. With `-dc`, also copy data that is not compressed, on its own or behind a compressed part.

- **`-k`**, **`--keep`**\
  Keep the inputs. This is the default.

- **`--rm`**\
  Remove each input after its own result is complete and in place. An input whose conversion fails stays, as does one whose result goes to a device, and so do all inputs with `-c`. An input that another program changed or replaced since it was opened stays too, also when only its mode, owner, or name changed, and that is an error. An error does not undo the files before it: they stay converted, and their inputs stay removed.

- **`--sparse`**, **`--no-sparse`**\
  Leave holes for long runs of zeros in restored files, or write them out.

- **`--pass-through`**, **`--no-pass-through`**\
  With `-d`, copy inputs that are not compressed, or refuse them. With `-t`, such an input passes the test although nothing of it was verified, so leave the option out to check files.

- **`--exclude-compressed`**\
  Skip files whose suffix belongs to a compressed format.

## Compression

- **`-1 ... -19`**\
  Select a level, from the fastest to the smallest. The default is 3.

- **`--ultra`**\
  Allow levels 20 to 22, which take more memory in both directions.

- **`--fast[=N]`**\
  Go below level 1. Higher numbers are faster.

- **`--long[=N]`**\
  Find repeats far apart, in a window of 2^N bytes. The default is 27. Restoring takes the same option when N is above 27.

- **`--adapt[=min=N,max=N]`**\
  Raise the level while the output is slower than the compression, and go back to the level that was asked for when it is not. The level does not fall below that one, unless N of max is less.

- **`-TN`**, **`--threads=N`**\
  Compress pieces of the input in N threads. 0 takes one for each core. The default is a quarter of the cores of the machine, from one to four, and no more than the program may use. The number of `-T`, `-B`, or `-M` stands right behind the letter.

- **`--single-thread`**\
  Compress in one thread, which reads and writes too, or restore in one with `-d`. A second thread still writes what `-d` restores, once that is more than 1 MiB and writing takes time. Without this option, a third one reads ahead in a regular file while more than 8 MiB are left to restore. It needs a third processor, and data that are neither random nor almost all repeats. If the file does not say how much it holds, that thread starts after 32 MiB at the earliest.

- **`--auto-threads=physical`**, **`--auto-threads=logical`**\
  Choose the cores that `-T0` counts.

- **`-BN`**\
  Set the size of the piece for each thread.

- **`--rsyncable`**\
  Restart at points that the contents choose, so that similar inputs give similar results.

- **`-D file`**\
  Compress or restore with a dictionary. Both directions need the same one.

- **`--patch-from=file`**\
  Use an older version of the input as the dictionary, so that the result is a small patch.

- **`--zstd=NAME=N,...`**\
  Set single parameters: wlog, clog, hlog, slog, mml, tlen, strat, ovlog, lhlog, lmml, lblog, and lhrlog.

- **`--show-default-cparams`**\
  Show the parameters that the level selects.

- **`--row-match-finder`**, **`--no-row-match-finder`**\
  Search in rows of positions with the same hash, or along chains of them, for the strategies greedy, lazy, and lazy2. Rows, the default, are faster. The other strategies have neither.

- **`--format=FORMAT`**\
  Write zstd, gzip, xz, lzma, or lz4. For lz4 the levels end at 12, the blocks always hold 64 KiB and build on those before them, and settings for the search and for threads have no effect.

- **`--priority=rt`**\
  Accepted; it changes nothing.

## Dictionaries

A dictionary makes small files that are alike much smaller. Both directions need it: see `-D`.

- **`--train`**\
  Make a dictionary from the inputs and write it to the file of `-o`, or to a file named dictionary, which it replaces. An older dictionary stays whole until the new one is complete, so its directory must be writable. If the name is a symbolic link, the file that it leads to is written, even if that is not there yet. Each input is one sample, of which the first 128 KiB count; with `-BN`, each piece of N bytes is one, whatever its size. At least five samples are needed, and together they should be about a hundred times larger than the dictionary. Inputs that are not regular files are left out. `-MN` limits the bytes read, which are 2 GiB otherwise. The level is the one that the dictionary will be used with.

- **`--train-cover[=k=N,d=N,steps=N,split=N,shrink[=N]]`**\
  Choose segments of k bytes whose strings of d bytes occur in the most samples. Without k, try steps lengths from 50 to 2000 (default 40), and without d, try 6 and 8. Train on split percent of the samples (default 100), at least one, and judge the result with the rest. With both k and d there is nothing to choose, and all samples are used. With shrink, take the smallest dictionary that is at most N percent worse than the best (default 1).

- **`--train-fastcover[=k=N,d=N,f=N,steps=N,split=N,accel=N,shrink[=N]]`**\
  Do the same with a table of 2^f entries (default 20), and count only one string in accel (default 1). The default split is 75. Without settings this is `--train`, which tries four steps and a d of 8.

- **`--train-legacy[=selectivity=N]`**\
  Do the same, but use only strings that at least one sample in 2^N has. The default is 9.

- **`--maxdict=N`**\
  Limit the size of the dictionary. The default is 112640 bytes, and the least is 256.

- **`--dictID=N`**\
  Set the number that identifies the dictionary. Otherwise it follows from the content.

- **`--mmap-dict`**, **`--no-mmap-dict`**\
  Accepted; a dictionary is always read as a whole.

## Measurements

- **`-b[N]`**\
  Compress and restore the inputs in memory at level N, and show the sizes and the speeds of the fastest runs. Nothing is written. With `-d`, the inputs are compressed files, and only restoring is timed. Without inputs, use ten million bytes of synthetic text. `-BN` cuts the inputs into pieces of N bytes.

- **`-eN`**\
  Go on to level N, or to 22, the highest one. `--adapt` has no effect here.

- **`-iN`**\
  Repeat each measurement for at least N seconds. The default is 3.

- **`-S`**\
  Show a result for each file instead of one for all.

- **`--trace=file`**\
  Add a line of comma-separated values for each input to a file: sizes, settings, time, ratio, and speed. A new file gets a header first. Inputs and results in other formats get no line. The file must not be an input, a dictionary, or a result of the same run, standard output and pipes included: that is an error, and nothing is done. With `-t`, standard output is free for the lines, as there are no results. An input that is missing stays missing if the file has its name. Only a device such as `/dev/null` can be both. Other versions of zstd can mix the lines with the data.

## Frames

- **`-C`**, **`--check`**, **`--no-check`**\
  Store a checksum, or verify it. This is the default.

- **`--content-size`**, **`--no-content-size`**\
  Store the size of the original, or leave it out.

- **`--no-dictID`**\
  Leave out the number of the dictionary.

- **`--stream-size=N`**\
  State the exact size of standard input, which the frame then holds. Another size is an error. 0 means that the size is unknown. The other formats ignore this option.

- **`--size-hint=N`**\
  State the likely size of standard input.

- **`--target-compressed-block-size=N`**\
  Aim for blocks of N bytes.

- **`--compress-literals`**, **`--no-compress-literals`**\
  Compress the bytes that do not repeat, or store them as they are, which is faster to restore. Every level compresses them unless this says otherwise.

- **`-MN`**, **`--memory=N`**\
  Refuse to restore a frame whose window needs more memory. The default is 128 MiB.

## Messages

- **`-q`**, **`--quiet`**\
  Show errors only. Given twice, show nothing.

- **`-v`**, **`--verbose`**\
  Show more.

- **`--progress`**, **`--no-progress`**\
  Show or hide the counter.

- **`-h`**, **`-H`**, **`--help`**\
  Show help.

- **`-V`**, **`--version`**\
  Show the version.

## Exit status

Exit 0 on success, and 1 if a file was not converted. The others follow. After a write error, zstd converts nothing more and exits 70. A wrong `--stream-size` gives 11, too few samples for a dictionary give 14, and a file whose size changes while it becomes an lz4 file gives 38.

## Environment

`ZSTD_CLEVEL` supplies a default level, and `ZSTD_NBTHREADS` a default for `-T`.

## Related

[unzstd(1)](unzstd.md), [zstdcat(1)](zstdcat.md), [zstdmt(1)](zstdmt.md), [zstdgrep(1)](zstdgrep.md), [zstdless(1)](zstdless.md), [tar(1)](tar.md)

[Manual page](../../userland/man/pages/man1/zstd.1) · [All commands](README.md)
