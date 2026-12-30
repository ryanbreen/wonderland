<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gpg.1. Do not edit it by hand. -->

# gpg

Check OpenPGP signatures, and keep the public keys for it.

Compared with **GnuPG 2.4.7**, the version in Debian 13, in 321 of its [375 test cases](../../userland/gpg/suite).

> [!NOTE]
> **What's missing:** Private keys, and so making keys, signing, encrypting, and decrypting. Key servers. It checks signatures and keeps public keys. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Filters](#filters) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

Turn the key of a software source into the form that apt(8) wants.

```sh
curl -fsSL https://packages.example.org/key.asc | gpg --dearmor -o /etc/apt/keyrings/example.gpg
```

See whose key is in a file before you use it.

```sh
gpg --show-keys KEYS
```

Check a download with the keys of its authors.

```sh
gpg --import KEYS
gpg --verify notes-1.0.tar.gz.asc notes-1.0.tar.gz
```

Do the same in a script, for one key alone, without a trace in your own keyring.

```
export GNUPGHOME=$(mktemp -d)
gpg --batch --import release-key.asc
gpg --batch --assert-signer 12B8B959A0BF51311A5859978708C95D1069F331 \
    --verify SHA256SUMS.asc SHA256SUMS && sha256sum -c SHA256SUMS
```

Check a list that is signed in place, and use only the text that the signature is about.

```sh
gpg -o SHA256SUMS -d SHA256SUMS.asc && sha256sum -c SHA256SUMS
```

Give a public key to somebody else.

```sh
gpg -a -o una.asc --export una@example.org
```

## Usage

```
gpg [option]... [command] [argument]...
```

A signature shows that a file is the one that the owner of a key has signed. `gpg` checks signatures, imports, lists, exports, and deletes public keys, turns keys and signatures from text into bytes and back, and shows what such a file is made of. It has no private keys yet: see [Limits](#limits).

A file without a command is checked if it is a message or a signature, and shown if it is a key. A hyphen, or no file, is standard input. Options can stand in any order in front of the first file, name, or other word, and `--` ends them.

`Good signature` means that the text or file is, byte for byte, what somebody signed with that key, that the key or subkey may sign, and that the main key vouches for the subkey and the subkey for its main key. It does not say whose key it is. Anyone can make a key with any name, so compare its fingerprint with one from a source that you trust. A signature by a key that has expired or was revoked is told as such, and with a revoked key the exit status is 1.

Every byte of a file counts. A signature that is made for text, whose lines may end in two ways, is bad if more than one carriage return stands in front of the end of a line, if the file ends with one, or if a line has more than 19,993 bytes. Text in front of a message or behind it is no part of what was signed. A warning tells of it, and it is never written out.

### Keys and their names

Most commands take the name of a key as a fingerprint, a key ID of 16 or 8 digits, an address in angle brackets (`<una@example.org>`), a whole name behind an equals sign, or a part of a name. Only a fingerprint names one key for certain. An exclamation mark behind a fingerprint or an ID means this very key or subkey.

## Options

### What is written

- **`-a`**, **`--armor`**, **`--armour`**\
  Export keys as text.

- **`--no-armor`**, **`--no-armour`**\
  Take the input for bytes, even if it looks like text.

- **`-o`**, **`--output file`**\
  Write to a file. A hyphen is standard output. Before a file is written over, there is a question. The new content takes the name when the input was read to its end. If that is missing, the old file stays.

- **`--yes`**\
  Answer yes to such questions.

- **`--no`**\
  Answer no.

- **`--comment text`**\
  Write this comment into the text form. More of them make more lines, and `--no-comments` takes back those before it.

- **`--emit-version`**, **`--no-emit-version`**, **`--no-version`**\
  Write the version into the text form, or not, which is the default.

- **`--with-colons`**\
  List for a program: one record on each line, with colons between its fields. Its form does not change with the language or the terminal.

- **`--fixed-list-mode`**\
  Nothing, since such a list always has that form.

- **`--with-fingerprint`**\
  Show fingerprints in groups of four digits.

- **`--with-subkey-fingerprint`**, **`--with-subkey-fingerprints`**\
  Show those of the subkeys as well.

- **`--with-keygrip`**\
  Show the keygrips, by which an agent knows a key.

- **`--with-key-data`**\
  List the numbers of the keys as well.

- **`--with-sig-list`**, **`--with-sig-check`**\
  List the signatures as well, or check them too.

- **`--with-secret`**\
  Tell which keys have a private key here, which none has.

- **`--keyid-format format`**\
  Show the IDs of keys as `none`, `short`, `long`, `0xshort`, or `0xlong`.

- **`--list-options list`**\
  Words with commas between them, each with no- in front to turn it off: `show-usage`, `show-policy-urls`, `show-notations`, `show-std-notations`, `show-user-notations`, `show-keyserver-urls`, `show-uid-validity`, `show-unusable-uids`, `show-unusable-subkeys`, `show-keyring`, `show-sig-expire`, and `show-only-fpr-mbox`. The word help explains them, as it does for the three options like it.

- **`--show-keyring`**\
  The same as `--list-options show-keyring`.

- **`--verify-options list`**\
  What to tell about a good signature: `show-policy-urls`, `show-notations`, `show-std-notations`, `show-user-notations`, `show-keyserver-urls`, `show-uid-validity`, `show-unusable-uids`, and `show-primary-uid-only`.

- **`--show-notation`**, **`--no-show-notation`**, **`--show-policy-url`**, **`--no-show-policy-url`**\
  Turn the remarks and policies on or off in both of these.

### Which keys, and what of them

- **`--homedir folder`**\
  The folder with the keys and the settings.

- **`--keyring file`**\
  Look into this keyring as well. Without a slash in its name, it is in the folder of the keys.

- **`--primary-keyring file`**\
  The same, and new keys go there. The file has to be there, and without it nothing is imported.

- **`--no-default-keyring`**\
  Do not look into the usual keyring.

- **`--no-keyring`**\
  Use no keyring at all.

- **`--import-options list`**\
  `import-show` shows the keys that are imported, `show-only` shows them and imports none, `import-export` writes them out and imports none, `merge-only` takes no new keys, `import-clean` leaves out names and signatures of no use, `import-minimal` leaves out all signatures of others, `self-sigs-only` does so before anything else, `import-local-sigs` takes signatures that were not meant for others, `keep-ownertrust` keeps the level of a key that was here before, and `fast-import` does not look at the trust at the end.

- **`--export-options list`**\
  `export-clean`, `export-minimal`, and `export-local-sigs` are as above, `export-attributes` writes pictures, which is the default, `export-sensitive-revkeys` writes who may revoke the key even if that is marked as private, and `export-dane` writes records for the domain name system.

- **`--import-filter name=expression`**\
  `keep-uid` keeps only the names for which the expression holds, and `drop-sig` leaves out the signatures for which it does. See [Filters](#filters).

- **`--export-filter name=expression`**\
  `keep-uid` does the same for an export, and `drop-subkey` leaves out subkeys.

- **`--allow-non-selfsigned-uid`**, **`--no-allow-non-selfsigned-uid`**\
  Import a name that its owner has not signed, which is the default, or do not. Such a name never counts for a signature.

### What counts

- **`--trust-model model`**\
  `pgp` (the default) follows the signatures of keys whose owners you trust, `classic` does the same here, `direct` takes the levels as they are, and `always` asks nothing. `auto` is pgp.

- **`--always-trust`**\
  The same as `--trust-model always`.

- **`--trusted-key fingerprint`**\
  Trust this key like one of your own, on the command line for this command alone.

- **`--completes-needed n`**, **`--marginals-needed n`**, **`--max-cert-depth n`**\
  How many owners with full trust (1) or marginal trust (3) have to vouch for a key, and how long the chain to it can be (5).

- **`--auto-check-trustdb`**, **`--no-auto-check-trustdb`**\
  Look at the trust again when that is due, which is the default, or do not.

- **`--assert-signer fingerprint`**\
  Fail unless this key has signed. It can be given more than once, and anything that is no fingerprint is a file with one on each line.

- **`--assert-pubkey-algo list`**\
  Fail unless the key is of one of these kinds, as in `rsa3072,ed25519`, or `>=rsa3072`.

- **`--weak-digest hash`**\
  Reject signatures with this hash. MD5 is rejected without it.

- **`--allow-weak-digest-algos`**\
  Reject no hash.

- **`--allow-weak-key-signatures`**\
  Let signatures with SHA-1 on the keys of others count, which they do not since 2019.

- **`--known-notation name`**\
  Take a signature that insists on this remark.

- **`--require-cross-certification`**, **`--no-require-cross-certification`**\
  Whether a subkey has to vouch for its main key too, which is the default. The old names are `--require-backsigs` and `--no-require-backsigs`.

- **`--ignore-time-conflict`**\
  Take a signature that is older than its key.

- **`--faked-system-time time`**\
  Go by another time, in seconds since 1970 or as 20260131T120000. It goes on from there, or stands still with an exclamation mark at its end.

- **`--skip-verify`**\
  Do not check the signature of a message that is written out.

### Scripts and messages

- **`--batch`**, **`--no-batch`**\
  Ask nothing.

- **`--no-tty`**\
  Do not use the terminal.

- **`--status-fd n`**, **`--status-file file`**\
  Write lines that begin with \[GNUPG:] and that a program can read, to a descriptor or a file. A script should look for VALIDSIG with the fingerprint that it expects.

- **`--command-fd n`**, **`--command-file file`**\
  Read the answers to questions from there, one on each line.

- **`--logger-fd n`**, **`--logger-file file`**, **`--log-file file`**\
  Write messages there, and not to standard error.

- **`--options file`**\
  Read options from this file, and not from gpg.conf.

- **`--no-options`**\
  Read none, and make no folder.

- **`--trustdb-name file`**\
  The file with the trust.

- **`--enable-special-filenames`**\
  `-&n` in place of a file is descriptor *n*.

- **`--no-permission-warning`**\
  Do not warn about a folder that others can open.

- **`-n`**, **`--dry-run`**\
  Change nothing: no keyring, no trust, and no file that `--output` names.

- **`-q`**, **`--quiet`**\
  Say less.

- **`-v`**, **`--verbose`**, **`--no-verbose`**\
  Say more, or no longer.

- **`--multifile`**\
  Let a command take several files.

Options that only matter for signing, encrypting, agents, and servers are accepted and do nothing, so an existing gpg.conf works.

## Commands

### Check and read

- **`--verify [file [data...]]`**\
  Check a message that has its signature in it, or, with *data*, a signature that stands in a file of its own. A signature alone, such as `notes.tar.asc`, is about the file with the same name without its end. Several files with data are signed as one.

- **`--verify-files file...`**\
  Check several messages, or those whose names standard input has, one on each line.

- **`-d`**, **`--decrypt [file]`**\
  Write the text of a message that is signed, and check it. Wait for the exit status before you use the text.

- **`--decrypt-files file...`**\
  Write the text of each into a file without the `.gpg` or `.asc` at the end.

- **`--list-packets [file]`**\
  Show each packet of a file: where it is, how long it is, and what it says.

- **`--dearmor`**, **`--dearmour [file]`**\
  Turn a key or a signature from text into bytes.

- **`--enarmor`**, **`--enarmour [file]`**\
  Turn bytes into text.

- **`--print-md hash [file...]`**\
  Write digests, with a hash such as sha256, or \* for all of them.

- **`--print-mds [file...]`**\
  Write the digests of every hash.

- **`--gen-random level [count]`**\
  Write random bytes: with the levels 0, 1, and 2 as they are, with 16 as hexadecimal digits, and with 30 as 30 letters and digits that make a password.

### Keys

- **`--import [file...]`**\
  Put the keys of files into the keyring. What does not hold is left out: signatures that are wrong, and subkeys that the main key does not vouch for. A revocation is put to the key that it is about. Everything else in the keyring stays as it is, also what this program does not know. A key is told as imported when the keyring has it.

- **`--show-keys`**, **`--show-key [file...]`**\
  Show the keys in files, and import nothing.

- **`-k`**, **`--list-keys`**, **`--list-public-keys [name...]`**\
  Show the keys in the keyrings, or those with the names.

- **`--fingerprint [name...]`**\
  The same with the fingerprints in groups of four digits. Twice, it shows those of the subkeys as well.

- **`--list-signatures`**, **`--list-sigs [name...]`**\
  Show who signed each name, without a check.

- **`--check-signatures`**, **`--check-sigs [name...]`**\
  Check these signatures too, and mark them with ! if they are good and `-` if they are not.

- **`-K`**, **`--list-secret-keys [name...]`**\
  Show the private keys, of which there are none.

- **`--export [name...]`**\
  Write keys, or all of them, to standard output or a file.

- **`--delete-keys name...`**\
  Take keys out of the keyring, after a question for each. With `--batch`, this needs `--yes` or a fingerprint.

### Trust

- **`--edit-key name [word...]`**\
  Read words, from the command line and then from the terminal: `list` shows the key, `fpr` its fingerprint, `trust` asks how far you trust its owner to look closely at the keys of others, `help` lists the rest, and `quit` ends it. A key of your own has the level 5 (ultimate).

- **`--quick-set-ownertrust name level`**\
  The same in one step: `undefined`, `never`, `marginal`, `full`, or `ultimate`.

- **`--export-ownertrust`**\
  Write the levels, one line with a fingerprint and a number for each key.

- **`--import-ownertrust [file]`**\
  Read such lines.

- **`--check-trustdb`**, **`--update-trustdb`**\
  Find out again which keys can be believed. This happens by itself when keys or levels change.

### Other commands

- **`--list-config [name...]`**\
  List for a program, with `--with-colons`, the algorithms, curves, and hashes that are here.

- **`-h`**, **`--help`**\
  Show a list of the options.

- **`--version`**\
  Show the version.

- **`--warranty`**\
  Show the license.

- **`--dump-options`**\
  List every option, each on a line of its own.

## Filters

An expression compares a property with a value, as in `uid =~ example.org`. The operators for text are =\~ (has), !\~ (has not), =, \<>, `-le`, `-lt`, `-gt`, and `-ge`, and for numbers ==, !=, \<=, \<, >, and >=. `-n` and `-z` ask whether anything is there, and `-t` and `-f` whether it is true, without a value. && and || join two comparisons, and && binds more tightly. In front of a property, `-c` tells large from small letters, `-t` keeps the spaces around the value, and `--` lets the value have && and || in it.

The properties are `uid`, `mbox`, `primary`, `expired`, and `revoked` for a name; `algostr`, `key_algo`, `key_size`, `key_created`, `key_expires`, `fpr`, `usage`, `expired`, `revoked`, `disabled`, and `secret` for a key; and `sig_created`, `sig_expires`, `sig_algo`, `sig_digest_algo`, and `expired` for a signature. A time is in seconds, or with `_d` behind its name a date such as 2026-01-31.

## Exit status

0 when all went well, 1 when a signature is bad or its key was revoked, and 2 when anything else is wrong, such as an input that ends too early.

## Environment

- **`GNUPGHOME`**\
  The folder with the keys, in place of `~/.gnupg`.

- **`TZ`**\
  The time zone of the times that are shown.

## Files

- **`~/.gnupg`**\
  The folder with the keys. It is made when it is needed, for you alone.

- **`~/.gnupg/pubring.kbx`**\
  The keyring. The original of Debian 13 reads and writes the same file.

- **`~/.gnupg/pubring.gpg`**\
  The older form, which is used if it is there.

- **`~/.gnupg/trustdb.gpg`**\
  The levels of trust, and what follows from them.

- **`~/.gnupg/gpg.conf`**\
  Options without their two hyphens, one on each line. A number sign begins a comment.

Several programs can change a keyring at the same time. Each waits for the others, and writes a new file that takes the place of the old one when it is complete, with the same owner, group, and mode.

## Limits

- There are no private keys and no passphrases. Every command that makes a key, signs, encrypts, or opens an encrypted message says so, and ends with 2. From a file with a private key, `--import` takes the public part, and ends with 2 as well. A key whose private part another program has put into the folder is not deleted.
- There are no keyservers: `--receive-keys`, `--search-keys`, `--refresh-keys`, `--locate-keys`, `--fetch-keys`, and `--send-keys` are refused. Fetch a key with [curl(1)](curl.md).
- Keys are RSA (1024 to 16384 bits for a check), DSA, ECDSA on the NIST curves, brainpool, and secp256k1, Ed25519, and Ed448. Signatures of version 6, and by the algorithms that RFC 9580 has added, are not checked, as in Debian 13.
- The `tofu` models of trust are missing. A trust signature, which lets its owner vouch for others, counts as an ordinary one. Also missing are `--list-trustdb`, `--export-ssh-key`, `--server`, photo IDs in a viewer, and commands in gpg.conf.
- `--edit-key` changes trust alone.
- An import leaves out signatures that are wrong, also those of others, and counts what is left.
- Control characters in a name, bytes that are no text, and characters that turn the direction of a line around are shown as \\x and digits. Other names are shown in UTF-8 in every locale.
- Messages that only help to debug the original are missing, and what `--edit-key` says is in words of our own.

## Related

[gpgv(1)](gpgv.md), [curl(1)](curl.md), [sha256sum(1)](sha256sum.md), [openssl(1)](openssl.md), [ssh-keygen(1)](ssh-keygen.md)

[Manual page](../../userland/man/pages/man1/gpg.1) · [All commands](README.md)
