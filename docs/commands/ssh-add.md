<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ssh-add.1. Do not edit it by hand. -->

# ssh-add

Give private keys to the agent, and list or remove those that it has.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [2 test cases](../../userland/ssh-add/suite).

> [!NOTE]
> **What's missing:** Security keys work on Linux and Breenix only, and readers for smart cards not on Breenix. [Limits](#limits) has more.

> [!WARNING]
> This program has had no outside audit. Do not rely on it to protect secrets.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys with a passphrase](#keys-with-a-passphrase) · [Exit status](#exit-status) · [Environment](#environment) · [Limits](#limits) · [Related](#related)

## Examples

Give the agent your usual keys, and see what it has.

```sh
ssh-add
ssh-add -l
```

Give it one key for the work of today.

```sh
ssh-add -t 8h ~/.ssh/work
```

Remove the certificate of a key, and keep the key.

```sh
ssh-add -d -C ~/.ssh/work
```

Lock the agent while you are away.

```sh
ssh-add -x
```

## Usage

```
ssh-add [-cCkqv] [-t LIFE] [-h HOST] [-H KNOWN] [-S PATH] [FILE...]
ssh-add -K [-cqv] [-t LIFE] [-h HOST] [-H KNOWN] [-S PATH]
ssh-add -s READER [-cqv] [-t LIFE] [-h HOST] [-H KNOWN] [CERTIFICATE...]
ssh-add -e READER
ssh-add -d [-Ckqv] [FILE...]
ssh-add -D | -x | -X | -L | -l [-E HASH]
ssh-add -T PUBLIC-KEY...
```

ssh-add gives your private keys to [ssh-agent(1)](ssh-agent.md), which then signs with them for [ssh(1)](ssh.md). It asks for the passphrase of a key once. The next file is tried with the same passphrase first.

Without a FILE, it takes `~/.ssh/id_rsa`, `~/.ssh/id_ecdsa`, `~/.ssh/id_ecdsa_sk`, `~/.ssh/id_ed25519`, and `~/.ssh/id_ed25519_sk`, as far as they are there. The FILE `-` stands for the standard input. A FILE has to be yours alone: when others can read it, it is not used. When there is a certificate for a key, in the file with the same name and `-cert.pub` at its end, the agent gets it too.

`SSH_AUTH_SOCK` names the socket of the agent. ssh-add gives keys and passwords only to an agent that is yours or root's: someone else could have taken the path of one that ended.

## Options

- **`-c`**\
  Let the agent ask you before each use of the keys. The program of `SSH_ASKPASS` asks, and the agent needs that variable and DISPLAY when it starts: see [ssh-agent(1)](ssh-agent.md).

- **`-t LIFE`**\
  Let the agent forget the keys after this time: a number of seconds, or numbers with s, m, h, d, or w after them, as in 1h30m. With 0, the time of `-t` of ssh-agent counts, as without this option.

- **`-h [HOST>][USER@]HOST`**\
  Let the agent use the keys only to log in to HOST, and as USER if there is one. With HOST> in front, the keys are good for the step from the first host to the second one, for an ssh that runs there with the forwarded agent (`-A`). Without it, the step begins at this computer. For several steps, give the option several times.

  `ssh-add -h gate -h 'gate>una@web'` lets you log in to gate, and from there to web as una, and nowhere else. The agent knows a host by its key, and looks for that in the known hosts now, so HOST has to be there. All programs on the way have to tell the agent where they are. Those of OpenSSH do since version 8.9, and those of Wonderland do.

- **`-H KNOWN`**\
  A file of known hosts for `-h`. It can be given several times. Without it, the files are the usual ones of [ssh(1)](ssh.md).

- **`-K`**\
  Take the keys that a security key keeps, which [ssh-keygen(1)](ssh-keygen.md) makes with `-O` resident, in place of FILEs. It asks for the PIN.

- **`-S PATH`**\
  The security key for the keys: the path of a device, or the socket of a program that acts as one. Without it, `SSH_SK_PROVIDER` names one, or else it is the one that is plugged in. The agent takes only a path that its option `-P` allows.

- **`-s READER`**\
  Give the agent the keys of a smart card for identities (PIV), and the CERTIFICATEs in the files for them. READER is internal for the card that is in a reader, the beginning of the name of a reader, or the socket of a program that acts as one, which the option `-P` of the agent has to allow. ssh-add asks for the PIN, and the agent keeps that as long as the keys. With an empty answer, the agent asks each time. Do that for a card that has no number: nobody can tell it from another one, so the agent does not send it a PIN that it keeps. With `-C`, it takes the CERTIFICATEs alone.

- **`-e READER`**\
  Remove the keys of that card.

- **`-C`**\
  Only the certificates of the FILEs, for adding and for removing.

- **`-k`**\
  Only the keys of the FILEs, and not their certificates.

- **`-d`**\
  Remove the keys of the FILEs from the agent. The public key is enough: FILE.pub, or a FILE that is one, or that is a certificate. The FILE `-` reads those from the standard input, one on each line. With `-C` or `-k`, the status is 1 for a FILE that has nothing of that sort.

- **`-D`**\
  Remove all keys.

- **`-l`**\
  List the fingerprints of the keys. The status is 1 when there is none.

- **`-L`**\
  List the public keys, as lines for `authorized_keys`.

- **`-E HASH`**\
  The hash of the fingerprints: sha256, which is usual, or md5.

- **`-T`**\
  Test whether the agent can sign with the private key of each PUBLIC-KEY. The status is 0 when it can.

- **`-x`**\
  Lock the agent with a password, which ssh-add asks for twice. Until `-X`, it shows no keys and signs nothing.

- **`-X`**\
  Unlock it.

- **`-q`**\
  Say nothing when all goes well.

- **`-v`**\
  Say more about what is done. Up to three of them say more.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Keys with a passphrase

A locked key in OpenSSH's own form needs one more program, bcrypt-pbkdf, from `https://github.com/ryanbreen/bcrypt-pbkdf`. ssh-add looks for it in the folders of PATH, as [ssh(1)](ssh.md) does. When there is none, it says so and goes on with the next FILE.

## Exit status

0 when all went well, 1 when something could not be done, 2 when there is no agent or it is another user's, and 255 for an option that is not supported.

## Environment

- **`SSH_AUTH_SOCK`**\
  The socket of the agent.

- **`SSH_ASKPASS`**, **`SSH_ASKPASS_REQUIRE`**\
  A program that asks for passphrases, which is `/usr/bin/ssh-askpass` otherwise, and when it does: never, prefer, or force. Without the second one, it asks when there is no terminal and DISPLAY or `WAYLAND_DISPLAY` has a value.

- **`PATH`**\
  The folders where ssh-add looks for bcrypt-pbkdf.

## Limits

A security key works on Linux and Breenix only, and a reader for smart cards not on Breenix.

It differs from the original here:

- `-s` and `-e` take a reader, and no library, which would run in the agent and see its keys.
- `-C` with a key adds its certificate alone and ends with 0. The original adds it, says that it failed, and ends with 1.
- An agent of another user gets no key and no password, also from root. The original gives it both.
- A key of a host that a line with `@revoked` takes back does not count for `-h`.
- `-K` ends with 0 when the security key keeps no key for SSH, and says so.
- `-x` and `-X` do nothing when the question for the password gets no answer. The original sends an empty password.
- When a FILE is not a key, ssh-add says what is wrong with it.

## Related

[ssh(1)](ssh.md), [ssh-agent(1)](ssh-agent.md), [ssh-keygen(1)](ssh-keygen.md)

[Manual page](../../userland/man/pages/man1/ssh-add.1) · [All commands](README.md)
