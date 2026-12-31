# rsync-ssl cases

The reference is rsync-ssl of rsync 3.5.0 from Debian 13
([rsync-ssl(1)](https://download.samba.org/pub/rsync/rsync-ssl.1)). The files, and the scripts that stand for a daemon, are those of
[rsync's suite](../../rsync/suite/README.md).

| Cases | What they hold |
| --- | --- |
| `asks-default-port`, `pull` | Which port and host the program for the connection gets, and a copy through one that the user names |
| `no-daemon`, `wrong-type`, `version` | Written by hand: arguments that do not fit, and the version |

TLS itself, and a server that nobody vouches for, are in `../tests/tls.rs`.
