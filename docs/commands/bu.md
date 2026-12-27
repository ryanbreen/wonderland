<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bu.1. Do not edit it by hand. -->

# bu

Run any Wonderland command from one program.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> Never make bu, or a link to it, set-user-ID or set-group-ID. The bit belongs to the file, so it would cover every command in it, and any user could read and replace root's files. bu refuses to run when its real and effective user or group IDs differ. It does not detect file capabilities, so do not give it any.
>
> Wonderland has had no outside audit. Do not put it in place of the system's own tools, and do not rely on its TLS or SSH code to protect secrets.

## Examples

Run sort.

```sh
bu sort names.txt
```

Make the links in a directory to put on PATH.

```sh
bu --install ~/wonderland
```

## Usage

```
bu COMMAND [ARGUMENT]...
bu --list
bu --help
bu --version
bu --install DIR [--symlink|--hardlink] [--privileged] [--object-tools]
   [--original-names]
```

bu holds the Wonderland commands in one file. It runs the command named by its first operand. Run through a link, it runs the command that the link is named after, whatever name the program that starts it gives, as with exec `-a` in a shell. sh and ash are other names for psh. They are not in the list, so `--install` does not put another sh ahead of the system's. rbash is another name for bash, which starts it as a restricted shell. `--install` links it, though it is not in the list either. nginx and certbot are other names for teapot and waxseal, which `--original-names` links.

## Options

- **`--list`**\
  Print the name of each command, one per line.

- **`--help`**\
  Print a summary of the usage.

- **`--version`**\
  Print the release. Each command has a version of its own, which its own `--version` prints.

- **`--install DIR`**\
  Create DIR if it is missing, and make a link to bu in it for each command except the privileged names below and, on macOS, the object tools below. Afterward, print the names that were left out.

  The same command can be run again, for example after a rebuild. A link that already leads to this bu is kept, or becomes a hard link with `--hardlink`. Any other file is never replaced: the first one found ends the installation with an error that names it. A name that is left out is not removed if an earlier installation linked it.

- **`--symlink`**\
  With `--install`, make symbolic links. This is the default.

- **`--hardlink`**\
  With `--install`, make hard links. DIR has to be on the file system that holds bu. A hard link keeps the program it was made from, so after a rebuild the old links are not links to the new bu: install into an empty directory.

- **`--privileged`**\
  With `--install`, link the privileged names too: chage, chfn, chsh, crontab, expiry, gpasswd, mount, newgidmap, newgrp, newuidmap, passwd, sg, su, sudo, sudoedit, umount, wall, and write. Systems install these set-user-ID or set-group-ID. A link to bu cannot be, so most of them work only for root.

- **`--object-tools`**\
  With `--install` on macOS, link the object tools too: ar, nm, objcopy, objdump, ranlib, readelf, size, and strip. They handle ELF files. Apple's linker rejects the archives that ar and ranlib write, and none of them reads macOS object files, so with DIR first in PATH they break builds of C code, those that cargo runs included. On other systems these names are always linked, and the option changes nothing.

- **`--original-names`**\
  With `--install`, also link nginx, which leads to teapot, and certbot, which leads to waxseal. These two commands have names of their own, and are compatible with nginx and Certbot. bu runs them by both names in any case. In the manual pages' directory, links such as nginx.8 to teapot.8 do the same for [man(1)](man.md).

## Limits

On Breenix, on Linux without `/proc`, and on FreeBSD through a symbolic link with a relative path, bu does not know the name of the link. The name that the program that starts it gives counts there. A shell gives the name of the link unless exec `-a` says otherwise. On FreeBSD, a given name that is a command counts through a hard link too.

## Exit status

The status of the command, 127 if there is no command of that name, 126 if bu was started set-user-ID or set-group-ID, 2 for a usage error, or 1 if `--install` failed.

[Manual page](../../userland/man/pages/man1/bu.1) · [All commands](README.md)
