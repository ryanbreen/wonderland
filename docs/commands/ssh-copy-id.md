<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ssh-copy-id.1. Do not edit it by hand. -->

# ssh-copy-id

Let your keys log in to an account on another computer.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [1 test case](../../userland/ssh-copy-id/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Environment](#environment) · [Limits](#limits) · [Related](#related)

## Examples

Make a key, and let it log in.

```sh
ssh-keygen -C una@laptop
ssh-copy-id una@web.example.com
```

Look first at what one certain key would add, on a server with another port.

```sh
ssh-copy-id -n -i ~/.ssh/backup -p 2222 una@web.example.com
```

## Usage

```
ssh-copy-id [-fnsx] [-i [FILE]] [-t PATH] [-p PORT] [-F FILE] [-o OPTION]
            [USER@]HOST
```

ssh-copy-id adds your public keys to `~/.ssh/authorized_keys` of an account on another computer. After that, [ssh(1)](ssh.md) logs in there with the keys, and does not ask for the password of the account. ssh-copy-id itself runs ssh, which asks for that password now, unless it can log in already.

It first tries to log in with each key, and adds only those that the server does not take yet. Whether another key logs in, such as one that `~/.ssh/config` names, does not count. Then it makes the folder and the file when they are missing, for the owner alone, and adds one line for each key. Nothing that is there gets lost: a last line without an end gets one, and folders and files keep their rights.

Without `-i`, it takes all keys that [ssh-agent(1)](ssh-agent.md) has, but none of its certificates. When there is no agent, or it has no key, ssh-copy-id takes the newest file in `~/.ssh` whose name begins with id and ends with `.pub`. A certificate does not count there either, because a server takes one through its authority.

## Options

- **`-i FILE`**\
  Take the key in FILE.pub, or in FILE when its name ends with `.pub`. The private key has to be beside it, because ssh-copy-id tries it. FILE.pub can have several keys: the first one is tried, and the others are added without a test. When `-i` is the last word before HOST, or another option follows it, the newest file in `~/.ssh` counts, as above.

- **`-f`**\
  Add the keys without a test, also when they are there already, and without looking for the private key.

- **`-n`**\
  Only show which keys would be added.

- **`-s`**\
  Read and write the file with [sftp(1)](sftp.md), for an account that cannot run commands. The new keys go behind what is there, so nothing gets lost when the disk is full or the connection breaks off. A folder with `.lock` behind the name of the file keeps a second ssh-copy-id `-s` out for that time, which waits up to 20 seconds.

- **`-t PATH`**\
  Add the keys to this file on the other computer. A PATH without / in front begins in the home folder of the account. Usual is `.ssh/authorized_keys`.

- **`-p PORT`**\
  The port of the server.

- **`-F FILE`**\
  The configuration that ssh reads in place of `~/.ssh/config`.

- **`-o OPTION`**\
  An option for ssh, as in [ssh\_config(5)](ssh_config.5.md). It can stand here more than once.

- **`-x`**\
  Show each ssh and sftp that runs, with its options.

- **`-h`**, **`-?`**\
  Show how it is used, and end with status 1.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Exit status

0 when the server has the keys, and 1 otherwise.

## Environment

- **`SSH_AUTH_SOCK`**\
  The socket of the agent.

- **`PATH`**\
  The folders where ssh and sftp are.

- **`TMPDIR`**\
  Where a folder goes for the time of a run, which is `/tmp` otherwise. It has public keys, and with `-s` what the other file has. Nobody else can read it.

## Limits

`-x` shows the programs that run, where the original, which is a script, shows each step of its shell.

When ssh-copy-id `-s` is killed, or the connection breaks off, the folder `.ssh/authorized_keys.lock` can stay on the other computer. The next `-s` then ends with an error that names it, and you have to remove it. Only `-s` looks at that folder. When another program changes the file at the same moment, `-s` ends with an error, and the end of the file can have a part of a line. When two runs of `-s` name the same file by different paths at the same moment, or one runs beside a run without `-s`, a new key can get lost, and both say that they added theirs.

`-s` makes a file that is not there yet with the ln of [sftp(1)](sftp.md), which never replaces one. A server without hard links takes no first key this way, and ssh-copy-id ends with an error.

It differs from the original here:

- The original adds the line of a certificate that the agent has, and of one that `-i` KEY-cert.pub names. This one leaves out the first, and ends with an error for the second.
- When a key that `~/.ssh/config` names logs in, the original takes the key of `-i` for one that is there, and does not add it. This one asks the server about the key itself.
- The original looks at the version of the server first, for some that keep the keys elsewhere. This one does not. Use `-t` for these.
- Of several keys in one FILE.pub, the original tries the first private key for all. So it leaves out the others when the first one logs in.
- With `-s`, ssh-copy-id ends with an error when the file is there and cannot be read. The original writes a new one in its place when the account may write it, and the old keys are gone. The original also writes the whole file again, and can lose keys when the disk is full, or when two of them run at the same time. It also gives a folder that was there new rights, which this one leaves alone.
- `-s` takes no path with one of the characters \*?\[]\\", which sftp reads as patterns and quotes.
- `-s` shares one connection between ssh and sftp, and so needs both from the same project.
- A HOST that begins with `-` is refused, because ssh would take it for an option.

## Related

[ssh(1)](ssh.md), [ssh-agent(1)](ssh-agent.md), [ssh-keygen(1)](ssh-keygen.md), [sftp(1)](sftp.md), [sshd(8)](sshd.md)

[Manual page](../../userland/man/pages/man1/ssh-copy-id.1) · [All commands](README.md)
