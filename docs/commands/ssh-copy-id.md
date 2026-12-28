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
  Use the SFTP protocol, as [sftp(1)](sftp.md) does, for an account that cannot run commands. The server puts the new keys behind what the file has at that moment, so nothing gets lost when the disk is full, when the connection breaks off, or when several of them run at the same time.

- **`-t PATH`**\
  Add the keys to this file on the other computer. A PATH without / in front begins in the home folder of the account. Usual is `.ssh/authorized_keys`.

- **`-p PORT`**\
  The port of the server.

- **`-F FILE`**\
  The configuration that ssh reads in place of `~/.ssh/config`.

- **`-o OPTION`**\
  An option for ssh, as in [ssh\_config(5)](ssh_config.5.md). It can stand here more than once.

- **`-x`**\
  Show each ssh that runs, with its options.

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
  The folders where ssh is.

- **`TMPDIR`**\
  Where a folder goes for the time of a run, which is `/tmp` otherwise. It has the public keys of the agent. Nobody else can read it.

## Limits

`-x` shows the programs that run, where the original, which is a script, shows each step of its shell.

These differ from the original on purpose, because it can lose keys:

- With `-s`, the original reads the file, and writes all of it again. Keys can get lost when the disk is full, or when another program adds one at the same time. This one only adds lines, and looks afterward whether they are there.
- With `-s`, ssh-copy-id ends with an error when the file is there and cannot be read. The original writes a new one in its place when the account may write it, and the old keys are gone.
- A folder that was there keeps its rights with `-s`. The original gives it new ones.
- `-s` ends with an error, and adds nothing, when the line of a key, with its end, is longer than the 32768 bytes that a server has to take at once. In parts, it could be mixed with a line of another program.

It differs from the original here too:

- The original adds the line of a certificate that the agent has, and of one that `-i` KEY-cert.pub names. This one leaves out the first, and ends with an error for the second.
- When a key that `~/.ssh/config` names logs in, the original takes the key of `-i` for one that is there, and does not add it. This one asks the server about the key itself.
- The original looks at the version of the server first, for some that keep the keys elsewhere. This one does not. Use `-t` for these.
- Of several keys in one FILE.pub, the original tries the first private key for all. So it leaves out the others when the first one logs in.
- A host with RemoteCommand in [ssh\_config(5)](ssh_config.5.md), such as one that starts tmux, takes keys. The original ends with an error there, unless `-f` and `-s` are both given.
- A HOST that begins with `-` is refused, because ssh would take it for an option.

## Related

[ssh(1)](ssh.md), [ssh-agent(1)](ssh-agent.md), [ssh-keygen(1)](ssh-keygen.md), [sftp(1)](sftp.md), [sshd(8)](sshd.md)

[Manual page](../../userland/man/pages/man1/ssh-copy-id.1) · [All commands](README.md)
