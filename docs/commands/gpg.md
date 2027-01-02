<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gpg.1. Do not edit it by hand. -->

# gpg

Encrypt, sign, and check files with OpenPGP keys.

Compared with **GnuPG 2.4.7**, the version in Debian 13, in 449 of its [533 test cases](../../userland/gpg/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Filters](#filters) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

Encrypt a backup with a passphrase, and open it again.

```sh
tar -cz photos | gpg -c -o photos.tar.gz.gpg
gpg -d photos.tar.gz.gpg | tar -xz
```

Make a key, and give its public part to others.

```sh
gpg --quick-generate-key 'Una Quill <una@example.org>'
gpg -a -o una.asc --export una@example.org
```

Encrypt a file for somebody, and sign it.

```sh
gpg --import theo.asc
gpg -s -e -r theo@example.org letter.txt
```

Sign a release.

```sh
gpg -a -b notes-1.0.tar.gz
```

Turn the key of a software source into the form that apt(8) wants.

```sh
curl -fsSL https://packages.example.org/key.asc |
    gpg --dearmor -o /etc/apt/keyrings/example.gpg
```

Get the key of an address from its mail domain, and look at its fingerprint.

```sh
gpg --locate-keys una@example.org
gpg --fingerprint una@example.org
```

Get a key by its fingerprint, and what is new of all others.

```sh
gpg --receive-keys 12B8B959A0BF51311A5859978708C95D1069F331
gpg --refresh-keys
```

Use a key for logins with ssh.

```sh
gpg --quick-add-key "$fingerprint" ed25519 auth
gpg --export-ssh-key una@example.org >> authorized_keys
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

## Usage

```
gpg [option]... [command] [argument]...
```

`gpg` encrypts a file so that only the owners of some keys can read it, or whoever knows a passphrase. It signs files, which shows that they come from the owner of a key, and it checks such signatures. It makes, imports, lists, changes, exports, and deletes the keys for this.

A key has two parts. The public one is for everybody: others encrypt to it, and check signatures with it. The private one opens and signs, and it stays with you, locked with a passphrase.

A file without a command is opened and checked if it is a message or a signature, and shown if it is a key. A hyphen, or no file, is standard input. Options can stand in any order in front of the first file, name, or other word, and `--` ends them.

`Good signature` means that the text or file is, byte for byte, what somebody signed with that key, that the key or subkey may sign, and that the main key vouches for the subkey and the subkey for its main key. It does not say whose key it is. Anyone can make a key with any name, so compare its fingerprint with one from a source that you trust. A signature by a key that has expired or was revoked is told as such, and with a revoked key the exit status is 1.

Every byte of a file counts. A signature that is made for text, whose lines may end in two ways, is bad if more than one carriage return stands in front of the end of a line, if the file ends with one, or if a line has more than 19,993 bytes. Text in front of a message or behind it is no part of what was signed. A warning tells of it, and it is never written out.

An encrypted message has a check at its end as well. If it was changed or cut, `gpg` says so and ends with 2, and a file that `--output` names is not made. What went into a pipe before that is there already, so use it only after an exit status of 0.

A message says in front of its text who signed it, and the signatures stand behind it. If one of them is not there, because the message was cut or changed, `gpg` names the key, makes no file, and ends with 2, with `--decrypt`, with `--verify`, and without a command. The same goes for a signature by another key than the message names, for more signatures than it names, for packets behind a message that is compressed, and for a clear-signed text without its signature. What counts is the key that a signature was checked with, and a signature that names two keys is bad. The exit status is 0 only if every signature was checked and is good. The status lines tell of one signature after the other, so a good one can stand there before a bad one: a script reads all lines, or goes by the exit status. A message that names no signature has none, and with `--decrypt` that is no error, so look at the status lines if a text has to be signed.

### Keys and their names

Most commands take the name of a key as a fingerprint, a key ID of 16 or 8 digits, an address in angle brackets (`<una@example.org>`), a whole name behind an equals sign, or a part of a name. Only a fingerprint names one key for certain. An exclamation mark behind a fingerprint or an ID means this very key or subkey.

### Passphrases

Private keys are in the care of [gpg-agent(1)](gpg-agent.md), which `gpg` starts when it needs it. The agent asks for a passphrase with [pinentry(1)](pinentry.md), on the terminal, and twice where it is a new one. It remembers it for 10 minutes after its last use, and 2 hours at most, so that the next command does not ask again. For questions on the right terminal, set this in the start file of your shell:

```
export GPG_TTY=$(tty)
```

With `--batch`, it comes from `--passphrase-fd` or `--passphrase-file`, together with `--pinentry-mode loopback`. An empty one leaves a private key without a lock, so that whoever reads its file has the key.

### Keys from others

`gpg` can look for the key of an address itself. If you encrypt to an address that the keyring does not have, it asks the server of its mail domain (a Web Key Directory), over HTTPS. That server is told the name in front of the @. A key from there is as good as the word of whoever runs that server.

Key servers hold keys that anybody can send, so what comes from one says nothing about its owner: compare the fingerprint. They are asked only by the commands for them, and by options that say so. Without a setting that is `hkps://keys.openpgp.org`. Of what a server sends, only the keys that were asked for are taken. `--disable-dirmngr` asks nobody at all.

### Kinds of keys, uses, and ends

A kind is `ed25519` or a curve of NIST or brainpool, such as `nistp256`, to sign, `cv25519` or one of these curves to encrypt, and `rsa` with 1024 to 4096 bits, as in `rsa3072`, for both. A plus sign joins the kinds of a key and its subkey, and `default` is ed25519+cv25519. A use is `sign`, `encr`, `auth`, `cert`, or some of them with commas between them. An end is a number of days, a number with `w`, `m`, or `y` for weeks, months, or years, a date such as 2030-01-31, or `never`.

## Options

### What is written

- **`-a`**, **`--armor`**, **`--armour`**\
  Write messages, signatures, and keys as text.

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
  Tell which keys have a private part here.

- **`--keyid-format format`**\
  Show the IDs of keys as `none`, `short`, `long`, `0xshort`, or `0xlong`.

- **`--list-options list`**\
  Words with commas between them, each with no- in front to turn it off: `show-usage`, `show-policy-urls`, `show-notations`, `show-std-notations`, `show-user-notations`, `show-keyserver-urls`, `show-uid-validity`, `show-unusable-uids`, `show-unusable-subkeys`, `show-keyring`, `show-sig-expire`, `show-sig-subpackets`, and `show-only-fpr-mbox`. The word help explains them, as it does for the three options like it. `show-sig-subpackets="2,27"` shows only these parts of a signature, by their numbers in RFC 9580.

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

### Who a message is for, and who signs it

- **`-r`**, **`--recipient key`**\
  Encrypt to this key. It can be given more than once.

- **`-R`**, **`--hidden-recipient key`**\
  The same, and the message does not say which key it is.

- **`-f`**, **`--recipient-file file`**, **`-F`**, **`--hidden-recipient-file file`**\
  Encrypt to the key in a file, without the keyring. Nobody is asked whether it can be believed.

- **`--encrypt-to key`**, **`--hidden-encrypt-to key`**, **`--encrypt-to-default-key`**\
  Encrypt to this key too, whoever else gets the message. `--no-encrypt-to` turns it off.

- **`--default-recipient key`**, **`--default-recipient-self`**\
  Encrypt to this key, or to your own, if no recipient is named. `--no-default-recipient` turns it off.

- **`--group name=key...`**\
  Let one name stand for several keys. `--ungroup` and `--no-groups` take that back.

- **`--throw-keyids`**, **`--no-throw-keyids`**\
  Hide all recipients, or do not. Whoever opens such a message has to try every key.

- **`--try-secret-key key`**, **`--try-all-secrets`**, **`--skip-hidden-recipients`**\
  Try this key first on a message that hides its recipients, try every key on every message, or do not try any on hidden ones.

- **`-u`**, **`--local-user key`**\
  Sign with this key. More of them make more signatures.

- **`--default-key key`**\
  Sign with this key if none is named. Without it, the first good one in the keyring signs.

- **`--sender address`**\
  Say in the signature which of the addresses on the key it is for. `--disable-signer-uid` leaves the address out.

### How a message is written

- **`--cipher-algo name`**, **`--digest-algo name`**, **`--compress-algo name`**\
  Take this cipher, hash, or compression, whatever the recipients can read. Without them, it is what all of them like. AES256, SHA512, and ZIP are usual.

- **`--personal-cipher-preferences list`**, **`--personal-digest-preferences list`**, **`--personal-compress-preferences list`**\
  Take the first of these that all recipients can read.

- **`-z`**, **`--compress-level n`**, **`--bzip2-compress-level n`**\
  Compress a little (1) up to as much as possible (9), or not at all (0, or `--no-compress`). Data that are compressed already stay as they are.

- **`-t`**, **`--textmode`**, **`--no-textmode`**\
  Treat the input as a text, whose lines may end in two ways.

- **`--set-filename name`**, **`--for-your-eyes-only`**\
  Write another name of the file into the message, or a mark that asks a reader not to keep the text.

- **`--force-ocb`**\
  Protect the message with OCB. It is faster, and fewer programs can read it. `--chunk-size` sets how much is checked at once, as a power of two.

- **`--max-output n`**\
  Stop with an error, and make no file, if the text of a message is longer than this many bytes. A small message can hold a very long text, so use this for messages of strangers. Without it, or with 0, there is no limit. It applies to the text of a message, and not to messages, signatures, and keys that are made.

- **`--compliance name`**\
  Keep to an older standard: `rfc4880`, `rfc2440`, `pgp7`, or `pgp8`. `gnupg` is the default. Each name is an option as well.

- **`--s2k-mode n`**, **`--s2k-count n`**, **`--s2k-digest-algo name`**, **`--s2k-cipher-algo name`**\
  How a key is made from a passphrase: again and again (3), once with salt (1), or once without (0), over so many bytes, with this hash, and for this cipher.

- **`--default-sig-expire end`**, **`--ask-sig-expire`**\
  Let signatures end at this time, or ask for it.

- **`-N`**, **`--set-notation name=text`**, **`--set-policy-url address`**, **`--sig-keyserver-url address`**\
  Write a remark, the address of a policy, or that of the key into a signature. In the text, %k, %K, and %f are the key that is signed, %s, %S, and %g the one that signs, and %p its main key. An exclamation mark in front asks readers to reject the signature if they do not know the remark. `--sig-notation` and `--sig-policy-url` do so for files alone, and `--cert-notation` and `--cert-policy-url` for keys alone.

- **`--not-dash-escaped`**, **`--no-escape-from-lines`**\
  Leave lines of a clear text that begin with a hyphen, or with From, as they are. The first is for patches, and only `gpg` can check it.

### Passphrases and private keys

- **`--pinentry-mode mode`**\
  `ask` (the default) asks on the terminal, `loopback` takes the passphrase from an option or from `--command-fd`, and `cancel` and `error` give up at once.

- **`--passphrase-fd n`**, **`--passphrase-file file`**, **`--passphrase text`**\
  Take the first line of a descriptor or a file, or the text itself, which every user of the machine may see in the list of processes. This needs `--batch`, or `--pinentry-mode loopback`.

- **`--passphrase-repeat n`**\
  Ask so many times more for a new one.

- **`--show-session-key`**, **`--override-session-key key`**, **`--override-session-key-fd n`**\
  Show the key of this one message, which opens it without your private key, or open it with such a key.

- **`--list-only`**\
  Say whom a message is for, and do not open it.

- **`--agent-program file`**, **`--no-autostart`**\
  Start this agent, or none. A command that needs one fails then if none runs.

- **`--no-symkey-cache`**\
  Do not let the agent remember the passphrase of a message.

- **`--default-new-key-algo kinds`**, **`--default-preference-list list`**, **`--default-keyserver-url address`**, **`--cert-digest-algo name`**\
  What a new key is, what is written into it, and the hash of signatures over keys.

- **`--default-cert-level n`**, **`--ask-cert-level`**, **`--default-cert-expire end`**, **`--ask-cert-expire`**, **`--force-sign-key`**\
  How well you checked whose key it is, from 1 (not) to 3 (very well), with 0 for no word about it, when your signature over a key ends, and whether you sign a key again that you signed before.

### What counts

- **`--trust-model model`**\
  `pgp` follows the signatures of keys whose owners you trust, and trust signatures, which say how far to trust the owner of another key, `classic` does the same without trust signatures, `direct` takes the levels as they are, and `always` asks nothing. `auto` (the default) is what the trust database was made with, which is pgp for a new one.

- **`--always-trust`**\
  The same as `--trust-model always`.

- **`--trusted-key fingerprint`**\
  Trust this key like one of your own, on the command line for this command alone.

- **`--completes-needed n`**, **`--marginals-needed n`**, **`--max-cert-depth n`**\
  How many owners with full trust (1) or marginal trust (3) have to vouch for a key, and how long the chain to it can be (5). With other numbers than before, everything is looked at again.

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

### Servers and other places

- **`--keyserver server`**\
  Ask this one, such as `hkps://keys.example.org`, with a port behind a colon if it is not the usual one. hkps and https are encrypted and hkp and http are not, and all four speak the protocol of key servers.

  `ldap://ldap.example.org` asks a directory that speaks LDAP and has a place for keys, and ldaps:// does so with TLS, which begins on the usual port, 389. A server that has only port 636 is `ldap:host:::::ldaptls`. An address can have more: `ldap://host:port/base????bindname=user,password=word`, or `ldap:host:port:user:password:base:flags`, where the flags are plain, starttls, or ldaptls (TLS from the start, on port 636). Everything but the host can be left out. A password on the command line can be seen by others, so write the server into dirmngr.conf.

- **`--keyserver-options list`**\
  What is taken from a server and what is given to it, with the words of `--import-options` and `--export-options`, and honor-keyserver-url. The word help lists them. Without a setting, signatures by others are left out of what a server sends (`self-sigs-only`), if it is not a key for an address that was looked for.

- **`--auto-key-locate list`**, **`--no-auto-key-locate`**\
  The ways to the key of an address, one after the other: `local` (the keyring), `wkd` (the directory of the mail domain), `keyserver` or the address of one, `dane` (a record of the domain, which counts only if it is proven), `cert` (another such record, or the place that it names), `nodefault` (not the keyring first), and `clear` (none of those before it). `local,wkd` is usual. A key from any of these is taken only if the address is in one of its valid user IDs.

  A key by `dane` is taken only if the name server of `/etc/resolv.conf` says that it checked the answer by DNSSEC, and the options there have trust-ad, which says that this server and the way to it can be trusted. Nothing proves a key by `cert`: a changed answer of the domain name system can bring a wrong one with the right address.

  No key gets any trust in this way. With the usual `--trust-model pgp`, gpg asks you before it encrypts to such a key, and refuses with `--batch`. With `--trust-model always` it uses the key at once, so do not combine this with `cert`.

- **`--auto-key-retrieve`**, **`--no-auto-key-retrieve`**\
  Get the key that a signature needs. The server then learns when you read a message, so this is off.

- **`--include-key-block`**, **`--no-include-key-block`**\
  Put the public key into each signature, so that a reader has it.

- **`--auto-key-import`**, **`--no-auto-key-import`**\
  Take a missing key out of such a signature. The signature says nothing about whose key it is then.

- **`--disable-dirmngr`**\
  Ask nobody.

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

Options that only matter for other programs are accepted and do nothing, so an existing gpg.conf works.

## Commands

### Write a message

- **`-e`**, **`--encrypt [file]`**\
  Encrypt for the keys that `--recipient` names. The message goes into a file with `.gpg` at its end, or `.asc` with `--armor`. A key that nobody vouches for takes a yes, and with `--batch` it is an error. One that has expired, was revoked, or cannot encrypt is never used.

- **`-c`**, **`--symmetric [file]`**\
  Encrypt with a passphrase. With `-e` as well, either a key or the passphrase opens the message.

- **`-s`**, **`--sign [file]`**\
  Sign, and put the file and the signature into one message. With `-e` or `-c`, the message is encrypted too, and only who can open it sees who signed it.

- **`--clear-sign`**, **`--clearsign [file]`**\
  Sign a text and leave it readable, with the signature behind it.

- **`-b`**, **`--detach-sign [file...]`**\
  Write a signature alone, into a file with `.sig` or `.asc` at its end. Several files are signed as one.

- **`--store [file]`**\
  Put a file into a message that is neither encrypted nor signed.

- **`--encrypt-files file...`**\
  Encrypt each file into one of its own.

### Check and read

- **`--verify [file [data...]]`**\
  Check a message that has its signature in it, or, with *data*, a signature that stands in a file of its own. A signature alone, such as `notes.tar.asc`, is about the file with the same name without its end. Several files with data are signed as one. When `notes.asc` holds its own message and *notes* is there too, a warning says that nothing was checked about the latter, unless `--output` just wrote it.

- **`--verify-files file...`**\
  Check several messages, or those whose names standard input has, one on each line.

- **`-d`**, **`--decrypt [file]`**\
  Open a message with a private key or a passphrase, check its signatures, and write its text. Wait for the exit status before you use the text.

- **`--decrypt-files file...`**\
  Write the text of each into a file without the `.gpg` or `.asc` at the end.

- **`--unwrap [file]`**\
  Take only the encryption away, and write the message that was in it as it is, with its signatures. Together with `--decrypt` it goes to standard output, and else to a file without the `.gpg` or `.asc` at the end.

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
  Put the keys of files into the keyring. What does not hold is left out: signatures that are wrong, and subkeys that the main key does not vouch for. A revocation is put to the key that it is about. Everything else in the keyring stays as it is, also what this program does not know. A key is told as imported when the keyring has it. Private keys are kept as well, locked as they were in the file.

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
  Show the keys with a private part. A # behind the first word means that the private part is not here.

- **`--export [name...]`**\
  Write keys, or all of them, to standard output or a file.

- **`--export-secret-keys`**, **`--export-secret-subkeys [name...]`**\
  Write them with their private parts, or with those of the subkeys alone. They are locked with the passphrase that they have, which has to be entered for it.

- **`--export-ssh-key key`**\
  Write the subkey that is for logins as a line for the file `authorized_keys` of ssh. With an exclamation mark behind a fingerprint, it is this key.

- **`--export-secret-ssh-key key`**\
  Write the private part of the same subkey into a file for ssh. It has no passphrase there, and only you can read the file. `ssh-keygen -p` gives it one. The keygrip of a key names it as well.

- **`--delete-keys name...`**\
  Take keys out of the keyring, after a question for each. With `--batch`, this needs `--yes` or a fingerprint.

- **`--delete-secret-keys`**, **`--delete-secret-and-public-keys name...`**\
  Take private keys away, or both parts. Without a copy, nothing that was encrypted to such a key can be read again. With `--batch`, this needs a fingerprint and `--yes`.

### Keys of your own

- **`--quick-generate-key`**, **`--quick-gen-key name [kind [use [end]]]`**\
  Make a key in one step, with a subkey to encrypt. A hyphen stands for what is usual. A certificate that takes the key back is written as well: see [Files](#files).

- **`--generate-key`**, **`--gen-key [file]`**\
  Ask for a name and an address, and make a key. With `--batch`, read a file with lines such as Key-Type: and Name-Real:. With Key-Grip:, a private key that is here already becomes the key.

- **`--full-generate-key`**, **`--full-gen-key`**\
  The same with a question for each choice.

- **`--quick-add-key fingerprint [kind [use [end]]]`**\
  Add a subkey.

- **`--quick-add-adsk fingerprint subkey`**\
  Add a subkey of another key that decrypts. Whatever is encrypted to this key from then on can be read by the owner of the other one as well.

- **`--quick-add-uid key name`**\
  Add a name.

- **`--quick-set-primary-uid key name`**\
  Make this name the one that is shown first.

- **`--quick-revoke-uid key name`**\
  Say that a name is not to be used any more. The last good one stays.

- **`--quick-set-expire fingerprint end [subkey...]`**\
  Set the end of a key, or of the subkeys with these fingerprints. \* means all of them.

- **`--quick-update-pref key`**\
  Write into the key what this program can read, or what `--default-preference-list` has.

- **`--change-passphrase`**, **`--passwd key`**\
  Lock the private parts of a key with another passphrase. The new files are complete and on the disk before the first of them takes its place. If one cannot take it, the command stops there, says of each part whether it has the new passphrase or the old one, and ends with 2. The next change asks for both. A wrong passphrase or a key that is not there is an error, and nothing is changed.

- **`--generate-revocation`**, **`--gen-revoke key`**\
  Make a certificate that takes the key back when somebody imports it.

- **`--generate-designated-revocation`**, **`--desig-revoke key`**\
  The same for the key of another who named yours for that, with the word `addrevoker` of `--edit-key`.

- **`--edit-key name [word...]`**\
  Read words, from the command line and then from the terminal, and change a key: `adduid` and `addkey` add a name and a subkey, `uid` and `key` with a number mark one of them, `revuid`, `revkey`, `deluid`, and `delkey` take back or delete what is marked, `expire` sets an end, `sign` says that the names are right, `tsign` trusts the owner as well to say so of others, as deep and for such addresses as you choose, and `trust` is for you alone (see Trust). `addcardkey` and `keytocard` are for smart cards. `help` lists all of them. Nothing changes until `save`, and `quit` asks whether you want it.

  The addresses that you choose with `tsign` are a limit for the names that this owner signs. Somebody whom the owner makes such an introducer in turn has the limit that the owner sets, or none.

### Smart cards

A card for OpenPGP keeps three private keys, for signatures, for decryption, and for logins. It uses them itself, and never gives them out. The agent speaks with it: see [gpg-agent(1)](gpg-agent.md) for the readers. A PIN is asked for by the agent as well, and a wrong one is never tried a second time, since the card locks itself after three.

- **`--card-status [serial]`**\
  Show the card in the reader, and take notice of its keys. From then on `gpg` asks for the card when it needs one of them.

- **`--edit-card`**, **`--card-edit [word...]`**\
  Read words to change the card: `admin` allows the changes, `generate` makes new keys in the card, `key-attr` sets their kinds, `passwd` changes a PIN, `name`, `login`, and `url` write about the holder, `uif` has a key wait for a touch, `factory-reset` deletes everything, and `help` lists the rest.

- **`--change-pin`**\
  Change a PIN of the card, or unblock it.

### Keys of others

- **`--sign-key key`**\
  Say with a signature that the names on a key are those of its owner. Compare its fingerprint with the owner first: what you sign is taken as good from then on, by you and by who trusts you.

- **`--lsign-key key`**\
  The same for you alone. No export has this signature.

- **`--quick-sign-key`**, **`--quick-lsign-key fingerprint [name...]`**\
  The same in one step without a question, for all names or some.

- **`--quick-revoke-sig key signer [name...]`**\
  Take back what *signer* said of a key.

### Servers

- **`--receive-keys`**, **`--recv-keys key...`**\
  Get keys from a key server by their fingerprints, or by IDs of 16 or 8 digits, which are less safe.

- **`--search-keys word...`**\
  Search a key server for a name or an address, show what it has, and get those that you choose. With `--with-colons`, list them for a program.

- **`--send-keys key...`**\
  Give public keys to a key server. Nobody can take a key back from most of them.

- **`--refresh-keys [key...]`**\
  Get what is new of these keys, or of all: new ends, and revocations. A key that names its own server is asked for there only with `--keyserver-options honor-keyserver-url`.

- **`--fetch-keys address...`**\
  Get keys from web pages with http:// or https:// in front.

- **`--locate-keys name...`**\
  Show keys, and get those of mail addresses that are not here in the ways that `--auto-key-locate` names.

- **`--locate-external-keys name...`**\
  The same, but look for them outside even if they are here.

### Trust

- **`--edit-key name trust`**\
  With the word `trust`, say how far you trust the owner of a key to look closely at the keys of others. A key of your own has the level 5 (ultimate).

- **`--quick-set-ownertrust name level`**\
  The same in one step: `undefined`, `never`, `marginal`, `full`, or `ultimate`.

- **`--export-ownertrust`**\
  Write the levels, one line with a fingerprint and a number for each key.

- **`--import-ownertrust [file]`**\
  Read such lines.

- **`--check-trustdb`**, **`--update-trustdb`**\
  Find out again which keys can be believed. This happens by itself when keys, levels, or the options for them change.

- **`--list-trustdb`**\
  Show each record of the trust database, to find a mistake in it.

- **`--fix-trustdb`**\
  Show the commands that make a damaged one anew.

### Other commands

- **`--list-config [name...]`**\
  List for a program, with `--with-colons`, the algorithms, curves, and hashes that are here.

- **`--list-gcrypt-config`**\
  List what the encryption here is made of.

- **`--rebuild-keydb-caches`**\
  Nothing, since there is no such cache.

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

- **`GPG_TTY`**, **`TERM`**, **`DISPLAY`**\
  Where the agent asks questions.

- **`http_proxy`**\
  A proxy for web pages and servers, if `dirmngr.conf` has honor-http-proxy.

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

- **`~/.gnupg/private-keys-v1.d`**\
  A file for each private key, named by its keygrip. The agent of Debian 13 reads and writes the same files. A new one is complete and on the disk before it has its name, and the old one stays until then.

- **`~/.gnupg/openpgp-revocs.d`**\
  A certificate for each key that you made, which takes it back. Whoever has it can do so. To use it, take away the colon in front of its first hyphens, and import it.

- **`~/.gnupg/gpg.conf`**\
  Options without their two hyphens, one on each line. A number sign begins a comment.

- **`~/.gnupg/dirmngr.conf`**\
  Options for servers in the same form: `keyserver` *server* (several are asked one after the other), `hkp-cacert` *file* (the authorities that count for key servers with hkps and ldaps), `http-proxy` *address*, `honor-http-proxy`, `use-tor`, `no-use-tor`, `disable-ipv4`, `disable-ipv6`, `disable-http` and `disable-ldap` (nobody is asked without TLS, or by LDAP), `ldaptimeout` *seconds*, `connect-timeout` *seconds*, and `resolver-timeout` *seconds* (for the records of a domain). If Tor runs on this machine, everything goes through it without a setting, and records are not asked for. The other options for LDAP, those for the certificates of others, and for the log of dirmngr are read, and there is nothing here that they could change. All others are refused.

- **`~/.gnupg/gpg-agent.conf`**\
  Options for [gpg-agent(1)](gpg-agent.md), such as the time for which it remembers a passphrase.

Several programs can change a keyring at the same time. Each waits for the others, and writes a new file that takes the place of the old one when it is complete, with the same owner, group, and mode.

## Limits

- New keys are RSA, or on the curves ed25519, cv25519, NIST, and brainpool. Keys of DSA, ElGamal, secp256k1, Ed448, and X448 are not made. The ciphers Twofish, Blowfish, and IDEA are missing.
- With a passphrase from `--passphrase-file`, `--passphrase-fd`, or `--passphrase`, `gpg` works on the files of the private keys itself, and the agent is not asked. It does so too where the program gpg-agent is missing. Then it asks for each passphrase on the terminal, and remembers none. If your key wants you to agree to each use, as [gpg-agent(1)](gpg-agent.md) describes, it asks for that as well.
- Some calls are refused where the result could mislead: a clear text with a line of more than 19,993 bytes, `--not-dash-escaped` with a line that begins with five hyphens, a signature that would end before it is made, and `-b` together with `-e`.
- `gpg` asks servers itself, without a program dirmngr.
- Where a key came from is not kept, so `--with-key-origin` and two fields of `--with-colons` are empty.
- Keys are RSA (1024 to 16384 bits for a check), DSA, ECDSA on the NIST curves, brainpool, and secp256k1, Ed25519, and Ed448. Signatures of version 6, and by the algorithms that RFC 9580 has added, are not checked, as in Debian 13.
- The `tofu` models of trust are missing, as are `--server`, photo IDs in a viewer, and commands in gpg.conf.
- An import leaves out signatures that are wrong, also those of others, and counts what is left.
- Control characters in a name, bytes that are no text, and characters that turn the direction of a line around are shown as \\x and digits. Other names are shown in UTF-8 in every locale.
- Messages that only help to debug the original are missing, and what `--edit-key` and `--edit-card` say is in words of our own.

## Related

[gpg-agent(1)](gpg-agent.md), [gpgconf(1)](gpgconf.md), [pinentry(1)](pinentry.md), [gpgv(1)](gpgv.md), [curl(1)](curl.md), [sha256sum(1)](sha256sum.md), [openssl(1)](openssl.md), [ssh-keygen(1)](ssh-keygen.md)

[Manual page](../../userland/man/pages/man1/gpg.1) · [All commands](README.md)
