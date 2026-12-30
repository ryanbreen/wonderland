# gpgv cases

The reference is gpgv 2.4.7 from Debian 13. The keys and signatures are our own: Debian's gpg made
them for these cases, and a script that writes packets by [RFC 9580](https://www.rfc-editor.org/rfc/rfc9580)
made the ones that no program makes. Nobody uses the keys anywhere else.

| Cases | What they hold |
| --- | --- |
| `key-*`, `hash-*` | A signature by each kind of key, with each hash, and by keys and subkeys that expired or were revoked |
| `wrong-*`, `both*`, `two-files`, `text`, `armor` | The wrong file or key, two signatures at once, and data in two files |
| `message-*`, `output*`, `stdin-*` | Messages that are signed inside, plain, compressed, or in clear text, and where their text goes |
| `sig-*`, `sub-*` | Signatures with a damaged or forged part, of other kinds and versions, and with each kind of subpacket, critical ones among them |
| `binding-*` | Subkeys that the main key does not vouch for, or that do not vouch for it, in every way |
| `usage-*`, `key-form-*` | Keys that say in several places what they are for and when they end, names that are forged, and revocations by others |
| `clear-*` | Text before, between, and after the signed part, forged headers, escaped lines, and white space at the ends of lines |
| `text-*` | Text whose lines end in every way or are very long, and text in front of a message or behind it |
| `part-*` | Messages without their end, with a wrong or missing checksum, or with more behind them, and whether the file with the text is there afterwards |
| `packets-*` | Messages with a second text, a wrong digest or key ID in front, packets that are cut, and deep compression |
| `said-*` | Signatures that a message names and does not have, has too many of, or in another order, a bad one beside a good one, one that names two keys, and what stands behind it |
| `about-*`, `weak-*`, `kind-*`, `ignore-time` | Remarks, expiry, times in the future, rejected hashes, and the kinds of keys that are asked for |
| `no-*`, `bogus`, `empty`, `sealed`, `a-key` | Mistakes, and files that are something else |

Every signature that must not count is judged by the exit status, the messages, and the status lines.

`golden/ORACLE` gives the reason for each case that is written by hand. Besides the help and the version, these are
names, which are escaped as in every command here, and what this program decides itself: a key that was revoked is no success, every
byte of a text counts, text outside of a message is told, an input that is cut leaves no file, a signature that a message names has to be there, one that names two keys is bad, and
packets behind a compressed message are no success. In a few cases the lines about what is wrong differ.
