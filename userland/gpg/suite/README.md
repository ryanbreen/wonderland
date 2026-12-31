# gpg cases

The reference is gpg 2.4.7 from Debian 13. The keys and signatures are our own, as in
[gpgv's suite](../../gpgv/suite/README.md). `h`, `t`, `p`, `c`, `w`, and `e` in the fixtures are folders for
`GNUPGHOME`: with all the keys, with owners who are trusted, with a keyring of the older form, with a
`gpg.conf`, with keys that vouch for the names of others, and without anything. `v` has keys with trust signatures, some of
them for the names of one domain alone. `s` has private keys that were made for
these cases alone, by Debian's program: they are no secrets, and the passphrase of the one that has one is "horse".

| Cases | What they hold |
| --- | --- |
| `dearmor*`, `enarmor*` | Text into bytes and back, with headers, text around it, a wrong checksum, and files that are there |
| `packets-*` | `--list-packets` of keys, signatures, messages, and single subpackets |
| `show-*`, `colons-*`, `form-*`, `odd-*`, `binding-*`, `usage-*` | `--show-keys` of good, expired, revoked, damaged, and forged keys, for people and for programs |
| `list*`, `find-*`, `id-*`, `fingerprint*`, `check-sigs*`, `keygrip`, `unusable` | Keys in a keyring, the ways to name them, and who signed them |
| `import*` | What is taken from a key and what is not, its messages, options, filters, and revocations |
| `export*`, `delete*` | Keys out of the keyring |
| `trust-*`, `owner-*`, `check-trust*` | What follows from the trust in owners |
| `verify*`, `signer*` | Signatures in files of their own, by every kind of key, with what a person and a script is told |
| `decrypt*`, `message-*`, `guess-*` | Messages that are signed, cut, compressed, or not signed at all |
| `text-around`, `text-message-around`, `text-two-clear`, `part-*`, `dearmor-cut*` | Text around a message, and input that is cut or damaged, with the file that is there afterwards |
| `said-*` | Signatures that a message names and does not have, has too many of, or in another order, bad ones beside good ones, one that names two keys, and what stands behind it: plain, compressed, encrypted, and clear-signed |
| `most-*` | A text that is as long as `--max-output` allows, and one that is longer |
| `dry-run-*` | Files that stay as they are |
| `digest*`, `config-*`, `bogus`, `two-commands`, `no-value` | Digests, settings, and mistakes |
| `word-*` | Messages with a passphrase: opened, made, cut, damaged, and with a wrong word |
| `own-*`, `import-private`, `list-secret` | Private keys listed, given out, taken in, and deleted |
| `quick-*`, `change-word-*` | Keys that are changed and signed by a script, and a passphrase that is not changed |
| `seal*` | What a script is told when a message is encrypted, and for whom it is refused |
| `open-*`, `decrypt-sealed` | Messages to a key, to several, to one that is not named, damaged, and for somebody else |
| `sign-*` | Signatures at a time that stands still, byte for byte, and keys that may not sign |
| `vouch*` | What follows from trust signatures, with other numbers, and with another model of trust |
| `trustdb-*` | The records of the trust database |
| `subpackets*` | The parts of a signature in a listing |
| `unwrap*` | Messages without their encryption |
| `make-by-grip*` | A key from a private one that is there already, or is not |
| `card-status-none`, `quick-add-adsk-none` | Commands for a card and for a subkey that are not there |
| `algorithms`, `import-nothing`, `show-nothing` | What a script is told of the algorithms, and of empty input |
| `refused-*` | What needs a server where none may be asked |

A new key and a message have random numbers in them, so that no two are the same. The cases hold what
is said about these. What they are is checked by `tests/keys.rs`, `tests/message.rs`, and `tests/signatures.rs`.

Smart cards are in `tests/agent.rs`, with the card of `crates/bu-testcard`, a program that was written from the same specifications and
shares no code with what it tests. Key servers are in `tests/servers.rs`, where a thread of the test is the server.

A case has one command. What stays in a keyring from one command to the next, with several programs at once, is in
`tests/keyring.rs`, with what files have that this program does not know, and damaged input by the million in `crates/bu-pgp/tests/damaged.rs`.

`golden/ORACLE` gives the reason for each case that is written by hand. Besides the refusals, the help, and the version,
these are names, which are escaped as in every command here, listings of keys with revocations by others,
messages on the way of which there are fewer here, and what this program decides itself: a key that was revoked is no success, text outside
of a message is told, an input that is cut is no success and leaves no file, a signature
that a message names and does not have is no success, one that names two keys is bad, packets behind a compressed message are none either, a passphrase
of a key that is not there cannot be changed, and no other keyring is written in place of
the one that was asked for. A question that nobody can answer is an error before anything is touched, and notes for a
person go to standard error. Listings of forged keys leave the messages out
with `--log-file /dev/null` for the same reason.
