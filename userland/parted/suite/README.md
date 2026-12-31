# parted cases

The reference is parted 3.6 of Debian 13. Its output was captured by `tools/bcapture`, and most cases also hold the
disk that it left behind, byte by byte but for the identifiers that it chose. The messages have the words of the
reference, because scripts read them.

The disks are images of 256 KiB, or of 3 MiB where a partition has to be aligned. `blank` has no table, `gpt` and
`msdos` have a few partitions, `gpt-no-main`, `gpt-no-backup`, and `gpt-no-both` have damaged copies, `gpt-grown` is
larger than its table says, and in `gpt-grown-torn` a write to it was cut off. `gpt-early` also keeps partitions away from the
end of its table, the copies in `gpt-differs` are not the same, the MBR of `gpt-hidden` has no entry, and `gpt-name` has
control characters in a name. In `msdos-circle`, the last boot record leads back to the first. `fat` is a file system
without a table, and `bsd` has a BSD label that is cut short. `others` has a disk with each table of a computer that is
no PC, and `amiga` and `pc98` are two of them alone.

These cases were written by hand, and `golden/ORACLE` says why for each:

| Cases | Why |
| --- | --- |
| `help`, `version`, `help-command`, `bad-command`, `option-wrong` | Our own words |
| `rescue`, `rescue-nothing`, `rescue-logical` | The reference also shows its progress |
| `rescue-no-answer`, `rescue-script`, `rescue-start` | Ours writes nothing without an answer, and looks only for what starts in the range |
| `input-ends`, `input-select`, `input-unknown` | Ours ends the input at the first command that fails |
| `grown-torn`, `differs`, `hidden`, `circle` | Ours tells more about a damaged table, and reads as much of it as is safe |
| `name-escaped`, `name-escaped-machine`, `name-escaped-json` | Ours escapes control characters |
| `machine-input` | With `-m`, ours writes the prompts to standard error |
| `free-early` | Ours shows as free only what the table can use |
| `fat-mkpart`, `other-table` | Ours only shows a disk that is one file system, and names a label that does not hold together |

`tests/damage.rs` damages ten thousand tables, some of them on disks that have grown, and has every command work on them.
`tests/change.rs` changes a disk while parted has it open, and has questions that name the whole path of the disk.
`tests/numbers.tsv` has the sectors that the reference makes of 645 starts and ends in every unit, on disks of several
sizes and with sectors of 512 to 4096 bytes, and a test in `src/room.rs` compares ours with them. The other differences from the
reference are under LIMITS in [parted(8)](../../../docs/commands/parted.md).
