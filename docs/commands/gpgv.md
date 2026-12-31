<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gpgv.1. Do not edit it by hand. -->

# gpgv

Check OpenPGP signatures with a keyring of trusted keys.

Compared with **GnuPG 2.4.7**, the version in Debian 13, in 274 of its [309 test cases](../../userland/gpgv/suite).

> [!NOTE]
> **Limits:** The kinds of keys, and how names are shown, are those of [gpg(1)](gpg.md).
>
> Text for standard output is written as it is read, so some of it can be there before damage further on is found. The exit status tells.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Related](#related)

## Examples

Check a download against the key of its authors.

```sh
gpg --dearmor -o authors.gpg KEYS
gpgv --keyring ./authors.gpg notes-1.0.tar.gz.asc notes-1.0.tar.gz
```

Take the text of a signed list only if the signature is good.

```sh
gpgv -q --keyring ./authors.gpg -o SHA256SUMS SHA256SUMS.asc &&
    sha256sum -c SHA256SUMS
```

## Usage

```
gpgv [option]... [file [data]...]
```

Check a signature with the keys of a keyring, all of which are trusted. This is what a script or a package manager needs: there is no database of trust, nothing is asked, and nothing is written but the result. [gpg(1)](gpg.md) makes such a keyring with `--dearmor` or `--export`.

With one *file*, it is a message that has its signature in it. With none, that comes from standard input. With *data*, the first file has the signature of what is in the others, where a hyphen is standard input.

A signature is good if it holds for exactly these bytes, by a key of the keyring that may sign. Keys that have expired or were revoked are told as such, and with a revoked key the exit status is 1.

Every byte of a file counts. A signature that is made for text, whose lines may end in two ways, is bad if more than one carriage return stands in front of the end of a line, if the file ends with one, or if a line has more than 19,993 bytes. Text in front of a message or behind it is no part of what was signed. A warning tells of it, and it is never written out.

A message says in front of its text who signed it, and the signatures stand behind it. One that is not there, one by another key than the message names, more of them than it names, and packets behind a message that is compressed end with an error. What counts is the key that a signature was checked with, and a signature that names two keys is bad.

## Options

- **`--keyring file`**\
  Take the keys from this file, which can be given more than once. A name without a slash is in the folder of the keys. Without this option, it is trustedkeys.kbx, or else trustedkeys.gpg. A keyring in the form of text, which begins with a line of hyphens, has to be turned into bytes first.

- **`-o`**, **`--output file`**\
  Write the text of a signed message to a file, or with a hyphen to standard output. Wait for the exit status before you use it. The file gets its name when the message was read to its end.

- **`--status-fd n`**\
  Write lines that begin with \[GNUPG:] and that a program can read to descriptor *n*.

- **`--logger-fd n`**, **`--log-file file`**\
  Write messages there, and not to standard error.

- **`--homedir folder`**\
  Look for keyrings in this folder.

- **`--weak-digest hash`**\
  Reject signatures with this hash. MD5 is rejected without it.

- **`--assert-pubkey-algo list`**\
  Fail unless the key is of one of these kinds, as in `rsa3072,ed25519`, or `>=rsa3072`.

- **`--ignore-time-conflict`**\
  Take a signature that is older than its key.

- **`--enable-special-filenames`**\
  `-&n` in place of a file is descriptor *n*.

- **`-q`**, **`--quiet`**\
  Say less.

- **`-v`**, **`--verbose`**\
  Say more.

- **`-h`**, **`--help`**\
  Show a list of the options.

- **`--version`**\
  Show the version.

- **`--warranty`**\
  Show the license.

- **`--dump-options`**\
  List every option, each on a line of its own.

## Exit status

0 when every signature is good, 1 when one is bad or its key was revoked, and 2 when anything else is wrong, such as a key that is not in the keyring or a message that ends too early.

## Environment

- **`GNUPGHOME`**\
  The folder of the keys, in place of `~/.gnupg`.

## Files

- **`~/.gnupg/trustedkeys.kbx`**, **`~/.gnupg/trustedkeys.gpg`**\
  The keyring without the option `--keyring`.

## Related

[gpg(1)](gpg.md), [sha256sum(1)](sha256sum.md)

[Manual page](../../userland/man/pages/man1/gpgv.1) · [All commands](README.md)
