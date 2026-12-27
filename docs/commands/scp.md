<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/scp.1. Do not edit it by hand. -->

# scp

Copy files between computers.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [1 test case](../../userland/scp/suite).

> [!NOTE]
> **What's missing:** The older protocol (`-O`), and copies that one server sends straight to another (`-R`). [Limits](#limits) has more.

> [!WARNING]
> This program has had no outside audit. It writes over files of the same name without a question. When a copy breaks off, a file that was there has only the first part of the new one, and is empty if nothing arrived. If the connection to the server breaks, or a signal ends scp, a file there can keep the rest of the old one behind that part. An error says so.

## Examples

Send a file to the home folder of una, and fetch one.

```sh
scp notes.txt una@web.example.com:
scp una@web.example.com:'a day at sea.jpg' .
```

Fetch a folder as it is, with times and rights.

```sh
scp -rp web.example.com:photos .
```

Fetch all logs of a week, with a pattern that the server's side matches.

```sh
scp 'web.example.com:/var/log/app/2026-12-2[0-6].log' logs/
```

Copy a file from one server to another.

```sh
scp web.example.com:site.tar backup.example.com:sites/
```

## Usage

```
scp [-346ABCpqrsTv] [-c CIPHER] [-D COMMAND] [-F FILE] [-i FILE]
[-J HOST] [-l LIMIT] [-o OPTION] [-P PORT] [-S PROGRAM]
[-X NAME=VALUE] SOURCE... TARGET
```

scp copies files to and from other computers over SSH. It starts [ssh(1)](ssh.md), which reads its configuration, logs in, and asks for passwords and new host keys as it always does. The files go through the SFTP server of the other computer.

Each SOURCE, and TARGET, is one of these:

- A path on this computer. If it has a colon, put ./ in front, as in ./a:b.
- \[USER@]HOST:\[PATH]. An IPv6 address stands in \[ ].
- `scp://[USER@]HOST[:PORT][/PATH]`, in which % with two digits stands for a byte. A PATH that begins with a slash takes two of them.

A PATH on another computer begins in the user's home folder, unless it begins with a slash. \~ is that folder, and \~USER that of another user. In a SOURCE there, a \*, a ?, and \[ ] are a pattern. A \\ takes that meaning away. A pattern that no file fits stands for the file with exactly that name. Blanks need nothing more than the quotes of your own shell. Quote patterns too, so that your shell leaves them alone.

If TARGET is a folder, the copies go into it, with their own names. With several sources it has to be one. On another computer it is made if it is not there. A SOURCE that ends in /. stands for what is in the folder.

A copy writes over a file of the same name, and keeps the file's own rights then. With two sources of the same name, the last one stays.

## Options

- **`-r`**\
  Copy folders with all that is in them. Symbolic links are followed: a copy has the file, and not the link.

- **`-p`**\
  Keep times and rights. Without it, a new file gets the rights of the source, less those that umask takes, and you can always write to one that comes here.

- **`-q`**\
  Show no progress, and no messages of ssh.

- **`-l LIMIT`**\
  Copy no faster than LIMIT kilobits a second.

- **`-3`**\
  Copy between two other computers by way of this one. That is what scp does without it, too.

- **`-P PORT`**\
  The port of each server whose address has none.

- **`-i FILE`**\
  Log in with the private key in FILE.

- **`-J HOST`**\
  Go by way of HOST, or of several with commas between them.

- **`-o OPTION`**\
  An option of [ssh\_config(5)](ssh_config.5.md), such as `-oConnectTimeout=5`.

- **`-F FILE`**\
  Read FILE in place of the user's `ssh_config`.

- **`-c CIPHER`**\
  The cipher.

- **`-C`**\
  Compress what goes over the network.

- **`-B`**\
  Ask for no password and no passphrase, and fail where one is needed.

- **`-4`**, **`-6`**\
  Use IPv4 only, or IPv6 only.

- **`-A`**\
  Lend the server the agent of [ssh-agent(1)](ssh-agent.md).

- **`-v`**\
  Say more of what ssh does.

- **`-X NAME=VALUE`**\
  `buffer=SIZE` is how many bytes one request reads or writes, and `nrequests=NUMBER` is how many can be on their way: see `-B` and `-R` in [sftp(1)](sftp.md).

- **`-S PROGRAM`**\
  Run PROGRAM in place of ssh, with the same options.

- **`-D COMMAND`**\
  Talk to a server that COMMAND starts on this computer, such as [sftp-server(8)](sftp-server.md), whatever HOST says.

- **`-s`**, **`-T`**\
  These change nothing: `-s` asks for SFTP, which is all that scp speaks, and `-T` is about names from the older protocol.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Exit status

0 when all was copied. 1 when something was not, or for an unknown option or a wrong `-l`. 255 when a server could not be reached, the connection broke, or a file of this computer that has to go there does not exist, and for a wrong value of another option.

## Limits

This is missing. Each of these options ends scp with an error that says so.

- The older protocol of scp (`-O`, and also `-f` and `-t`, with which such a program starts scp on a server). A server has to have SFTP.
- `-R`, which has one server copy to the other without this computer.

A folder with more than about two million files is an error, so that a server without an end does not fill the memory.

It differs from the original here:

- A file that is copied onto itself, as in scp h:a h:a, stays as it is. The original leaves an empty file.
- A copy to a file of a server whose length cannot be set, such as the device `/dev/null`, is an error, unless the server tells the size of the copy for it. The original does not look.
- `-r` h:x/.. copies what is in that folder into TARGET. The original writes into the folder above TARGET.
- A server that names a file ../x, or with a slash in it, gets an error, and nothing is written.
- Several files of another computer go to a new folder there, as those of this computer do. The original does not make the folder then.
- Without `-p`, a folder that is there already keeps its rights, and a new one gets those of the source less umask, there as here. The original gives it the rights of the source in some cases, past umask, so that others could then get into a folder that was private.
- `-p` gives folders the exact rights too. The original leaves out those that umask takes, and changes no folder here that it can write to. A copy from one server to another keeps the times of folders only with `-p`.
- A folder that a pattern has to go through and that cannot be read is an error, and what other folders have is copied all the same. The original shows it, and goes on as if nothing was missing.
- `-r` h:\~una copies the home folder of una with the name una. The original takes the name that the folder has at the server.
- A pipe with a name is refused at once. The original waits until someone writes to it.
- Some errors have other words.

What [ssh(1)](ssh.md) lacks is missing here too.

## Related

[sftp(1)](sftp.md), [ssh(1)](ssh.md), [ssh\_config(5)](ssh_config.5.md), [cp(1)](cp.md), [sftp-server(8)](sftp-server.md), [sshd(8)](sshd.md)

The protocol is that of draft-ietf-secsh-filexfer-02.

[Manual page](../../userland/man/pages/man1/scp.1) · [All commands](README.md)
