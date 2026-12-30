<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/pwck.8. Do not edit it by hand. -->

# pwck

Check password files, repair them, or sort them by ID.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [12 test cases](../../userland/pwck/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

## Usage

```
pwck [OPTIONS] [PASSWD [SHADOW]]
```

pwck looks at each line of `/etc/passwd` and `/etc/shadow`, or of the files that the operands name. It reports what is wrong, and asks a question about what it can repair. An answer is a line of standard input. One that starts with y or Y is a yes, and every other answer, or none, is a no. With one operand it checks that file alone.

It asks whether to delete a line without the right fields, a line of a user who has another one, and a line of shadow without a user in passwd. It asks whether to add a user without a line in shadow, with the password field of passwd and the aging of login.defs(5). It also reports a user name that a new account cannot have, user ID 4294967295, a user whose group, home directory, or shell does not exist, a home that is not a directory, a shell that is one, a user in shadow whose password field in passwd is not x, and a password change in the future. A missing home is no fault of an account whose ID is between `SYS_UID_MIN` and `SYS_UID_MAX` of login.defs(5), or whose home is the NONEXISTENT of that file. A line of passwd or shadow that starts with + or `-` is for NIS, and is left as it is.

The files are written once, after the last question, and each old file stays beside the new one with `-` at the end of its name. If the old passwd has a password, only root can read that copy. The copy of shadow keeps its group, which can at most read it. pwck takes the locks before the first question and lets go of them, so that nobody waits for an answer, and takes them again to write. When a file has changed meanwhile, it writes nothing, and the exit status is 5. The locks are `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock for files with the usual names in a directory named etc, and otherwise a file with `.lock` at the end of the name of each operand. While another program, such as [vipw(8)](vipw.md), has one of them, pwck asks nothing and its exit status is 4.

## Options

- **`-b`**, **`--badname`**\
  Accept every user name. The original has declared this option obsolete, and so there is a warning.

- **`-r`**, **`--read-only`**\
  Answer no to every question, take no lock, and change nothing. There is one exception. If a command was stopped while it wrote these files, pwck first puts them back as they were before it, under the lock, and its exit status is 4 if it cannot.

- **`-s`**, **`--sort`**\
  Sort passwd by ID, and give shadow the same order, without a question or a report. The lines that are not entries follow, and an entry of NIS and what is behind it stay in their places, in shadow too. This does not go with `-r`.

- **`-R`**, **`--root DIR`**\
  Resolve every path under DIR.

- **`-q`**, **`--quiet`**\
  Leave out a missing group, a missing or wrong home directory or shell, a password field that is not x, and a password change in the future. They then do not change the exit status.

## Differences

A question about a line of shadow has (hidden) in the place of a long field, because the line can have a password hash. The original shows the hash.

The original accepts a file as a home, and a directory as a shell.

`-s` writes nothing, and no copy, when the files have the right order already.

A lock file of an operand outside an etc directory is never replaced, even when its program is gone. The error names it.

`-s` of the original also sorts what is behind an entry of NIS in shadow.

## Exit status

0 when the files are right or sorted, 1 when the options or operands are wrong, 2 when something is wrong, repaired or not, 3 when a file cannot be opened or DIR cannot be reached, 4 when a file cannot be locked, and 5 when one cannot be written.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so pwck refuses there with status 2, unless there are operands or `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, a name also counts as known if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, pwck says so in the place of its question whether to remove the member or the line. [id(1)](id.md) says how each source is asked, and when one cannot be.

On FreeBSD pwck refuses to look at the accounts of the system, because pwd\_mkdb(8) `-C` checks master.passwd(5). It takes files of the form of [passwd(5)](passwd.5.md) and shadow(5) as operands.

[Manual page](../../userland/man/pages/man8/pwck.8) · [All commands](README.md)
