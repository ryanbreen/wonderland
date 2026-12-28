<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/grpck.8. Do not edit it by hand. -->

# grpck

Check group files, repair them, or sort them by ID.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [12 test cases](../../userland/grpck/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

## Usage

```
grpck [OPTIONS] [GROUP [GSHADOW]]
```

grpck looks at each line of `/etc/group` and `/etc/gshadow`, or of the files that the operands name. It reports what is wrong, and asks a question about what it can repair. An answer is a line of standard input. One that starts with y or Y is a yes, and every other answer, or none, is a no. With one operand it checks that file alone.

It asks whether to delete a line without the right fields, a line of a group that has another one, a line of gshadow without a group in group, and a member or an administrator who is no user in passwd. It asks whether to add a group without a line in gshadow. It also reports a group name that a new group cannot have, group ID 4294967295, and a group in gshadow whose password field in group is not x. It names the members that only one of the two files has, which alone does not change the exit status. A line of group that starts with + or `-` is for NIS, and is left as it is.

The files are written once, after the last question, and each old file stays beside the new one with `-` at the end of its name. If the old group has a password, only root can read that copy. The copy of gshadow keeps its group, which can at most read it. grpck takes the locks before the first question and lets go of them, so that nobody waits for an answer, and takes them again to write. When a file has changed meanwhile, it writes nothing, and the exit status is 5. The locks are `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock for files with the usual names in a directory named etc, and otherwise a file with `.lock` at the end of the name of each operand. While another program, such as [vipw(8)](vipw.md), has one of them, grpck asks nothing and its exit status is 4.

## Options

- **`-r`**, **`--read-only`**\
  Answer no to every question, take no lock, and change nothing. There is one exception. If a command was stopped while it wrote these files, grpck first puts them back as they were before it, under the lock, and its exit status is 4 if it cannot.

- **`-s`**, **`--sort`**\
  Sort group by ID, and give gshadow the same order, without a question or a report. The lines that are not entries follow, and an entry of NIS and what is behind it stay in their places, in gshadow too. This does not go with `-r`.

- **`-R`**, **`--root DIR`**\
  Resolve every path under DIR.

- **`-q`**, **`--quiet`**\
  This is accepted, and changes nothing, as in the original.

- **`-S`**, **`--silence-warnings`**\
  Leave out the members that only one of the two files has.

## Differences

A question about a line of gshadow has (hidden) in the place of a long field, because the line can have a password hash. The original shows the hash.

`-s` writes nothing, and no copy, when the files have the right order already.

A lock file of an operand outside an etc directory is never replaced, even when its program is gone. The error names it.

A line of gshadow with more than four fields is reported as damaged. The original takes the rest of the line for a member.

`-s` of the original also sorts what is behind an entry of NIS in gshadow.

## Exit status

0 when the files are right or sorted, 1 when the options or operands are wrong, 2 when something is wrong, repaired or not, 3 when a file cannot be opened or DIR cannot be reached, 4 when a file cannot be locked, and 5 when one cannot be written.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so grpck refuses there with status 2, unless there are operands or `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, a name also counts as known if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, grpck says so in the place of its question whether to remove the member or the line. [id(1)](id.md) says how each source is asked, and when one cannot be.

[Manual page](../../userland/man/pages/man8/grpck.8) · [All commands](README.md)
