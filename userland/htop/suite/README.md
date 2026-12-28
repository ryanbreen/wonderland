# htop cases

The reference is htop 3.4.1 of Debian 13. Every case that a terminal shows was
captured from it on a pseudoterminal, with the colors of each cell, by
`tools/bcapture`.

The processes are made up. A fixture has a `proc`, a `sys`, and an `etc/passwd`,
and `HTOP_ROOT` names the directory that holds them. That variable is ours: for
the reference, bcapture mounts the same files over the container's. The owner of
`proc/self` is the user who looks, whose processes are not shaded.
Each fixture has a few processes that a user has on a server: `desk` is
the usual one, with a Java program and its threads, PostgreSQL, sshd, an editor,
a stopped and a waiting process, and four kernel threads. `names` has command lines that are long,
empty, or strange, `numbers` has values at the edges of each column, `many` has 64
processors, and `words` has UTF-8, bytes that are no UTF-8, and wide characters.

| Cases | What they hold |
| --- | --- |
| `start`, `wide`, `names`, `numbers`, `processors`, `small`, `resize`, `words`, `bytes`, `no-color` | The first screen, cell by cell, in sizes from 20x5 to 160x40, in UTF-8 and the C locale |
| `upgraded` | Programs and libraries that were replaced while they run |
| `file-*`, `columns`, `graphics` | An htoprc that the reference wrote, one of an old version, one with other meters, and columns that Main does not have |
| `moves`, `sideways`, `digits`, `follow`, `tabs` | The keys that move the bar, and the tabs of screens |
| `search`, `filter`, `tree`, `sort-*`, `tag`, `user-menu`, `threads`, `paths`, `pause`, `no-meters` | The keys that choose and arrange processes |
| `kill-menu`, `environment`, `command`, `trace` | The signals, and the screens about one process |
| `setup-*` | The setup screen, and the htoprc that it leaves, byte by byte |
| `mouse` | Titles, rows, the wheel, the function bar, and the tabs |
| `option-*`, `runs`, `says-*` | The command line, with its messages and exit statuses |
| `help`, `version`, `keys`, `says-dumb` | Our own words, written by hand |

No case sends a signal or changes a priority: what acts on a process is off with
`HTOP_ROOT`, because an ID of a fixture can be that of a process of the machine. On macOS and FreeBSD, `kill-menu` is left out: their
signals have other numbers.

htop does some things in another way than the reference, on purpose. They are
under LIMITS in [htop(1)](../../../docs/commands/htop.md). No golden holds one of them. Where the reference
shows a new order only at its next refresh, a case sends Ctrl-L before it looks.
