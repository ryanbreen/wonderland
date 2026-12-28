<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rnano.1. Do not edit it by hand. -->

# rnano

Edit only the files named at startup.

Compared with **GNU nano 8.4**, the version in Debian 13, in all of its [49 test cases](../../userland/rnano/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
rnano [options] [[+line[,column]] file ...]
rnano [options] [[+[crCR](/|?)text] file ...]
```

rnano is nano with these restrictions.

A buffer is saved only under the name it was opened with. A buffer started without a name can create a new file but cannot replace an existing one. Inserting a file, running a command, checking spelling, formatting, and suspending are disabled. No backups are made, and no logs of searches or of cursor positions are read or written, so `-B`, `-C`, `-H`, `-P`, and `-s` are accepted and have no effect.

All other options and keys are those of [nano(1)](nano.md), which describes them.

## Options

- **`-I`**, **`--ignorercfiles`**\
  Read no settings. Without it, rnano reads the same settings as nano.

- **`-v`**, **`--view`**\
  Open files for viewing only.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the version.

## Limits

The limits of [nano(1)](nano.md) apply.

When a signal or the loss of the terminal ends rnano, the text of a changed file is kept in NAME.save beside the file, or in NAME.save.1 and so on, where GNU rnano writes nothing. It goes to no other directory than the one that held the file when it was opened or saved, wherever the path leads by then. When that directory was moved, the text is lost, and so is text without a name.

## Related

[nano(1)](nano.md)

[Manual page](../../userland/man/pages/man1/rnano.1) · [All commands](README.md)
