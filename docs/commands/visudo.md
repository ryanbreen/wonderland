<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/visudo.8. Do not edit it by hand. -->

# visudo

Edit the sudo policy safely.

Compared with **sudo 1.9.16p2**, the version in Debian 13, in 25 of its [29 test cases](../../userland/visudo/suite).

## Usage

```
visudo [-IOPqs] [[-f] FILE]
visudo -c [-IOPqs] [[-f] FILE]
```

visudo edits `/etc/sudoers`, or FILE, and then each file that it includes. It locks the files against a second visudo, gives the editor a copy with the suffix `.tmp`, and checks the whole policy with the edited copies in place. Only a policy without mistakes is installed. For `/etc/sudoers`, or with both `-O` and `-P`, a file or include directory that sudo does not trust is an error too. Each file is then replaced in one step.

If a `.tmp` file already exists, visudo names it and stops before starting the editor. Check the saved draft before moving it aside. If another visudo is editing a new file, visudo reports that file as busy instead.

Every `.tmp` file that remains when visudo ends was made during this run, either by visudo or by the editor saving over the draft. visudo removes each one when it leaves without changes, when the editor fails, when an installation fails, and when SIGHUP, SIGINT, SIGQUIT, or SIGTERM ends it. In the last case visudo then ends by that signal. A signal that was ignored when visudo started stays ignored. A failed installation also puts back every file already installed, so the edits are lost. A replacement stays in place unless the file visudo opens under the draft's name is a regular file with a single name and the draft's owner. visudo ignores SIGINT and SIGQUIT while the editor runs, because the terminal sends them to the editor too.

A file in an include directory is edited only when it has an error. Use `-f` to edit such a file on its own.

After a mistake visudo names the file, the line, and the column, shows the line with a mark below the wrong word, and asks what to do. The value of a setting that is wrong is named without the line. sudo goes on without most lines that have a mistake, as [sudoers(5)](sudoers.5.md) says, but for visudo each one is an error.

A setting, a tag, an option, or a group of another database that the original has and that sudo here does not support is an error too, if sudo refuses the policy because of it. If sudo goes on without it, visudo only warns, also with `-c`. A netgroup that this machine does not know is no error for visudo, because the policy can be for others.

The answers are:

- **`e`**\
  Edit again, at the line of the error.

- **`x`**\
  Leave without changes. The end of the input means the same.

- **`Q`**\
  Install the policy with its errors. sudo then goes on without the lines that have them, or refuses everyone, root included, until the policy is repaired. [sudoers(5)](sudoers.5.md) says when.

An editor that fails changes nothing.

## Options

- **`-c`**, **`--check`**\
  Check the policy and change nothing. With `-` as FILE, check standard input. The owner and the mode of `/etc/sudoers` and of the files that it includes are checked too: each belongs to root and group 0, and has mode 0440, although sudo also reads one with another mode if nobody else can write it.

- **`-f`**, **`--file=FILE`**\
  Use FILE as the policy.

- **`-I`**, **`--no-includes`**\
  Do not edit the included files, unless one has an error.

- **`-O`**, **`--owner`**\
  Give the file to user 0 and group 0, or check that it belongs to them. This is the default without FILE.

- **`-P`**, **`--perms`**\
  Set the mode to 0440, or check it. This is the default without FILE.

- **`-q`**, **`--quiet`**\
  With `-c`, print nothing about the errors. The exit status has the answer.

- **`-s`**, **`--strict`**\
  Treat a name of an alias that nobody defines, and an alias that contains itself, as errors. That is always the case, and sudo refuses such a policy. An alias that nothing uses is only a warning, with `-c`.

- **`-h`**, **`--help`**\
  Show help.

- **`-V`**, **`--version`**\
  Show the version.

## Environment

- **`SUDO_EDITOR`**, **`VISUAL`**, **`EDITOR`**\
  The editor, with any arguments. The first one that is set counts. If the policy turns `env_editor` off, the editor has to be in the policy's editor setting.

## Files

- **`/etc/sudoers`**\
  The policy.

- **`/etc/sudoers.tmp`**\
  The copy being edited.

- **`/etc/sudoers.tmp.orig`**\
  A temporary link to the original during installation. If installation fails, visudo uses this link to restore the policy. An existing link or file at this name prevents replacement.

## Exit status

0 for success, and 1 for an error in the policy, a busy file, or a failed edit.

## Related

[sudoers(5)](sudoers.5.md), [sudo(8)](sudo.md), [vi(1)](vi.md), [vipw(8)](vipw.md)

[Manual page](../../userland/man/pages/man8/visudo.8) · [All commands](README.md)
