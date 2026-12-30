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
| `packets-*` | Messages with a second text, a wrong digest or key ID in front, packets that are cut, and deep compression |
| `about-*`, `weak-*`, `kind-*`, `ignore-time` | Remarks, expiry, times in the future, rejected hashes, and the kinds of keys that are asked for |
| `no-*`, `bogus`, `empty`, `sealed`, `a-key` | Mistakes, and files that are something else |

Every signature that must not count is judged as the reference does, by its exit status, its messages, and its
status lines.

`help`, `version`, `key-form-evil`, `key-form-evil2`, and `packets-crc` are written by hand, and `golden/ORACLE` says why.
Names are escaped as in every command here, and the text of a message goes out before its end is known.
