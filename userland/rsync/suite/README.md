# rsync cases

The reference is rsync 3.5.0 from Debian 13
([rsync(1)](https://download.samba.org/pub/rsync/rsync.1)). The table lists what holds which part.

| Cases | What they hold |
| --- | --- |
| `contents`, `folder`, `update`, `delete`, `dry-run`, `several`, `skipped` | Copies on one computer, the slash behind a source, and what `-i` prints |
| `verbose`, `stats`, `format`, `list*` | The other forms of output |
| `push`, `pull*`, `iconv`, `list-from-there`, `protocol-29` | Copies through a remote shell, in both directions |
| `asks` | The command that starts the other end, with the quotes for its shell |
| `checksum`, `size-only`, `ignore-times`, `newer`, `window`, `existing`, `ignore-existing`, `sizes` | Which files are copied |
| `exclude`, `only-photos`, `folder-rules`, `delete-excluded`, `rule-files`, `cvs`, `files-from`, `max-delete` | Filter rules, and what is deleted |
| `links`, `follow`, `safe-links`, `unsafe-links`, `keep-dirlinks`, `munge`, `chmod`, `executable`, `relative` | Links, modes, and paths |
| `backup*`, `link-dest`, `compare-dest`, `move` | What a backup needs |
| `inplace`, `append*`, `partial-dir`, `delay`, `make-path` | How files are written |
| `missing*`, `no-*`, `delete-without-r`, `unknown`, `two-hosts` | Mistakes |
| `daemon-modules*`, `daemon-files`, `daemon-pull*`, `daemon-push`, `daemon-early-input` | The list of modules, a listing, and copies in both directions, with what a daemon says ahead of them |
| `daemon-password*` | Where a password comes from, and who may read its file. The answer that crosses is in the file `asked` |
| `daemon-reach*` | A daemon that a remote shell starts, and which user goes to whom |
| `daemon-space` | A space ahead of the name of the module, at which a daemon would begin another path |
| `daemon-unknown`, `daemon-full`, `daemon-noise`, `daemon-gone`, `daemon-leaves`, `daemon-silent`, `daemon-refused`, `two-daemons`, `contimeout-ssh` | A daemon that refuses, that is none, or that stops, and mistakes |
| `daemon-socket*`, `daemon-sockopts`, `daemon-proxy*` | TCP, IPv6, the options of the socket, and a web proxy |
| `debug-*`, `copy-as-unknown` | What `--debug` says of the sender and of what is deleted, how it is turned off, and names that nobody has |
| `batch-write`, `batch-only`, `batch-push`, `batch-dry`, `batch-no-place` | What a run that writes a batch does. A test of the program `rsync` looks at the script, since the path of the program stands in it |
| `batch-read*`, `batch-both` | Reading the files `made` and `made-29`, which the reference wrote |
| `served-*` | rsync as the daemon: the list, copies in both directions, and one or more cases for each parameter of rsyncd.conf(5) that an ordinary user can try |
| `batch-read-text`, `version` | Written by hand: a file that is no batch, and the version |

The other computer is the script `over` of the fixtures, which stands for ssh and runs the command that
it gets on this one. So both ends are the reference in a capture, and ours in a replay. How ours talks to
the reference is in [the description of the protocol](../../../docs/rsync-protocol.md), whose recordings
the tests of `bu-rsync` read.

The daemon is the script `module`. It says a daemon's lines, puts the client's in the file `asked`, and then starts the
other end as a daemon does. `RSYNC_CONNECT_PROG` or the script `reach` puts it in the place of a connection. So the cases with it are the same on
every system, and no port is needed. A real daemon would have to run as a service beside the replay, which only Linux
could give it. The cases that need TCP talk to a peer of the runner's, which only tells its modules.

In the `served-*` cases the program is the daemon as well. The script `serve` of their fixture writes the rsyncd.conf of the case and starts
`rsync --server --daemon`, which `RSYNC_CONNECT_PROG` connects to the client. So the reference's client talks to the reference's
daemon in a capture, and ours to ours in a replay. Some are written by hand: the reference's client can lose the end of a refusal when the daemon is gone
already, ours tells of files that failed with the status 23 also over such a connection, and of `--max-delete` with 25, and ours names a wrong line of rsyncd.conf at
the start. `served-list-status` is the daemon alone, so that the status is its own. `served-rules-delete`, `served-rules-direct`, `served-rules-broken`, `served-two-modules`,
`served-chmod-in-linked`, and `served-refuse-parts` hold what our rsyncd.conf(5) promises.

The port, the log, the file with the process ID, and the places of `max connections` are in `../tests/serve.rs`. What only root can try, such as
`use chroot`, `uid`, `gid`, `name converter`, and `fake super`, was tried by random copies through both daemons (E50 of the description).

`{time}` stands for the numbers in `verbose` and `stats` that are others in each run: the speed, and the bytes that
crossed, which depend on how many frames they were put in.
