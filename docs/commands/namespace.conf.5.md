<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/namespace.conf.5. Do not edit it by hand. -->

# namespace.conf

Which folders each user has for themselves.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Description](#description) · [Limits](#limits) · [What fills a folder](#what-fills-a-folder) · [Arguments of the module](#arguments-of-the-module) · [Files](#files) · [Related](#related)

## Examples

Give each user but root and adm a `/tmp` and a `/var/tmp`. First root makes the folders:

```sh
mkdir -m 000 /tmp-inst /var/tmp-inst
```

Then these are the lines of the file:

```
/tmp      /tmp-inst/      user:create=1777,root,root   root,adm
/var/tmp  /var/tmp-inst/  user                         root,adm
```

This is the rule, for example at the end of `/etc/pam.d/login` and `/etc/pam.d/sshd`:

```
session  required  pam_namespace.so
```

## Description

The module `pam_namespace` gives a session mounts of its own, in which another folder is in the place of one that all users share, such as `/tmp`. Programs of the session find their own files there, and nobody else's. Root's shell outside still sees them all.

The lines are in `/etc/security/namespace.conf` and then in the `.conf` files of `/etc/security/namespace.d`, in the order of their names. Each has four words:

FOLDER PREFIX METHOD \[USERS]

A # starts a comment. A word with blanks stands in "quotes", or has a backslash in front of each blank. `$HOME` and `$USER` stand for the home and the name of the user. No path may have the part "..".

- **`FOLDER`**\
  The folder that gets another one in its place.

- **`PREFIX`**\
  How the path of the other one starts. For `/tmp` and `/tmp-inst/`, the one of ann is `/tmp-inst/ann`. The folder that all of them are in has to be there, belong to root, and have mode 000, so that nobody gets to the files of others through it.

- **`METHOD`**\
  `user` is a folder for each user, which stays. `tmpdir` is a new one for each session, which is gone at its end. `tmpfs` is an empty file system in memory, for which PREFIX does not matter. `level` and `context` go by the context of SELinux, which is not read here, and so they do what user does.

- **`USERS`**\
  Names with commas between them, for whom the line does not count. With \~ in front, it counts for them alone. Without the word it counts for everybody.

Flags can stand behind METHOD, each with a colon in front:

- **`create=MODE,OWNER,GROUP`**\
  Make FOLDER if it is not there. One that is there stays as it is, whoever has it, unless it is an empty one of root's with mode 000, which a session that did not get further has left. Without MODE it gets what the umask leaves of 0777, and without OWNER and GROUP it is the user's.

- **`iscript=NAME`**\
  Run the program NAME in `/etc/security/namespace.d`, and not `/etc/security/namespace.init`.

- **`noinit`**\
  Run no program.

- **`shared`**\
  With level and context, one folder for all users of a context, which leaves the folder as it is here.

- **`mntopts=OPTIONS`**\
  Options for a tmpfs, with commas between them, such as `size=100M,nosuid`.

## Limits

A session gets its mounts from mount(2) and namespaces, which Linux and Breenix have. Programs in the session that began before, such as a graphical desktop, keep the folders that they had, so a file that one of them has in the old `/tmp` is not in the new one.

On the way to a folder, a link counts only where nobody but root can put one. A session that does not begin leaves no mounts, and the folder of tmpdir goes with its session.

## What fills a folder

If `/etc/security/namespace.init` is there, root runs it for each folder, with four words: FOLDER, the one in its place, 1 if that is new and otherwise 0, and the name of the user. It gets no variables of the session. If its status is not 0, the log says so, and the session begins all the same. If nobody may run it, if a signal ends it, or if others than root can change it, the session does not begin.

If the system stops while the program runs, the folder is there already, so the next session gives it 0.

A new folder has the owner and the mode of FOLDER.

## Arguments of the module

- **`unmnt_remnt`**\
  For [su(1)](su.md) and the like in a session that has its folders already: take away those of the caller, and mount those of the user.

- **`unmnt_only`**\
  Only take them away.

- **`mount_private`**\
  No mount that the system makes later shows up in the session. Without it they do, such as a disk that root mounts. What a session mounts never shows up outside.

- **`gen_hash`**\
  Use a hash of the name for the folder, for names that are too long.

- **`ignore_config_error`**\
  Leave a wrong line out. Without it the session does not begin.

- **`ignore_instance_parent_mode`**\
  Take a folder of PREFIX with another mode than 000. Then others may see in.

- **`unmount_on_close`**\
  Take the mounts away as the session ends. Without it they go with its last process.

- **`require_selinux`**\
  No session without SELinux, and so none at all here.

- **`debug`**, **`use_current_context`**, **`use_default_context`**\
  Change nothing.

## Files

- **`/etc/security/namespace.conf`**, **`/etc/security/namespace.d`**\
  The lines.

- **`/etc/security/namespace.init`**\
  The program that fills a folder, if it is there.

## Related

[pam\_modules(8)](pam_modules.md), [pam.d(5)](pam.d.5.md), [unshare(1)](unshare.md), [mount(8)](mount.md), [lsns(8)](lsns.md)

[Manual page](../../userland/man/pages/man5/namespace.conf.5) · [All commands](README.md)
