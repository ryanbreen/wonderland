<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/vigr.8. Do not edit it by hand. -->

# vigr

Edit the group database under the password lock.

Not compared with an original yet. It has [10 test cases](../../userland/vigr/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
vigr [OPTIONS]
```

VISUAL, or else EDITOR, names the editor. The shell sh(1) reads it, so it can have arguments, as in `EDITOR="emacs -nw"`. The default is vi. If the editor fails, nothing changes, and vigr ends with its status, or with 1 if a signal ended it.

group and gshadow are one edit, under the locks of both. After a change to the first file, vigr offers the other one. To add, delete, or rename an entry, answer y and make the same change there. vigr writes the files only when every entry is in both, and names each entry that is in only one. It then offers another attempt, which keeps the edited copies. Any other answer, or the end of the input, means no. Two separate runs, vigr and then vigr `-s`, cannot make such a change.

An edit of one group file carries its member lists over to the other. When both are edited, the lists must agree. A new member needs an account. Only a process without elevated IDs may select an offline tree.

vigr does not throw away what was edited. When the new contents do not become the database, because they are refused, the disk is full, or vigr is stopped, the edited copy goes to `/etc/group.edited`, or to `/etc/gshadow.edited`, and a message says so. If there is such a file already, the name ends in `-2`, `-3`, and so on. Only root can read it. After a kill it is the next command that changes accounts that does this.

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

On macOS the accounts are not in `/etc/passwd`, so vigr refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD vigr takes the lock of pw(8). There is no gshadow(5).

[Manual page](../../userland/man/pages/man8/vigr.8) · [All commands](README.md)
