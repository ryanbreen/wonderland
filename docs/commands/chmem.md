<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/chmem.8. Do not edit it by hand. -->

# chmem

Set memory online or offline.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [39 test cases](../../userland/chmem/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: no

## Examples

Put 1 GiB of memory into use.

```sh
chmem --enable 1g
```

Take a range out of use, and say what happens.

```sh
chmem -v -d 0x0000000180000000-0x00000001ffffffff
```

Put three blocks into use, by their numbers.

```sh
chmem -e -b 10-12
```

## Usage

```
chmem [options] {-e | -d} {size | range | -b blockrange}
```

Set blocks of the machine's memory online or offline, through the files of `/sys/devices/system/memory`. [lsmem(1)](lsmem.md) lists the blocks and their size.

A *size* is in MiB, or takes a suffix such as m, g, or t. It must be a multiple of the block size. chmem enables blocks from the lowest one up, and disables them from the highest one down, passing over those the kernel refuses.

A *range* is two addresses in the form 0xSTART-0xEND, as lsmem shows them. A *blockrange* is a block number, or two joined by a hyphen.

Without `--zone`, a block that can join the Movable zone does so, which lets it go offline again.

## Options

- **`-b`**, **`--blocks`**\
  The operand is a block number or a range of them.

- **`-d`**, **`--disable`**\
  Set the memory offline.

- **`-e`**, **`--enable`**\
  Set the memory online.

- **`-z`**, **`--zone zone`**\
  Change only blocks that can be in this zone: DMA, DMA32, Normal, Highmem, Movable, or Device. Case does not matter. A block whose zones the system does not tell is never taken offline with this option. When it does not tell those of the first block, `--enable` ignores the option with a warning.

- **`-v`**, **`--verbose`**\
  Report each block.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when all of the memory was set, 64 when part of it was, and 1 when none was or an option is refused. Memory in a range that was already in the state asked for counts as set.

## Notes

Changing memory needs root. Breenix lists its memory blocks and keeps them all online: it refuses each change with "Operation not supported".

## Related

[lsmem(1)](lsmem.md)

[Manual page](../../userland/man/pages/man8/chmem.8) · [All commands](README.md)
