<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rnano.1. Do not edit it by hand. -->

# rnano

Edit only the files named at startup.

Compared with **GNU nano 8.4**, the version in Debian 13, in all of its [49 test cases](../../userland/rnano/suite).

> [!NOTE]
> **Limits:** The limits of [nano(1)](nano.md) apply.
>
> After Ctrl+X and y, rnano saves a file under its name and leaves at once. GNU rnano first shows that name at the prompt Write to File.
>
> When a signal or the loss of the terminal ends rnano, unsaved text is lost, as in GNU rnano.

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

## Related

[nano(1)](nano.md)

[Manual page](../../userland/man/pages/man1/rnano.1) · [All commands](README.md)
