<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ssh-add.1. Do not edit it by hand. -->

# ssh-add

Give private keys to the agent, and list or remove those that it has.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [2 test cases](../../userland/ssh-add/suite).

> [!NOTE]
> **What's missing:** Security keys, smart cards, and limits of the hosts that a key can be used for (`-h`). [Limits](#limits) has more.

> [!WARNING]
> This program has had no outside audit. Do not rely on it to protect secrets.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Keys with a passphrase](#keys-with-a-passphrase) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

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
ssh-add [-cCkqv] [-t LIFE] [FILE...]
ssh-add -d [-Ckqv] [FILE...]
ssh-add -D | -x | -X | -L | -l [-E HASH]
ssh-add -T PUBLIC-KEY...
```

ssh-add gives your private keys to [ssh-agent(1)](ssh-agent.md), which then signs with them for [ssh(1)](ssh.md). It asks for the passphrase of a key once. The next file is tried with the same passphrase first.

Without a FILE, it takes `~/.ssh/id_rsa`, `~/.ssh/id_ecdsa`, and `~/.ssh/id_ed25519`, as far as they are there. The FILE `-` stands for the standard input. A FILE has to be yours alone: when others can read it, it is not used. When there is a certificate for a key, in the file with the same name and `-cert.pub` at its end, the agent gets it too.

`SSH_AUTH_SOCK` names the socket of the agent. ssh-add gives keys and passwords only to an agent that is yours or root's: someone else could have taken the path of one that ended.

## Options

- **`-c`**\
  Let the agent ask you before each use of the keys. The program of `SSH_ASKPASS` asks, and the agent needs that variable and DISPLAY when it starts: see [ssh-agent(1)](ssh-agent.md).

- **`-t LIFE`**\
  Let the agent forget the keys after this time: a number of seconds, or numbers with s, m, h, d, or w after them, as in 1h30m. With 0, the time of `-t` of ssh-agent counts, as without this option.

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

## Limits

This is missing. Each of these options ends ssh-add with an error that says so.

- Limits of where a key can be used (`-h` and `-H`).
- Keys in hardware: security keys (`-K` and `-S`), and tokens and smart cards (`-s` and `-e`).

It differs from the original here:

- `-C` with a key adds its certificate alone and ends with 0. The original adds it, says that it failed, and ends with 1.
- An agent of another user gets no key and no password, also from root. The original gives it both.
- `-x` and `-X` do nothing when the question for the password gets no answer. The original sends an empty password.
- When a FILE is not a key, ssh-add says what is wrong with it.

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

## Related

[ssh(1)](ssh.md), [ssh-agent(1)](ssh-agent.md), [ssh-keygen(1)](ssh-keygen.md)

[Manual page](../../userland/man/pages/man1/ssh-add.1) · [All commands](README.md)
