<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/filefrag.8. Do not edit it by hand. -->

# filefrag

Report how a file's blocks lie on disk.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [8 test cases](../../userland/filefrag/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
filefrag [-b[SIZE]] [-BeEkPsvVxX] FILE ...
```

Print how many extents each FILE occupies, and with `-v` or `-e` each extent's logical and physical range. filefrag asks the filesystem with FIEMAP, and falls back to FIBMAP, one block at a time, where FIEMAP is not served. FIBMAP needs privilege.

With FIBMAP (`-B`, or the fallback), only `-e` prints the extent rows; `-v` prints the filesystem type, the size, and a Discontinuity: note for each run of blocks that starts away from where the last one ended, but no rows, as e2fsprogs' filefrag does. The file's last run gets no note even when it starts away, also as e2fsprogs' filefrag does, so with two separated runs `-Bv` prints no note at all. A script that needs every run reads the rows `-Be` prints, one per run. FIBMAP maps only data, so `-x` never falls back to it: where FIEMAP cannot map the attributes, filefrag reports FIEMAP's refusal.

## Options

- **`-b[SIZE]`**\
  Count in SIZE-byte blocks, with an optional K, M, or G suffix, at most 1G. `-b` alone counts in 1024-byte blocks.

- **`-B`**\
  Use FIBMAP even where FIEMAP is served. With `-x` it still maps the data, as e2fsprogs' filefrag does.

- **`-e`**\
  Print each extent, as `-v` does with FIEMAP; with FIBMAP, only `-e` prints them.

- **`-E`**\
  Print the ext4 extent status cache rather than the extents.

- **`-k`**\
  Count in 1024-byte blocks.

- **`-P`**\
  Load the ext4 extent status cache before mapping.

- **`-s`**\
  Sync the file before mapping it.

- **`-v`**\
  Print the filesystem type, the file's size, and each extent FIEMAP reports; with FIBMAP, the discontinuity notes, none for the last run, instead of the rows.

- **`-V`**\
  Print the version; given twice, also the extent flags understood.

- **`-x`**\
  Map the file's extended attributes rather than its data, with FIEMAP alone.

- **`-X`**\
  Print block numbers in hexadecimal.

## Exit status

0 when every file was mapped. Otherwise the status of the first file that failed: the error number where the request failed, 1 where FIBMAP needs privilege.

## Where it works

Linux and Breenix serve FIEMAP and FIBMAP. Breenix maps BreenFS files with FIEMAP and accepts only its sync flag, so it refuses `-x`; FIBMAP there needs root. `-E` and `-P` are ext4's alone. macOS and FreeBSD have neither request, so filefrag reports each file as unsupported.

## Related

[fstrim(8)](fstrim.md)

[Manual page](../../userland/man/pages/man8/filefrag.8) · [All commands](README.md)
