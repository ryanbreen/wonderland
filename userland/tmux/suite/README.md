# tmux cases

The reference is tmux 3.5a of Debian 13. `tools/bcapture` captured every case
from it but six. `version`, `help`, and `bad-flag` hold our own words, and in
`control-pipe`, `failed-save`, and `menu-value` ours does something else on
purpose.

Each case starts its own server on the socket `s` in the folder of the case,
with the configuration file `conf` of its fixture, and ends that server too.
Windows run `cat`, so that they hold what the case types and no prompt of a
shell, and the status line shows no clock and no host name. `assume-paste-time`
is 0, because keys that come at once would count as pasted.

| Cases | What they hold |
| --- | --- |
| `sessions`, `session-exists`, `grouped`, `windows`, `panes`, `zoomed-split`, `layouts`, `layout-names`, `layout-text`, `layout-given`, `resizing`, `grouped-windows` | Sessions, windows, and panes that a script makes, moves, joins, and sizes, and what a group of sessions refuses |
| `targets`, `offsets`, `exact`, `unknown-target`, `no-target`, `no-server`, `mistakes`, `refusals`, `unknown`, `bad-flag`, `failed-save` | How a target is found, and each message and exit status when it is not |
| `capture`, `history`, `narrower`, `modes` | What a program wrote, read back with its colors, from the history, and after a new width |
| `send-keys`, `synchronize`, `respawn`, `pipe-pane`, `wait-for`, `shell`, `environment` | Scripts that type, wait, and look at how a program ended |
| `buffers`, `show-buffer`, `formats`, `filters` | Paste buffers, and formats with their conditions, sums, and cuts |
| `options-global`, `options-window`, `options`, `keys`, `keys-notes`, `keys-bound`, `commands` | Every option with its first value, every key, and every command |
| `config`, `config-errors`, `config-mistakes`, `hooks` | Configuration files with `%if`, braces, and mistakes, and hooks |
| `first`, `split`, `window-keys`, `smaller`, `wide`, `alternate`, `drawing`, `old-terminal` | The screen, cell by cell with its styles |
| `list-tree`, `list-buffers`, `prompt`, `confirm`, `menu`, `menu-value`, `popup`, `popup-menu`, `display-panes`, `messages`, `keys-screen` | What opens over the panes or below them |
| `copy-emacs`, `copy-vi`, `copy-keys`, `search`, `mouse`, `mouse-buttons`, `mouse-select`, `menu-low`, `mouse-copy`, `paste`, `repeat` | Copying, searching, and the mouse |
| `styled`, `status-lines`, `bell` | A status line that a user made, and what it says about windows |
| `control`, `control-windows`, `control-output`, `control-sizes`, `control-clients`, `control-reports`, `control-terminal` | Control mode: the answers, what is told without being asked, what panes write, sizes, more than one client, `refresh-client -B`, and `-CC` on a terminal |
| `control-waits`, `control-pipe`, `control-false`, `control-closes`, `control-window-size`, `control-ignore-size`, `control-detach` | Commands of control mode that wait, a pipe that nobody writes to, text that looks like the protocol, windows that go from one of several places, `window-size` with two clients, and with one that has `ignore-size`, and what still runs after `detach-client` |
| `formats-told`, `capture-pending`, `access`, `logs`, `customize` | `display-message -v`, what a program began and has not ended, who else may come in, the files of `-v`, and `customize-mode` without its descriptions, which are our own words |
| `ends`, `detach`, `dumb`, `version`, `short-version`, `help` | How a client ends, and what tmux says about itself |

The tests in [`../tests`](../tests) hold what a case cannot: how a terminal is
after each end of a client (`ends`), a random client of control mode (`lines`),
random output whose picture is compared with a full redraw (`drawing`), and the
editor of a buffer and a second user (`attached`, which needs root for the
latter), also one who has put a server where the client looks. `STEPS` and `SEED` make the random ones longer or different.

A screen is looked at only after the text that is drawn last is there, because
the server draws when it can and not once for each key.

The cases of control mode, and some others, have a limit of their own, because their scripts wait
after each line for what tmux says to it. It is 20 seconds, and the longest of these takes 7 on a Mac with
nothing else to do. `control-sizes` and `control-window-size` have 60, because they start the most programs
while they wait, 3 and 10 seconds in all.

tmux does some things in another way than the reference, on purpose. They are
under NOTES and LIMITS in [tmux(1)](../../../docs/commands/tmux.md). No golden
from the reference holds one of them.
