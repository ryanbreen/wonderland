<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sudoedit.8. Do not edit it by hand. -->

# sudoedit

Edit files as another user.

Compared with **sudo 1.9.16p2**, the version in Debian 13, in 15 of its [23 test cases](../../userland/sudoedit/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Editor](#editor) · [What it refuses](#what-it-refuses) · [Exit status](#exit-status) · [Files](#files) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Edit the hosts file.

```sh
sudoedit /etc/hosts
```

Edit a file of the user www with ed.

```
SUDO_EDITOR='ed -s' sudoedit -u www /srv/www/index.html
```

## Usage

```
sudoedit [-ABkNnS] [-C NUM] [-g GROUP] [-p PROMPT] [-T TIME] [-u USER] FILE...
sudoedit -h | -V
```

sudoedit edits files that another user, root by default, may read and write. It does the same as sudo `-e`.

It copies each FILE to a temporary file that belongs to you, runs your editor on the copies with your own rights, and writes back each copy that changed. So the editor, and what you start from it, never has the rights of the other user. A FILE that does not exist is made when its copy has changed.

A rule in `/etc/sudoers` has to allow the command sudoedit for the files, by their absolute paths. [sudoers(5)](sudoers.5.md) describes this. sudoedit asks for your password as [sudo(8)](sudo.md) does. [passwd(5)](passwd.5.md) says which hashes can be checked, and which program a yescrypt one needs.

The file keeps its owner, its mode, and its other names, because sudoedit writes into the file itself. Before that it puts the old contents and the new ones next to the file, each in a hidden file with the same name and eight random characters behind it. Without room for both, it changes nothing. Where the other user cannot make files, the old contents go to `/var/tmp` or `/tmp`. If a write into the file fails all the same, sudoedit puts the old contents back. When there is no room for that, the saved file takes the place of the file, with the same owner and mode, but without access control lists and extended attributes, and other names of the file keep the damaged contents. If even that fails, sudoedit says that the file is damaged and where the old contents are. The original takes no such care, and can leave a file half written.

When you leave a copy empty, sudoedit asks before it empties the file. A new file has the mode 0644 without the bits of the umask that [sudo(8)](sudo.md) gives a command, and the editor has that umask too. With !umask in the policy that is your own umask, which the original ignores for the new file.

## Options

- **`-u`**, **`--user=USER`**\
  Open the files as USER, a name or # and a user ID.

- **`-g`**, **`--group=GROUP`**\
  Open them with the primary group GROUP, a name or # and a group ID.

- **`-C`**, **`--close-from=NUM`**\
  Close the editor's descriptors from NUM up, and not those from the policy's closefrom setting up. NUM is at least 3. The policy has to have the `closefrom_override` setting.

- **`-T`**, **`--command-timeout=TIME`**\
  End the editor after TIME, as [sudo(8)](sudo.md) describes, and write nothing back, also when the editor catches the signals and ends with status 0. The original then writes back what is there. The same goes for a time in the policy. For this option the policy has to have the `user_command_timeouts` setting.

- **`-k`**, **`--reset-timestamp`**\
  Ask for the password whatever is remembered, and do not remember the answer.

- **`-N`**, **`--no-update`**\
  Do not remember this authentication. This does not go with `-k`.

- **`-n`**, **`--non-interactive`**\
  Fail with an error where sudoedit would ask for a password.

- **`-p`**, **`--prompt=PROMPT`**\
  Ask with PROMPT, as [sudo(8)](sudo.md) describes.

- **`-S`**, **`--stdin`**\
  Read the password from standard input. If that is a terminal, the password does not show.

- **`-A`**, **`--askpass`**\
  Let the program that `SUDO_ASKPASS` or `/etc/sudo.conf` names ask for the password, as [sudo(8)](sudo.md) describes.

- **`-B`**, **`--bell`**\
  Ring the bell with the prompt.

- **`-h`**, **`--help`**\
  Show help.

- **`-V`**, **`--version`**\
  Show the version.

- **`--`**\
  End the options.

sudoedit refuses `-D` (chdir) and `-R` (chroot), because it edits files only in its own root directory and names them from where the caller is. `-r` (role) and `-t` (type) are for SELinux, and are not options here.

## Editor

The first of `SUDO_EDITOR`, VISUAL, and EDITOR that is set and not blank names the editor. It can have arguments, separated by blanks, and quotation marks or backslashes around those that have blanks. An argument `--` is an error. Without one, the editor is the first of the policy's editor setting that exists, which is `/usr/bin/editor` or `/bin/vi` by default. The editor keeps your environment.

The copies are in `/var/tmp`, or in `/tmp` if you cannot write there. A copy has the name of its file and eight random characters before the extension. A name that would be too long is shortened.

## What it refuses

These rules keep you, or a program of yours, from leading the edit to another file.

- Only a regular file can be edited.
- A FILE that is a symbolic link needs the FOLLOW tag or the `sudoedit_follow` setting.
- A file in a directory that you can write, or that belongs to you, is refused, unless the setting `sudoedit_checkdir` is off. The mode of your own directory does not matter, because you can change it. A link on the way in such a directory is refused too. Both also hold for each step that a link leads to, and with FOLLOW, where the original follows such a link. They do not hold for root.
- A file that someone else changed while you edited it is not overwritten, and your copy stays. sudoedit looks for that just before it writes into the file, so only a change in the moment between the two can be lost. When another program renames a file over the name during the write, or puts another directory in the place of one above it, sudoedit sees that afterwards, says so, and keeps your copy, because your changes went into the file that lost the name. The original overwrites the one, and says nothing of the other. For the same reason a second change to a FILE that you named twice is refused.
- Files of a user who has a chroot in [limits.conf(5)](limits.conf.5.md). The original starts the editor in that root directory.

If something cannot be written back, sudoedit names the copy that has your changes. If something else than the terminal's keys sends sudoedit the signal HUP, INT, QUIT, or TERM, it passes the signal to the editor, writes nothing back, and names the changed copies. Signals that the editor sends do not count. On macOS nothing tells a key from another process, so INT and QUIT do not count there when sudoedit has a terminal.

The same goes for an editor that ends by a signal, or with a status above 128, which is how a shell reports that. It can have written half a copy, as at a limit for the size of files. The original writes back what is there in all these cases.

## Exit status

The status of the editor, or 1 if sudoedit refuses, if it can open none of the files, or if it cannot write one back. If the editor ends by a signal, sudoedit ends by the same one.

## Files

- **`/etc/security/limits.conf`**, **`/etc/security/limits.d/*.conf`**\
  The editor runs with the limits that these files give the user whose files it edits. If that user has too many logins, sudoedit says so and ends with 1. See [limits.conf(5)](limits.conf.5.md).

- **`/etc/pam.d/sudo`**\
  The rules for the password, the account, and the session of the editor, if this system has any, as in [sudo(8)](sudo.md). See [pam.d(5)](pam.d.5.md).

## Where it works

On macOS sudoedit refuses at the start with status 1. Passwords and sessions belong to Apple's own login system there. Use Apple's sudo(8) with `-e`.

## Related

[sudo(8)](sudo.md), [sudoers(5)](sudoers.5.md), [limits.conf(5)](limits.conf.5.md), [visudo(8)](visudo.md), [vi(1)](vi.md)

[Manual page](../../userland/man/pages/man8/sudoedit.8) · [All commands](README.md)
