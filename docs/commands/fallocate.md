<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fallocate.1. Do not edit it by hand. -->

# fallocate

Reserve file space or discard data in a range.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 10 of its [12 test cases](../../userland/fallocate/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Reserve 1 GiB for a file at once.

```sh
fallocate -l 1GiB disk.img
```

## Usage

```
fallocate [-c|-i|-p|-x|-z] [-nv] [-o OFFSET] -l LENGTH FILE
fallocate -d [-v] [-o OFFSET] [-l LENGTH] FILE
```

Reserve space starting at `-o` or `--offset` (default 0) for `-l` or `--length` bytes. K and KiB use powers of 1024. KB uses powers of 1000. Larger units follow the same convention. Use `-n` or `--keep-size` to reserve space without extending the file.

Use `-p` or `--punch-hole` to clear a range and free its complete blocks. Use `-d` or `--dig-holes` to free only blocks containing zeros, and the last block of the file if what the file has of it is zeros. Both preserve file length. With no length, digging continues to EOF. Digging never changes what the file holds. When the range ends within the last block, the original can clear data that follows the range. It reads one filesystem block at a time, up to 1 MiB. Keep other writers off the file during this scan.

Use `-z` or `--zero-range` to clear and reserve the range. The operations `-c` (collapse) and `-i` (insert) shift the following data and require filesystem support. BreenFS rejects both.

Not every filesystem can reserve space, and one that cannot gives an error. With `-x` or `--posix`, a zero is then written into each block that holds none of the file's data and has a byte of the range, which takes longer. Keep other writers off the file meanwhile. If the disk is full, the file stays as long as it has become.

Only one of `-c`, `-d`, `-i`, `-p`, `-x`, and `-z` can be used, and `-n` goes with none of `-c`, `-i`, and `-x`.

With `-v` or `--verbose`, the command says how many bytes it reserved, cleared, or moved.

## Exit status

Success returns 0. Errors return 1.

## Where it works

FreeBSD has posix\_fallocate(2), so `-l` and `-x` work there where the file system can reserve space, as UFS can. `-p` uses fspacectl(2): on a file system that cannot make holes, such as UFS, what the file has of the range then holds zeros and keeps its space, and `-v` says how much that is. `-d` is refused there, because it could free nothing. `-n` works for a range within the file, because FreeBSD can reserve nothing behind its end. `-c`, `-i`, and `-z` are not supported there.

On macOS only `-x` works, by writing zeros.

## Related

fallocate(2)

[Manual page](../../userland/man/pages/man1/fallocate.1) · [All commands](README.md)
