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
| `daemon`, `batch`, `version` | Written by hand: what this rsync does not have, and its version |

The other computer is the script `over` of the fixtures, which stands for ssh and runs the command that
it gets on this one. So both ends are the reference in a capture, and ours in a replay. How ours talks to
the reference is in [the description of the protocol](../../../docs/rsync-protocol.md), whose recordings
the tests of `bu-rsync` read.

`{time}` stands for the numbers in `verbose` and `stats` that are others in each run: the speed, and the bytes that
crossed, which depend on how many frames they were put in.
