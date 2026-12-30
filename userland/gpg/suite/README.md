# gpg cases

The reference is gpg 2.4.7 from Debian 13. The keys and signatures are our own, as in
[gpgv's suite](../../gpgv/suite/README.md). `h`, `t`, `p`, `c`, `w`, and `e` in the fixtures are folders for
`GNUPGHOME`: with all the keys, with owners who are trusted, with a keyring of the older form, with a
`gpg.conf`, with keys that vouch for the names of others, and without anything.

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
| `dry-run-*` | Files that stay as they are |
| `digest*`, `config-*`, `bogus`, `two-commands`, `no-value` | Digests, settings, and mistakes |
| `refused-*`, `decrypt-sealed`, `import-private`, `list-secret` | What needs a private key or a server |

A case has one command. What stays in a keyring from one command to the next, with several programs at once, is in
`tests/keyring.rs`, with what files have that this program does not know, and damaged input by the million in `crates/bu-pgp/tests/damaged.rs`.

`golden/ORACLE` gives the reason for each case that is written by hand. Besides the refusals, the help, and the version,
these are names, which are escaped as in every command here, listings of keys with revocations by others,
messages on the way of which there are fewer here, and what is stricter here: a key that was revoked is no success, text outside
of a message is told, an input that is cut is no success and leaves no file, and no other keyring is written in place of
the one that was asked for. Listings of forged keys leave the messages out
with `--log-file /dev/null` for the same reason.
