# parted cases

The reference is parted 3.6 of Debian 13. Its output was captured by `tools/bcapture`, and most cases also hold the
disk that it left behind, byte by byte but for the identifiers that it chose. The messages have the words of the
reference, because scripts read them.

The disks are images of 256 KiB, or of 3 MiB where a partition has to be aligned. `blank` has no table, `gpt` and
`msdos` have a few partitions, `gpt-no-main`, `gpt-no-backup`, and `gpt-no-both` have damaged copies, `gpt-grown` is
larger than its table says, `gpt-early` also keeps partitions away from the end of its table, `fat` is a file system
without a table, and `bsd` has a table that parted does not read here.

These cases were written by hand, and `golden/ORACLE` says why for each:

| Cases | Why |
| --- | --- |
| `help`, `version`, `help-command`, `bad-command`, `option-wrong` | Our own words |
| `rescue`, `rescue-nothing`, `rescue-logical` | The reference writes its progress even into a file |
| `fat-mkpart`, `other-table` | Ours only shows a disk that is one file system, and does not read a BSD disk label |

`tests/damage.rs` damages ten thousand tables and has every command work on them. The other differences from the
reference are under LIMITS in [parted(8)](../../../docs/commands/parted.md).
