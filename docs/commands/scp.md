<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/scp.1. Do not edit it by hand. -->

# scp

Copy files between computers.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [1 test case](../../userland/scp/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This program has had no outside audit. It writes over files of the same name without a question. When a copy breaks off, a file that was there never gets shorter: it has the first part of the new one, and the rest of the old one behind that. Without `-O`, an error says so. What another program adds to a longer file while a whole copy goes over it is lost with the old end.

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

Fetch a folder from a router that has no SFTP.

```sh
scp -O -r admin@router.example.com:/etc/config .
```

Have one server send a large file straight to another, with the keys of your agent.

```sh
scp -A -R web.example.com:site.tar una@backup.example.com:sites/
```

## Usage

```
scp [-346ABCOpqRrsTv] [-c CIPHER] [-D PROGRAM] [-F FILE] [-i FILE]
[-J HOST] [-l LIMIT] [-o OPTION] [-P PORT] [-S PROGRAM]
[-X NAME=VALUE] SOURCE... TARGET
```

scp copies files to and from other computers over SSH. It starts [ssh(1)](ssh.md), which reads its configuration, logs in, and asks for passwords and new host keys as it always does. The files go through the SFTP server of the other computer. For one that has none, there is the older protocol of `-O`.

Each SOURCE, and TARGET, is one of these:

- A path on this computer. If it has a colon, put ./ in front, as in ./a:b.
- \[USER@]HOST:\[PATH]. An IPv6 address stands in \[ ].
- `scp://[USER@]HOST[:PORT][/PATH]`, in which % with two digits stands for a byte. A PATH that begins with a slash takes two of them.

A PATH on another computer begins in the user's home folder, unless it begins with a slash. \~ is that folder, and \~USER that of another user. In a SOURCE there, a \*, a ?, and \[ ] are a pattern. A \\ takes that meaning away. A pattern that no file fits stands for the file with exactly that name. Blanks need nothing more than the quotes of your own shell. Quote patterns too, so that your shell leaves them alone.

If TARGET is a folder, the copies go into it, with their own names. With several sources it has to be one. On another computer it is made if it is not there, but not with `-O`. A SOURCE that ends in /. stands for what is in the folder.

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
  Copy between two other computers by way of this one. That is what scp does without it, too. The last one of `-3` and `-R` counts.

- **`-R`**\
  Have the server of a SOURCE run scp to copy it to TARGET, when both are on other computers. The files do not come here, and `-l` does not count. The server has to know TARGET by that name, with port 22 or what its own `ssh_config` says, and has to log in there without a question: with a key of its own, or with your agent, which `-A` lends it. The shell there reads both paths, as with `-O`. `-P` is the port of the SOURCE. Braces in a SOURCE that stand for a path in the home folder and for one elsewhere are an error: name each path alone, or quote the braces for that shell too. With `-O` as well, the server uses the older protocol with TARGET. The shells of both servers then read TARGET, so a blank there needs quotes for each of them. One whose scp is too old to know `-O` does so without it, and fails with it.

- **`-O`**\
  Use the older protocol, in which scp runs on the other computer too. Where that is OpenSSH's, a SOURCE that ends in /.. fails, and one that ends in /. can come from there but not go there. It is for servers without SFTP, such as some routers and older systems. The shell of the server reads each PATH there: blanks and other special letters need quotes for that shell too, as in h:'"a day.jpg"', and a pattern is one of its own. One that no file fits stands for the file with that name, as in most shells. `-D` and `-X` do not count.

- **`-s`**\
  Use SFTP, as scp does without it. The last one of `-O` and `-s` counts.

- **`-T`**\
  With `-O`, take files of any name from a server. Without it, a name has to be one that PATH stands for. A server could write over other files of yours with this, so use it only for one that you trust, and where scp says that a name does not match though it should, as with a variable in PATH.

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

- **`-D PROGRAM`**\
  Talk to PROGRAM on this computer, such as [sftp-server(8)](sftp-server.md), whatever HOST says. It is the path of a program without arguments, and can have spaces in it. `-D` of [sftp(1)](sftp.md) takes arguments too.

- **`-f`**, **`-t`**, **`-d`**\
  scp starts scp with these at the other end of a copy with `-O`: to send files, to receive them, and to take only a folder as TARGET. They are not for people.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Exit status

0 when all was copied. 1 when something was not, or for an unknown option or a wrong `-l`. 255 when a server could not be reached, the connection broke, or a file of this computer that has to go there does not exist, and for a wrong value of another option. With `-O`, it is 1 in all of these cases but the last. With `-R` and without `-O` it is, too, but for a file of this computer that does not exist, which is 255.

## Limits

A folder with more than about two million files is an error, so that a server without an end does not fill the memory.

These differ from the original on purpose, because it can lose a file or a part of one:

- A file that is copied onto itself, as in scp h:a h:a, stays as it is, with what another program adds to its end in the meantime. The original leaves an empty file. With `-O`, what comes in the moment before the copy begins to arrive is lost.
- When a copy from one server to another breaks off, a file that was there keeps its length. The original empties it before it begins.
- A file that ends before the size that it had at the start is an error, and what arrived stays. The original ends with 0. The files of `/sys` always have less in them than their size says, and are no error.

It differs from the original here too:

- A copy that goes over a longer file, where the server cannot set the length of that file, is an error. The original does not look.
- `-r` h:x/.. copies what is in that folder into TARGET. The original writes into the folder above TARGET.
- A server that names a file ../x, or with a slash in it, gets an error, and nothing is written.
- Several files of another computer go to a new folder there, as those of this computer do. The original does not make the folder then. With `-O`, neither does.
- Without `-p`, a folder that is there already keeps its rights, and a new one gets those of the source less umask, there as here. The original gives it the rights of the source in some cases, past umask, so that others could then get into a folder that was private.
- `-p` gives folders the exact rights too. The original leaves out those that umask takes, and changes no folder here that it can write to. A copy from one server to another keeps the times of folders only with `-p`.
- A folder that a pattern has to go through and that cannot be read is an error, and what other folders have is copied all the same. The original shows it, and goes on as if nothing was missing.
- `-r` h:\~una copies the home folder of una with the name una. The original takes the name that the folder has at the server.
- A pipe with a name is refused at once. The original waits until someone writes to it.
- With `-O`, the name of a folder has to be one that was asked for too, and \* stands for no hidden file. The original takes a folder of any name from a server, and with \* a hidden file. Quotes in a PATH count, where the original says that no name matches. After \~USER, a server can name any folder, so a copy of a home folder needs a TARGET that does not exist yet, or `-T`.
- With `-O`, a copy that is not whole never makes a file shorter. The original cuts it when the other side says that it could not read the rest. Two files for a TARGET that is no folder are an error, and the original keeps the last one. A folder that ends too early is an error at both ends.
- `-p` never keeps the rights with which a program runs as its owner or group. The original keeps them with `-O`.
- `-r` with `-O` copies what is in a folder for a SOURCE that ends in /., or that is ., as it does without `-O`. The original says that the name is unexpected.
- `-R` puts ./ before a SOURCE that begins in the home folder. The original does not, so the scp of the server takes one that begins with a `-` for an option, and a file 2026:a for the file a of a computer 2026. `-R` uses `-P` for the SOURCE, and hands `-O` on. The original leaves both out, so with `-O` only one shell reads its TARGET.
- Some errors have other words.

What [ssh(1)](ssh.md) lacks is missing here too.

## Related

[sftp(1)](sftp.md), [ssh(1)](ssh.md), [ssh\_config(5)](ssh_config.5.md), [cp(1)](cp.md), [sftp-server(8)](sftp-server.md), [sshd(8)](sshd.md)

The protocol is that of draft-ietf-secsh-filexfer-02. The older one is known from what Debian's scp says to a program that writes it down.

[Manual page](../../userland/man/pages/man1/scp.1) · [All commands](README.md)
