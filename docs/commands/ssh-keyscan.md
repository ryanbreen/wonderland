<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ssh-keyscan.1. Do not edit it by hand. -->

# ssh-keyscan

Ask SSH servers for their host keys.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [1 test case](../../userland/ssh-keyscan/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Look at the fingerprints of a server, and compare them with those that its owner gave you. Keep the keys then.

```sh
ssh-keyscan web.example.com >web.keys
ssh-keygen -l -f web.keys
cat web.keys >>~/.ssh/known_hosts
```

Find out which computers of a network have a server, and collect their keys of one kind.

```sh
ssh-keyscan -q -t ed25519 192.0.2.0/24
```

## Usage

```
ssh-keyscan [-46cDHqv] [-f FILE] [-O hashalg=HASH] [-p PORT] [-T TIME] [-t KINDS]
            [HOST...]
```

ssh-keyscan asks servers for the keys that show who they are, and prints them as lines for `~/.ssh/known_hosts`. It asks many servers at the same time, does not log in, and needs no account there.

A key from ssh-keyscan is only what answered at that address. Someone between you and the server can answer in its place. So compare the key with one that came another way, such as the output of ssh-keygen `-l` on the server itself, before you trust it.

An operand, or a line of a file, is one of these:

- **`HOST`**\
  A name or an address. With commas, HOST,NAME,... is a list. The names in it are tried in turn until one takes a connection, and the key is printed for each of them.

- **ADDRESSES NAMES**\
  Two such lists with a blank between them, in one operand. The first one has the addresses to try, and the key is printed for each name of the second one.

- **`NETWORK/BITS`**\
  All addresses of a network, such as 192.168.16.0/28 or 2001:db8::/120. The last parts of an IPv4 address can be left out, as in 192.168.16/28.

The lines come in the order of the operands. Without `-H`, a comment with what the server calls itself stands before each key. A server that does not answer, and one that has no key of a kind, leave out the line, and `-v` tells why.

## Options

- **`-f FILE`**\
  Read operands from FILE, one on each line, or from the standard input when FILE is `-`. Text after # does not count. This option can stand here more than once.

- **`-t KINDS`**\
  Ask only for keys of these kinds, with commas between them: rsa, ecdsa, and ed25519. All three are usual, and each takes a connection of its own.

- **`-c`**\
  Ask for the certificates of the servers in place of their plain keys, and print them without a name. A line for `known_hosts` has the key of the authority, and not the certificate: see [ssh-keygen(1)](ssh-keygen.md).

- **`-D`**\
  Print records for DNS, by which ssh can know a server (SSHFP).

- **`-O hashalg=HASH`**\
  Print only the records with this hash: sha1 or sha256.

- **`-H`**\
  Print a hash in place of each name, so that someone who gets the file does not learn which servers you use. There are no comments then, because a server can write its name in them. The names in records of `-D` stay as they are.

- **`-p PORT`**\
  The port of the servers. Names in the output have the form \[HOST]:PORT, unless it is 22.

- **`-T TIME`**\
  How long a server can take to connect, and then between two answers: seconds, or numbers with s, m, h, d, or w after them. 5 seconds are usual. A connection ends after four times that, also when the server still sends something.

- **`-4`**, **`-6`**\
  Use only IPv4, or only IPv6.

- **`-q`**\
  Leave out the comments.

- **`-v`**\
  Say more about what is done. Up to three of them say more.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Exit status

0 when at least one key was found. 1 when there was none, and for most wrong options. 255 for a kind, a hash, or an `-O` that does not exist, and for a file that cannot be read.

## Limits

This is missing. ssh-keyscan ends with an error that says so.

- Host keys in hardware (`-t` ecdsa-sk and `-t` ed25519-sk). Without `-t`, the original asks for these too.

It differs from the original here:

- A name that cannot be found, and a connection that a server closes early, are told once, and not once for each kind of key.
- The keys of several servers come in the order of the operands, and not in that of the answers.
- `-O` with a hash that does not exist is an error. The original says so only when it prints a record, and leaves the record out.
- `-D` with `-c` prints the records of the keys in the certificates. The original has no records for them.
- Control characters in what a server calls itself are printed as octal numbers.
- With `-H`, the original prints comments, with the names of the servers.
- At port 22, the original prints one line for several names of a server, with commas between them. This one prints a line for each name, as both do at other ports, and with `-H`.
- When a name has several addresses and the first one refuses, this one tries the next. The original finds no key then, and ends with status 1.

## Related

[ssh(1)](ssh.md), [ssh-keygen(1)](ssh-keygen.md), [sshd(8)](sshd.md)

[Manual page](../../userland/man/pages/man1/ssh-keyscan.1) · [All commands](README.md)
