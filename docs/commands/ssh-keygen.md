<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ssh-keygen.1. Do not edit it by hand. -->

# ssh-keygen

Make, show, change, and convert keys for SSH.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [30 test cases](../../userland/ssh-keygen/suite).

> [!NOTE]
> **What's missing:** Making certificates, lists of revoked keys, signatures of files, and security keys. A passphrase in OpenSSH's own format needs [bcrypt-pbkdf](https://github.com/ryanbreen/bcrypt-pbkdf) here too. [Limits](#limits) has more.

> [!WARNING]
> This program has had no outside audit. Do not rely on it to protect secrets.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys with a passphrase](#keys-with-a-passphrase) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

Make a key, with a passphrase, and show the line for the server.

```sh
ssh-keygen -C una@laptop
cat ~/.ssh/id_ed25519.pub
```

Make a key for a program that logs in by itself, without a question.

```sh
ssh-keygen -q -N '' -C backup -f ~/.ssh/backup
```

Show the fingerprint of a server's key, on the server, to compare it with what ssh asks about.

```sh
ssh-keygen -l -v -f /etc/ssh/ssh_host_ed25519_key.pub
```

Forget a server that was set up again.

```sh
ssh-keygen -R web.example.com
ssh-keygen -R '[web.example.com]:2222'
```

Give a key a new passphrase.

```sh
ssh-keygen -p -f ~/.ssh/id_ed25519
```

## Usage

```
ssh-keygen [-q] [-t KIND] [-b BITS] [-C COMMENT] [-f FILE] [-N PASSPHRASE] [-m FORM]
           [-a ROUNDS] [-Z CIPHER]
ssh-keygen -A [-f FOLDER]
ssh-keygen -p [-f FILE] [-P OLD] [-N NEW] [-m FORM] [-a ROUNDS] [-Z CIPHER]
ssh-keygen -c [-f FILE] [-P PASSPHRASE] [-C COMMENT] [-a ROUNDS] [-Z CIPHER]
ssh-keygen -y | -B | -l [-v] [-E HASH] [-f FILE]
ssh-keygen -e | -i [-m FORM] [-f FILE]
ssh-keygen -F HOST [-l] [-f FILE]
ssh-keygen -R HOST [-f FILE]
ssh-keygen -H [-f FILE]
ssh-keygen -r HOST [-g] [-O hashalg=HASH] [-f FILE]
```

A key for [ssh(1)](ssh.md) is a pair of files. The private key, such as `~/.ssh/id_ed25519`, stays with you. The public one has the same name with `.pub` at its end, and you add its line to `~/.ssh/authorized_keys` on each server that you want to log in to.

Without another task, ssh-keygen makes a pair. It asks where to, and for a passphrase, which locks the private key: whoever gets the file then still needs the passphrase. [ssh-agent(1)](ssh-agent.md) keeps you from typing it each time. An empty passphrase leaves the file unlocked. When a question gets no answer, because you cancel it, because the program of `SSH_ASKPASS` fails, or because the standard input cannot be read, nothing is saved. Only a new key can do without one: it gets no passphrase when the standard input ends before the first answer.

The private key gets the mode 0600, and the folder `~/.ssh` the mode 0700. When the file is there already, ssh-keygen asks before it writes over it, also with `-q`. A file that another program puts there after that look stays, and ssh-keygen ends with an error.

The other options look at a key that is there, change it, or look after files of known hosts.

## Options

### New keys

- **`-t KIND`**\
  ed25519, which is usual, ecdsa, or rsa. rsa-sha2-256 and rsa-sha2-512 are the same as rsa.

- **`-b BITS`**\
  The size. For ecdsa it chooses the curve: 256, which is usual, 384, or 521. For rsa it is from 1024 to 8192, and 3072 is usual. A key of ed25519 has only one size.

- **`-C COMMENT`**\
  What stands beside the key in both files. It is USER@HOST otherwise.

- **`-f FILE`**\
  The file of the private key. The public one goes to FILE.pub.

- **`-N PASSPHRASE`**\
  The new passphrase, in place of the question. ssh-keygen hides it from those who list the processes at once, but your shell may keep it in its history.

- **`-A`**\
  Make each key of a host that is missing in `/etc/ssh`: `ssh_host_rsa_key`, `ssh_host_ecdsa_key`, and `ssh_host_ed25519_key`. They have no passphrase. With `-f`, they go into etc/ssh of that folder. A key that another program makes in the meantime stays, so that several runs at once are safe.

- **`-m FORM`**\
  The form of the file: RFC4716, which stands for OpenSSH's own form here, PKCS8, or PEM. A key of ed25519 always gets OpenSSH's form.

- **`-a ROUNDS`**\
  How much work it is to try one passphrase. 24 is usual, and 10000 the most. It counts only for OpenSSH's form.

- **`-Z CIPHER`**\
  What locks the file: aes256-ctr, which is usual, aes192-ctr, aes128-ctr, aes256-cbc, aes192-cbc, aes128-cbc, 3des-cbc, `aes256-gcm@openssh.com`, `aes128-gcm@openssh.com`, or `chacha20-poly1305@openssh.com`. It counts only for OpenSSH's form.

- **`-q`**\
  Say nothing.

### Keys that are there

These take the file of `-f`, or ask for one.

- **`-p`**\
  Change the passphrase. It writes the file again, and so can change its form with `-m`, its rounds with `-a`, and its cipher with `-Z` too.

- **`-c`**\
  Change the comment, in both files. The private one is written again in OpenSSH's form, with the rounds of `-a` and the cipher of `-Z` if it has a passphrase.

- **`-P PASSPHRASE`**\
  The passphrase that the key has, in place of the question.

- **`-y`**\
  Print the public key of a private one, in one line.

- **`-l`**\
  Print the fingerprint of a key, with its size, its comment, and its kind. FILE can be a private key, a public key, a certificate, or a file with several lines, such as `authorized_keys`. With `-v`, a picture of the fingerprint follows, which is easier to compare by eye.

- **`-E HASH`**\
  The hash of the fingerprint: sha256, which is usual, or md5.

- **`-B`**\
  Print a fingerprint made of words that can be spoken.

- **`-e`**\
  Print the public key of FILE in the form of `-m`: RFC4716, which is usual, PKCS8, or PEM.

- **`-i`**\
  Read a public key in that form, and print the line for `authorized_keys`.

- **`-r HOST`**\
  Print the records of the key for DNS, by which ssh can know HOST (SSHFP). Without `-f`, these are those of the keys in `/etc/ssh`.

- **`-g`**\
  Print them in the general form, for a server that does not know SSHFP.

- **`-O hashalg=HASH`**\
  Print only the record with this hash: sha1 or sha256.

### Known hosts

These take `~/.ssh/known_hosts`, or the file of `-f`.

- **`-F HOST`**\
  Print the lines of HOST, also those with a hashed name. With `-l`, print the fingerprints. With `-H`, print the names as hashes. The status is 1 when there is none. A host on another port than 22 is written as \[HOST]:PORT.

- **`-R HOST`**\
  Remove the lines of HOST, such as after the server got a new key. The old file stays as `known_hosts.old`.

- **`-H`**\
  Put a hash in place of each name, so that someone who gets the file does not learn where you log in. The old file stays as `known_hosts.old`, and still has the names: remove it. Names with wildcards stay as they are.

`-R` and `-H` leave the file as it is when it has a line that they do not understand.

### All

- **`-v`**\
  Say more about what is done. Up to three of them say more.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Keys with a passphrase

OpenSSH's own form needs one more program for a passphrase: bcrypt-pbkdf, from `https://github.com/ryanbreen/bcrypt-pbkdf`. It makes the secret that locks the key out of the passphrase. ssh-keygen looks for it in the folders of PATH, as [ssh(1)](ssh.md) does. Without it, ssh-keygen says so and ends with an error, and never writes the key without its lock. A key of ecdsa or rsa can have the form of PKCS8 instead, which needs no other program.

## Exit status

0 when all went well. 1 when it could not be done, `-F` found nothing, or an option does not exist. 255 for an option that is not supported or has a wrong value, and for a key that cannot be read.

## Environment

- **`SSH_ASKPASS`**, **`SSH_ASKPASS_REQUIRE`**\
  A program that asks for passphrases, which is `/usr/bin/ssh-askpass` otherwise, and when it does: never, prefer, or force. Without the second one, it asks when there is no terminal and DISPLAY or `WAYLAND_DISPLAY` has a value.

- **`PATH`**\
  The folders where ssh-keygen looks for bcrypt-pbkdf.

## Files

- **`~/.ssh/id_ed25519`**, **`~/.ssh/id_ecdsa`**, **`~/.ssh/id_rsa`**\
  The usual private keys, which are yours alone to read. The public one of each has `.pub` at the end of its name.

- **`~/.ssh/known_hosts`**\
  The keys of servers.

- **`/etc/ssh/ssh_host_ed25519_key`**, **`/etc/ssh/ssh_host_ecdsa_key`**, **`/etc/ssh/ssh_host_rsa_key`**\
  The keys of this computer, for [sshd(8)](sshd.md).

## Limits

This is missing. Each of these options ends ssh-keygen with an error that says so.

- Certificates: making them (`-s`, with `-I`, `-h`, `-n`, `-U`, `-V`, and `-z`), and showing what is in one (`-L`).
- Lists of revoked keys (`-k`, `-u`, and `-Q`).
- Signatures of files (`-Y`, also with `-U`).
- Primes for a key exchange (`-M`).
- Keys in hardware: security keys (ed25519-sk, ecdsa-sk, `-K`, and `-w`), and tokens and smart cards (`-D`).
- `-O` without `-r`.

It differs from the original here:

- `-i` reads only public keys. The original also reads a private key in the format of SSH2 that has no passphrase.
- More than 10000 rounds of `-a` are refused, because no program of Wonderland opens such a key. A key of RSA has at most 8192 bits, and not 16384.
- `-Z` none is refused, because it would write a key without its lock.
- A comment with a line end is refused. The line after it in the `.pub` file could be another key. When a private key has such a comment already, `-y`, `-l`, and what else shows it print \\012 for the line end. The original prints the line end.
- `-p` saves nothing when a question for the new passphrase gets no answer, and also when the standard input ends. Neither does a new key when you cancel the question, or when the standard input cannot be read. The original takes no answer for an empty passphrase then, and saves the key without a lock.
- A new key, and `-A`, leave a file that came after ssh-keygen looked for it. The original writes over it. On a file system without locks, `-A` can still write over a key that another program puts in the place of an empty file at the same moment.
- A locked file of PKCS8 takes 100,000 rounds of PBKDF2 and AES-256, and not 2,048 and AES-128.
- `-A` ends with status 255 when it could not write a key, and `-r` with a hash or an option that it does not know. The original ends with 0.
- `-R` and `-H` wait for an ssh of Wonderland that is changing the file, and end with an error when another program has changed it in the meantime. The original writes over that change. Other programs do not wait for ssh-keygen: see [ssh(1)](ssh.md).
- A file of PEM or PKCS8 that cannot be read has an "invalid format" where the original names its library of ciphers.

## Related

[ssh(1)](ssh.md), [ssh-add(1)](ssh-add.md), [ssh-agent(1)](ssh-agent.md), [sshd(8)](sshd.md)

[Manual page](../../userland/man/pages/man1/ssh-keygen.1) · [All commands](README.md)
