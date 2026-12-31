# The commands

This directory is the Cargo workspace of Wonderland's commands.

- Each top-level directory is one command, and a package with a program of its own:
  `userland/ls` is `ls`. A few names differ from the command's: `bracket` is `[`, and
  `mkfs-ext2` is `mkfs.ext2`.
- `crates/` holds the libraries that the commands share, all named `bu-*`. Only `bu-sys`
  talks to the operating system, and only it has unsafe code.
- `COMMAND/suite/` holds a command's test cases and their expected output, and often a
  README about them. `man/pages/` holds the manual pages.
- `batteries/` holds long shell scripts that use many commands together, and
  [scripts that other people wrote](batteries/real-world/README.md).

To build one command, name its package:

```sh
cargo build --manifest-path userland/Cargo.toml --release --locked -p sort
userland/target/release/sort --version
```

On Linux, add the two options that [the README](../README.md#one-command) gives. The program is
then in `userland/target/$target/release`.

To replay its cases against that build, see [Run the tests](../README.md#run-the-tests).
[CONTRIBUTING.md](../CONTRIBUTING.md) lists what a command needs before it is complete.

## Checks on built commands

These Python files check what a recorded case cannot hold, such as a disk image that one
command makes and another reads. They use the debug build, so run `cargo build` for the
commands that they name first. From this directory:

```sh
python3 -m unittest disk_images
```

On Linux, set `BIN` to the whole path of `target/$target/debug`, where the programs are.

| File | What it checks |
|---|---|
| `admin_images.py` | Labels, repairs, and resizing on ext2 and FAT images |
| `disk_images.py` | The bytes that `sfdisk`, `mke2fs`, `mkdosfs`, and others leave on an image |
| `image_commands.py` | `wipefs`, `blkid`, `fsck`, and `mkfs` on images |
| `repair_images.py` | `debugfs`, `e2fsck`, and `e2undo` on ext2 images |
| `test_elf_outputs.py` | `ldd`, `readelf`, `nm`, and `objdump` on a pair of shared libraries. It needs `clang` |
| `test_zic_locale_attr.py` | `zic` and `zdump`, `localedef` and `locale`, and the attribute commands, each pair on the other's output |
| `test_hardlink_fadvise_setpgid.py` | `hardlink`, `fadvise`, `setpgid`, and `bits` |

`python3 systemd-lab/beside.py PROGRAMS` starts a container of Debian 13 with systemd as process 1, and
runs `systemctl`, `service`, `journalctl`, `hostnamectl`, `localectl`, and `timedatectl` there beside
the originals. PROGRAMS is a folder with ours for Linux.

`python3 closed_stdio.py target/debug` starts 14 commands, from `cmp` to `tar`, with a standard
stream closed. Its `cases` list names them.
`disk_oracles.py` has the original `fsck.fat`, `e2fsck`, and `sfdisk` read images that ours
made, and needs the container of [bcapture](../tools/bcapture/README.md).
