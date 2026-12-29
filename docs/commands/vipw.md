<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/vipw.8. Do not edit it by hand. -->

# vipw

Edit the password database under the password lock.

Not compared with an original yet. It has [10 test cases](../../userland/vipw/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
vipw [OPTIONS]
```

VISUAL, or else EDITOR, names the editor. The shell sh(1) reads it, so it can have arguments, as in `EDITOR="emacs -nw"`. The default is vi. If the editor fails, nothing changes, and vipw ends with its status, or with 1 if a signal ended it.

passwd and shadow are one edit, under the locks of both. After a change to the first file, vipw offers the other one. To add, delete, or rename an entry, answer y and make the same change there. vipw writes the files only when every entry is in both, and names each entry that is in only one. It then offers another attempt, which keeps the edited copies. Any other answer, or the end of the input, means no. Two separate runs, vipw and then vipw `-s`, cannot make such a change.

Removing or renaming a user leaves the old name in the group files. vipw names each such group, and vigr changes it. Only a process without elevated IDs may select an offline tree.

## Options

- **`-s`**, **`--shadow`**\
  Edit the protected counterpart.

- **`-g`**, **`--group`**\
  Choose group records.

- **`-p`**, **`--passwd`**\
  Choose user records.

- **`-q`**, **`--quiet`**\
  Suppress the unchanged message, and offer the other file only when the two do not match.

- **`-h`**, **`--help`**\
  Show usage.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so vipw refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD vipw edits `/etc/master.passwd`, with all ten fields, and pwd\_mkdb(8) makes the databases of it. It takes no file with a line that is no record, two lines of one name, or no user ID 0. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works).

[Manual page](../../userland/man/pages/man8/vipw.8) · [All commands](README.md)
