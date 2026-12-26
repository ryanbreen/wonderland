<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dd.1. Do not edit it by hand. -->

# dd

Copy and convert a file in blocks.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [63 test cases](../../userland/dd/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Operands](#operands) · [Environment](#environment) · [Signals](#signals) · [Where it works](#where-it-works) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Copy the first 4 KiB:

```sh
dd if=data bs=4K count=1 status=none
```

Save what can be read of a failing disk, with everything at its place:

```sh
dd if=/dev/sdb of=disk.img bs=4K conv=noerror,sync
```

## Usage

```
dd [NAME=VALUE]...
dd --help | --version
```

Copy standard input, or the file of `if=`, to standard output, or to the file of `of=`, in blocks of a chosen size. At the end, and after an error, dd prints on standard error how many whole and partial blocks it read and wrote, how many bytes it wrote, and how fast.

With `bs=` and none of the conversions that change bytes or records, each block goes out as it came in, also a short one. Otherwise the output gathers until it fills a block of `obs=` bytes.

## Operands

- **`if=FILE`**\
  Read FILE instead of standard input.

- **`of=FILE`**\
  Write FILE instead of standard output. FILE is created if it is not there, and cut to the length that `seek=` passes over, unless `conv=notrunc` is given.

- **`bs=N`**\
  Read and write blocks of N bytes. This overrides `ibs=` and `obs=`.

- **`ibs=N`**\
  Read blocks of N bytes. The default is 512.

- **`obs=N`**\
  Write blocks of N bytes. The default is 512.

- **`cbs=N`**\
  The length of a record for `conv=block`, unblock, ascii, ebcdic, and ibm.

- **`skip=N`**, **`iseek=N`**\
  Pass over N input blocks first.

- **`seek=N`**, **`oseek=N`**\
  Pass over N output blocks first.

- **`count=N`**\
  Copy at most N input blocks. A short read counts as a block, so `iflag=fullblock` is needed for an exact amount from a pipe.

- **`conv=LIST`**\
  Convert as the words of LIST say. Commas separate them.

- **`iflag=LIST`**, **`oflag=LIST`**\
  Open or use the input or the output as the words of LIST say.

- **`status=LEVEL`**\
  `none` prints only errors. `noxfer` leaves out the line with the bytes and the rate. `progress` also prints that line about once a second while the copy runs.

N may end in c (1), w (2), b (512), or a letter for a power of 1024: k or K, M, G, T, P, E, Z, Y, R, or Q. KiB, MiB, and so on mean the same, and kB, MB, and so on are powers of 1000. Numbers with an `x` between them are multiplied. In `skip=`, `seek=`, and `count=`, an N that ends in B counts bytes instead of blocks.

### Conversions

- **`ascii`**\
  From EBCDIC to ASCII. With `cbs=`, also `unblock`.

- **`ebcdic`**, **`ibm`**\
  From ASCII to EBCDIC, by one of two tables that differ in five characters. With `cbs=`, also `block`.

- **`block`**\
  Make each line a record of `cbs=` bytes: replace the newline with spaces, and cut a longer line.

- **`unblock`**\
  Replace the spaces at the end of each record of `cbs=` bytes with a newline.

- **`lcase`**, **`ucase`**\
  Change ASCII letters to lower case, or to upper case.

- **`swab`**\
  Exchange each two bytes.

- **`sync`**\
  Fill each short input block with zero bytes, or with spaces for `block` and `unblock`.

- **`sparse`**\
  Seek over an output block of zero bytes instead of writing it. With `notrunc` the bytes that the file has there stay.

- **`noerror`**\
  Go on after a read error. dd prints the error and the statistics so far, and passes over the rest of that input block. With `sync` a block of zero bytes takes its place, and later data keeps its position.

- **`notrunc`**\
  Leave the rest of the output file as it is.

- **`nocreat`**\
  Do not create the output file.

- **`excl`**\
  Fail if the output file is there already.

- **`fsync`**, **`fdatasync`**\
  Before dd ends, wait until the output is on its device, with its attributes or without.

### Flags

- **`fullblock`**\
  Read again until a block is full. Only for `iflag=`.

- **`count_bytes`**, **`skip_bytes`**\
  Count bytes in `count=` or `skip=`. They act in `iflag=`.

- **`seek_bytes`**\
  Count bytes in `seek=`. It acts in `oflag=`.

- **`append`**\
  Write at the end of the file. `conv=notrunc` goes with it, or the file is emptied first.

- **`direct`**\
  Transfer without the page cache. The block size has to suit the device. A last output block that is shorter goes through the cache and is then synced.

- **`directory`**\
  Fail unless the file is a directory.

- **`dsync`**, **`sync`**\
  Wait after each output block until it is on the device, without its attributes or with them. They change nothing for the input.

- **`nonblock`**\
  Do not wait when the file is opened, read, or written.

- **`noatime`**\
  Leave the time of the last access. Only the owner of the file may ask for this.

- **`nocache`**\
  Ask the system to drop the copied data from its cache. With `count=0` it drops the whole file, and dd fails if that cannot be done.

- **`noctty`**\
  Do not make the file the controlling terminal.

- **`nofollow`**\
  Do not follow a symbolic link.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Its decimal mark is that of the sizes, the time, and the speed in the report. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Signals

- **`SIGUSR1`**\
  Print the statistics so far, and go on. On macOS and FreeBSD, SIGINFO, which is Control-T on a terminal, does the same.

- **`SIGINT`**\
  Print the statistics, and end by the signal. If the caller had this signal ignored, it stays ignored.

## Where it works

On macOS `conv=fsync`, `conv=fdatasync`, `oflag=sync`, and `oflag=dsync` also flush the cache of a disk device.

## Exit status

0 if everything was copied, also when `conv=noerror` passed over errors, and otherwise 1.

## Limits

`direct` is only on Linux and FreeBSD, and `noatime` only on Linux and Breenix. Elsewhere dd refuses these flags. The reference's flags for other systems, such as cio, binary, and text, are refused everywhere.

These differ from the reference on purpose:

- `skip=` passes over exactly the bytes of N blocks. The reference counts a short read from a pipe as a whole block there, so it can leave data in that should be skipped. `count=` with bytes is exact in the same way.
- Where `skip=` is more than any file can hold, an existing output keeps its contents. The reference empties it, and then copies nothing.
- `conv=noerror` stops where no later part of the input can be read: a directory, a terminal, or an input that cannot seek. The reference repeats the same error without end.
- With `iflag=fullblock`, the bytes that were read before an error in the same block are written, and `sync` pads them. The reference drops them, unless `noerror` is given too.
- `conv=sparse` has no effect when the output is opened to append. The reference loses the zero bytes there.
- A `seek=` of fewer bytes than a block keeps the first bytes of an existing file. The reference can replace them with zero bytes.
- `seek=` fails on a pipe. The reference waits to read from it.

## Related

[cat(1)](cat.md), [cp(1)](cp.md), [truncate(1)](truncate.md)

[Manual page](../../userland/man/pages/man1/dd.1) · [All commands](README.md)
