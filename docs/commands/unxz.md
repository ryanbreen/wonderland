<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unxz.1. Do not edit it by hand. -->

# unxz

Unpack XZ or LZMA files.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [8 test cases](../../userland/unxz/suite).

## Examples

Restore a tar archive, and keep the compressed file.

```sh
unxz -k archive.txz
```

## Usage

```
unxz [OPTION]... [FILE]...
```

Decode each input. Remove the `.xz`, `.lzma`, or `.lz` suffix for file output. A `.txz` or `.tlz` suffix becomes `.tar`.

A dash or no operands selects standard input. File output normally requires a new destination. Conversion errors leave the source in place.

## Options

- **`-z`**, **`-d`**, **`-t`**, **`-l`**\
  Compress, decompress, test by decoding without writing, or list XZ indexes. The last mode option takes effect.

- **`-c`**, **`--stdout`**\
  Use standard output and retain the input. From damaged input, all that comes before the damage is written, and then an error. Code from a filter such as `--x86` has its true addresses up to there, where the reference writes some that the filter did not change back. A file that is cut off in such code lacks the last bytes before the cut, as with the reference: up to 4 with `--x86`, 3 with `--arm64`, and 15 with `--ia64`.

- **`-k`**, **`--keep`**\
  Retain the input after writing a file.

- **`-f`**, **`--force`**\
  Allow linked inputs and replace an existing destination. The old file stays until the new one is complete, so it survives damaged data, a full disk, and a signal, where the reference has removed it. When two files would get the same name in one run, the first keeps it, and the second is an error and stays as it is, where the reference loses the first. With `-k`, the second replaces it. With `-dc` copy unrecognized input unchanged.

- **`-S SUFFIX`**, **`--suffix=SUFFIX`**\
  Append this suffix for compression or recognize it on input. Raw file output needs a suffix.

- **`--files[=FILE]`**, **`--files0[=FILE]`**\
  After the operands, read names terminated by newline or NUL respectively. Omit FILE to read names from standard input. A listed dash names a file.

- **`-F TYPE`**, **`--format=TYPE`**\
  Choose auto, xz, lzma, raw, or lzip. Auto writes XZ and recognizes containers on input. Lzip is read only. Raw decoding needs matching filters.

- **`-C TYPE`**, **`--check=TYPE`**\
  Select none, crc32, crc64 (default), or sha256 for XZ block integrity.

- **`--ignore-check`**\
  Skip the payload check when recovering data. Header checks still apply.

- **`--single-stream`**\
  Stop after one stream and keep the original.

- **`--no-sparse`**\
  Write zero runs in full when unpacking to a file.

- **`-0 through -9`**, **`-e`**\
  Choose a compression preset (default 6) and optionally increase search effort.

- **`-T N`**, **`--threads=N`**\
  Use up to N workers within the memory budget. Zero chooses automatically. One uses a single stream encoder, while +1 retains threaded block headers.

- **`--block-size=SIZE`**, **`--block-list=SIZES`**\
  Split XZ at a size limit or a comma-separated sequence of lengths. An empty entry repeats the last length. Repeat the final length until EOF, or end with zero for the remainder. The size limit can split an interval. Put a digit and a colon before a length, as in 1:4MiB, to use the filters of `--filters1` to `--filters9` for it. 0 stands for the main chain.

- **`--flush-timeout=MS`**\
  Flush pending LZMA2 data when input stalls after this many milliseconds. Zero disables the timer.

- **`-M SIZE`**, **`--memlimit=SIZE`**\
  Set memory budgets in bytes, KiB, MiB, GiB, or a percentage of RAM. Zero restores defaults. Decoding grows history on demand up to the dictionary size. By default, the workers have a quarter of the memory.

- **`--memlimit-compress=SIZE`**, **`--memlimit-decompress=SIZE`**\
  Set a budget for one direction only.

- **`--memlimit-mt-decompress=SIZE`**\
  Limit parallel decoding. Blocks can still decode sequentially.

- **`--no-adjust`**\
  Fail if compression must change stream settings to fit the budget.

- **`--delta[=dist=N]`**\
  Difference bytes N positions apart (1 through 256). Place before LZMA.

- **`--x86`**, **`--arm`**, **`--armthumb`**, **`--arm64`**, **`--powerpc`**, **`--ia64`**, **`--sparc`**, **`--riscv`**\
  Turn the relative addresses of calls and jumps in the code of this processor into absolute ones, which repeat and so pack smaller. Place before LZMA. Give `start=N`, such as `--x86=start=4096`, when the first byte of the input has another address than 0. It must be a multiple of the size that the processor's instructions are aligned to: 16 for ia64, 4 for arm, arm64, powerpc, and sparc, 2 for armthumb and riscv, and 1 for x86. A chain has at most three such filters or `--delta`. Other data can grow. Unpacking finds the filters in the file, and needs these options only for raw data.

- **`--filters=CHAIN`**\
  Set the whole chain. CHAIN is a preset such as 6 or 9e, or filters separated by spaces or two dashes, with their settings behind a colon, as in `'x86:start=4096` `lzma2:preset=9,dict=1MiB`'.

- **`--filters1=CHAIN ... --filters9=CHAIN`**\
  Set a chain for `--block-list`, which must end with LZMA2.

- **`--filters-help`**\
  List the filters, their settings, and what these take.

- **`--lzma1[=OPTIONS]`**, **`--lzma2[=OPTIONS]`**\
  End a filter chain with LZMA1 for legacy or raw data, or LZMA2 for XZ or raw data. Separate settings with commas. Select preset and dict, literal and position bits (lc, lp, and pb), mode (fast or normal), match finder (`mf=hc3`, hc4, bt2, bt3, or bt4), nice length, and depth. The sum of lc and lp must be at most four.

- **`-q`**, **`-v`**, **`-Q`**\
  Reduce messages, increase detail, or suppress warning exit status. Use `-qq` to silence errors during conversion and `-lvv` for block details.

- **`--robot`**\
  Use machine-readable output for listings, memory, and version reports.

- **`-h`**, **`-H`**, **`-V`**, **`--info-memory`**\
  Show brief help, extended help, the version, or memory limits.

## Environment

Read whitespace-separated options from `XZ_DEFAULTS`, then `XZ_OPT`, then the command line. Environment operands are ignored.

## Exit status

Zero means success, 1 indicates an error, and 2 indicates a warning.

## Related

[xz(1)](xz.md)

[Manual page](../../userland/man/pages/man1/unxz.1) · [All commands](README.md)
