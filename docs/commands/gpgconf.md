<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gpgconf.1. Do not edit it by hand. -->

# gpgconf

Tell where gpg has its files, change its options, and start or end its agent.

Compared with **GnuPG 2.4.7**, the version in Debian 13, in 6 of its [11 test cases](../../userland/gpgconf/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Commands](#commands) · [Environment](#environment) · [Files](#files) · [Exit status](#exit-status) · [Related](#related)

## Examples

Let ssh use the agent.

```
export SSH_AUTH_SOCK=$(gpgconf --list-dirs agent-ssh-socket)
gpgconf --launch gpg-agent
```

Remember passphrases for an hour, from now on.

```sh
echo default-cache-ttl:0:3600 |
    gpgconf --runtime --change-options gpg-agent
```

See whether the option files are fine.

```sh
gpgconf --check-programs
```

End the agent of a folder that is no longer needed.

```sh
gpgconf --homedir "$folder" --kill all
```

## Usage

```
gpgconf [option]... [command] [argument]...
```

gpgconf is for scripts and for programs with windows that work with [gpg(1)](gpg.md). It knows the folders, the sockets, and the option files of gpg, [gpg-agent(1)](gpg-agent.md), and [pinentry(1)](pinentry.md), and it can change the options without breaking a file. Without a command it lists the programs.

What it prints for programs has one line for each thing, with colons between the fields. A percent sign with two digits stands for a colon, a percent sign, or a comma in a field.

A *program* is gpg, gpg-agent, dirmngr, or pinentry. dirmngr is a server of the original that asks key servers. Here gpg asks them itself, and the options of dirmngr are those that gpg reads from `dirmngr.conf`. gpgsm, keyboxd, scdaemon, and tpm2daemon are listed if the packages of others that have them are here.

## Options

- **`--homedir folder`**\
  The folder with the keys, in place of `~/.gnupg`.

- **`--chuid user`**\
  Be this user first, which only root can.

- **`-o`**, **`--output file`**\
  Write there, and not to standard output.

- **`-0`**, **`--null`**\
  With `--list-dirs`, end each line with a zero byte.

- **`-n`**, **`--dry-run`**\
  Change no option.

- **`-r`**, **`--runtime`**\
  Tell the running agent of a change of its options.

- **`--status-fd n`**\
  Write SUCCESS or FAILURE to this descriptor at the end.

- **`-v`**, **`--verbose`**, **`-q`**, **`--quiet`**\
  Tell more, or less.

## Limits

- The file `/etc/gnupg/gpgconf.conf` with options for all users is not read, and `--list-config`, `--check-config`, and `--apply-defaults` say so.
- `--lock` is refused, because gpg holds a lock only while it runs. `--query-swdb` knows of no newer version, and asks nobody.
- Options that have no effect here are not offered for a change, and the descriptions are our own.
- `--dry-run` changes nothing at all, and an option file has no copy of its old content beside it after a change.

## Commands

### Folders and sockets

- **`-L`**, **`--list-dirs [name...]`**\
  Print all folders and sockets with their names, or for each *name* the path alone. The names are sysconfdir, bindir, libexecdir, libdir, datadir, localedir, socketdir, dirmngr-socket, keyboxd-socket, agent-ssh-socket, agent-extra-socket, agent-browser-socket, agent-socket, and homedir.

- **`--create-socketdir`**\
  Make the folder for the sockets below `/run/user`, or say why that cannot be. The agent does it by itself for the usual folder of keys.

- **`--remove-socketdir`**\
  Remove it, if it is empty.

### Programs that run

- **`-K`**, **`--kill program`**\
  End the agent, or another server. With all, end each one. It is no error if none runs.

- **`-R`**, **`--reload [program]`**\
  Make it read its options again. The agent forgets its passphrases then.

- **`--launch program`**\
  Start it, if it does not run.

### Options

- **`--list-components`**\
  List the programs with their names, what they are for, and where they are.

- **`--check-programs`**\
  Try each program: whether it runs, and whether its option file is fine. The fields behind the path are 1 or 0 for these two, then the file, the line, and the reason of a fault.

- **`--check-options program`**\
  The same for one.

- **`--list-options program`**\
  List the options that can be changed here. The fields are the name, flags, the level (0 for everybody, up to 3 for nobody), a description, the type, the type that it is a case of, what the value is called, the usual value, the value without one, and the value in the file. A text has a quote in front.

- **`--change-options program`**\
  Change options with lines of standard input. name:0:value sets one, and name:16: takes it away. A value has the form of the last field above. The program tries the new file before it takes the place of the old one, and if it refuses it, nothing changes. All lines of the file that are about something else stay as they are.

- **`--apply-profile file`**\
  Do the same with a file that has the name of a program in brackets, and under it lines as in an option file. A name without a dot or a slash is a file with `.prf` at its end in datadir.

### Look for a fault

- **`-V`**, **`--show-versions`**\
  Print the versions of these programs.

- **`-X`**, **`--show-configs`**\
  Print the folders, what is wrong with the one for the sockets, and all option files.

- **`--unlock name`**\
  Remove the lock that another gpg left at *name*. The locks of this gpg end by themselves.

- **`--help`**, **`--version`**\
  Show a summary, or the version.

## Environment

- **`GNUPGHOME`**\
  The folder with the keys.

## Files

- **`~/.gnupg/gpg.conf`**, **`~/.gnupg/gpg-agent.conf`**, **`~/.gnupg/dirmngr.conf`**\
  The options of the programs.

## Exit status

0 when all went well, 1 after an error, and 2 for a wrong option or a command without its argument.

## Related

[gpg(1)](gpg.md), [gpg-agent(1)](gpg-agent.md), [gpg-connect-agent(1)](gpg-connect-agent.md), [pinentry(1)](pinentry.md)

[Manual page](../../userland/man/pages/man1/gpgconf.1) · [All commands](README.md)
