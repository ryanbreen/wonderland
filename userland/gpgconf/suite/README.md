# gpgconf cases

The reference is gpgconf 2.4.7 from Debian 13. Most of what gpgconf prints names places of the machine that it runs on, or
has descriptions, which are our own. Those cases are written by hand, and `golden/ORACLE` says so.

| Cases | What they hold |
| --- | --- |
| `programs`, `folders`, `folder*`, `no-sockets` | The programs, their folders, and their sockets |
| `dry`, `locks` | A change that is only tried, and a lock that is not there |
| `kill-*`, `no-*`, `bogus` | What goes wrong |

That a change keeps the other lines of a file, and that a file which a program refuses is never put in place, is in
the unit tests of `src/file.rs` and in `side_by_side.py` of [gpg-agent's suite](../../gpg-agent/suite/README.md).
