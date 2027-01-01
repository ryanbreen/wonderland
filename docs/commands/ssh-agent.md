<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ssh-agent.1. Do not edit it by hand. -->

# ssh-agent

Keep private keys in memory, and sign with them for ssh.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [6 test cases](../../userland/ssh-agent/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This program has had no outside audit. Do not rely on it to protect secrets.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Signals](#signals) · [Environment](#environment) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Start an agent in this shell, give it the usual keys for one hour, and end it.

```
eval "$(ssh-agent)"
ssh-add -t 1h
ssh web.example.com
ssh-agent -k
```

Have an agent for one script alone.

```sh
ssh-agent sh -c 'ssh-add ~/.ssh/backup && ./backup-all'
```

## Usage

```
ssh-agent [-c | -s] [-Dd] [-a PATH] [-E HASH] [-t LIFE]
ssh-agent [-a PATH] [-E HASH] [-t LIFE] COMMAND [ARGUMENT...]
ssh-agent [-c | -s] -k
```

ssh-agent keeps your private keys unlocked in its memory, so that you type a passphrase once and not for each login. [ssh-add(1)](ssh-add.md) gives it the keys. [ssh(1)](ssh.md) asks it for signatures, and never gets a key itself. No request returns a private key.

Programs find the agent by the variable `SSH_AUTH_SOCK`, which names its socket. There are two ways to set it.

With a COMMAND, the agent runs that command with the variable, and ends when the command does. The status is that of the command. This suits a session or a script.

Without one, the agent goes to the background and prints lines for your shell to run:

```
eval "$(ssh-agent)"
```

It then stays until `-k` or a signal ends it.

### Who can use the keys

The socket is in a folder that only you can enter, and only you can connect to it. The agent also asks the system who is at the other end, and answers only you and root. Someone who is root on this computer can use your keys, and so can someone who is root on a server to which you forward the agent with `ssh -A`. `-c` of ssh-add makes the agent ask you before each use, and `-t` of either program limits how long it has a key.

The keys are never in a file. The agent writes no core dump, and does not let another process of yours read its memory, on Linux and Breenix. What it says with `-d` has fingerprints and comments, but no keys.

## Options

- **`-a PATH`**\
  Listen at PATH. `SSH_AUTH_SOCK` gets the whole path, so that programs in other folders find the socket too. Without this, the socket is in a new folder in TMPDIR, or in `/tmp`.

- **`-c`**\
  Print lines for csh. This is usual when SHELL ends in csh.

- **`-s`**\
  Print lines for sh. This is usual otherwise.

- **`-D`**\
  Stay in the foreground, for a program that starts and watches the agent.

- **`-d`**\
  The same, and say on standard error what is done.

- **`-E HASH`**\
  The hash of the fingerprints that the agent shows, in the question of a key with `-c` and with `-d`: sha256, which is usual, or md5.

- **`-k`**\
  End the agent whose process ID is in `SSH_AGENT_PID`, and print the lines that unset the two variables.

- **`-t LIFE`**\
  Forget each key after this time, if ssh-add gives no other one with `-t`, or gives 0. LIFE is a number of seconds, or numbers with s, m, h, d, or w after them, as in 1h30m. 0 is no limit.

- **`-O no-restrict-websafe`**\
  Let security keys sign everything. Without this, a security key whose application does not begin with ssh: signs only what is for SSH, so that nobody can use the agent to log in to a website as you.

- **`-O websafe-allow=LIST`**\
  The applications for which that does not matter, in place of ssh:\*, with commas between them.

- **`-O allow-remote-pkcs11`**\
  Let programs on other computers, which reach the agent by its forwarding, give it a smart card, or a security key by a path. Without this, only those of this computer can.

- **`-P LIST`**\
  The paths of security keys that `ssh-add -S` can give, and those of readers for `ssh-add -s`,`with`commas`between`them.`*`and`?`stand`for`any`text`and`any`one`character.`Without`this,`they`are`those`in`/usr/lib`and`/usr/local/lib, and so none, because devices are in `/dev`. The security key that is plugged in, and a reader with a name, need no path. On macOS a security key has a number in place of a path, which [ssh-keygen(1)](ssh-keygen.md) tells about under `-w`. Without this option each number is allowed. A LIST of your own has to name them too: 0x100000b01 is that one, in small letters and without zeros in front, and 0x\* is any.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

`-D` and `-d` without `-a` take the socket that the program that started them hands over by `LISTEN_FDS` and `LISTEN_PID`, if there is one.

## Signals

SIGTERM, SIGINT, and SIGHUP end the agent, and take the socket away. SIGUSR1 removes all keys from it.

## Environment

- **`SSH_AUTH_SOCK`**, **`SSH_AGENT_PID`**\
  The socket and the process ID of the agent. The agent sets them for COMMAND.

- **`SSH_ASKPASS`**, **`SSH_ASKPASS_REQUIRE`**\
  The program that asks you before a key with `-c` is used, which is `/usr/bin/ssh-askpass` otherwise. It gets the question as its argument. Its status 0 is a yes, unless it prints something else than yes. The answer is no without a program, when neither DISPLAY nor `WAYLAND_DISPLAY` has a value, and with never in `SSH_ASKPASS_REQUIRE`. With force there, the program asks without a display too.

- **`TMPDIR`**\
  The folder for the folder of the socket.

- **`SHELL`**\
  Whether the lines are for csh.

## Exit status

0 when all went well, that of COMMAND, 1 after an error, 2 when a signal ended the agent, and 255 for an option that is not supported.

## Limits

These differ from the original on purpose:

- The agent refuses a key that comes with a limit that it does not know, or with an empty list of hosts, so that no limit is lost.
- A security key or a smart card is a device, a reader, or a socket, and never a library, which would run in the agent and see its keys.
- The agent refuses a key when a list of all its keys would be longer than 256 KiB with it, which is room for hundreds of keys. That is the longest message that ssh and ssh-add read, theirs and these. The original has no limit, and with one key too many none of its keys can be used or listed.

It differs from the original here too:

- While the question of `-c` is open, and in the wait after a wrong password, the agent answers others, forgets keys whose time is over, and ends at a signal, which takes the question off the screen. A key that is gone when you say yes signs nothing. The original does nothing else until then.
- A comment of a key cannot add lines to the question of `-c`.
- The time that this computer sleeps counts for `-t`.
- A relative PATH gets the current folder before it in `SSH_AUTH_SOCK`, unless that is too long for a socket: 107 bytes on Linux and Breenix, and 103 elsewhere. Such a PATH works only in the folder where the agent started, as each relative one does in the original.
- A PATH with special characters has quotes in the lines for the shell. The original prints it as it is, and the shell runs what is in it.
- The agent removes the socket at its end only if it is still its own.
- The agent ends at most 2 seconds after COMMAND, and not 10.
- On macOS and FreeBSD, root and a debugger of yours can read the memory of the agent. It writes no core dump there either.

## Related

[ssh(1)](ssh.md), [ssh-add(1)](ssh-add.md), [ssh-keygen(1)](ssh-keygen.md), [sshd(8)](sshd.md)

The protocol is that of RFC 9987.

[Manual page](../../userland/man/pages/man1/ssh-agent.1) · [All commands](README.md)
