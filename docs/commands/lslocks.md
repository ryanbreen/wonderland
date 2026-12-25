<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/lslocks.8. Do not edit it by hand. -->

# lslocks

List local file locks.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 2 of its [4 test cases](../../userland/lslocks/suite).

> [!NOTE]
> **Limits:** Lock and mount snapshots are limited to 1 MiB each, command names to 4096 bytes, and reports to 64 columns and an 8 MiB cell budget.

## Usage

```
lslocks [-binru] [-p PID] [-o LIST] [--output-all]
```

Read `/proc/locks`. Use `-p` or `--pid` to select a process. Use `-o` or `--output` with a comma-separated list of columns. A leading + appends to the default columns. `LSLOCKS_COLUMNS` sets the initial selection.

The default columns are COMMAND, PID, TYPE, SIZE, MODE, M, START, END, and PATH. M is 1 for a mandatory lock. A star marks a waiting request. An END of 0 can indicate a lock to the end of the file. Use `--output-all` to include INODE, MAJ:MIN, and BLOCKER. The Breenix report contains held locks only. It cannot identify individual descriptors sharing ownership, so HOLDERS is unavailable.

Use `-b` for bytes, `-n` to omit headings, and `-r` for space-separated fields. Paths are untruncated even without `-u`. If the owner descriptor cannot be resolved, the size is blank and the path is the mount point when known, followed by three dots. Use `-i` to omit such entries.

## Related

[flock(1)](flock.md), proc\_locks(5)

[Manual page](../../userland/man/pages/man8/lslocks.8) · [All commands](README.md)
