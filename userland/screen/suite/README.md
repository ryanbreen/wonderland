# screen cases

The reference is screen 4.9.1 of Debian 13. `tools/bcapture` captured every
case from it but three: `version`, `help`, and `bad-option` hold our own words.

Each case has its own folder of sockets, `s` in the folder of the case, and
ends its sessions. `SYSSCREENRC` names no file, so `/etc/screenrc` does not
count, and each configuration turns flow control off: this screen looks for
`^S` and `^Q` itself, where the original leaves them to the terminal, whose
settings each screen of a case holds. Windows run `cat` or a script, so that
no prompt of a shell is in them, and the status line shows no clock.

| Cases | What they hold |
| --- | --- |
| `no-sessions`, `nothing-to-detach`, `nothing-to-command`, `nothing-to-resume`, `no-terminal`, `open-folder`, `dead`, `version`, `help`, `bad-option` | Messages and exit statuses without a session, with a dead one, and with a folder that others can read |
| `sessions`, `resume`, `take`, `resume-or-start`, `settings`, `within`, `ends` | Sessions that are listed, named in part, detached, taken over, and used from within, and the settings that their windows take from the terminal |
| `windows`, `title-and-number`, `window-list`, `select`, `kill`, `info`, `titles`, `activity`, `start-windows` | Windows, their numbers and titles, and what is told about them |
| `split`, `layouts`, `smaller`, `own-size`, `help-window` | Regions, layouts, another size of the terminal or of a window alone, and the pages of keys |
| `drawing`, `wide`, `answers`, `alternate`, `no-alternate` | What programs draw and ask, cell by cell with its styles |
| `copy`, `copy-moves`, `copy-search`, `buffers`, `registers`, `hardcopy` | Copy mode, registers, each way to write and read the paste buffer, and what is written to files |
| `status-line`, `caption`, `backtick`, `own-keys`, `mistakes`, `rc-mistake` | Configuration files, with mistakes in them |
| `encodings`, `line` | Programs with 19 encodings and what is typed for some of them, and a window for a line with its breaks. The line is the terminal of another window, so each of the two shows what is typed in the other |
| `query`, `stuff`, `eval`, `log`, `exec`, `at-and-swap`, `sharing` | Scripts that command a session, logs, filters, and users |

A screen is looked at only after the text that is drawn last is there, because
the server draws when it can and not once for each key.

`registers` and `own-size` have a limit of 20 seconds of their own. Their scripts give a session one
command after another, each through a program that waits for its answer. That takes 4 seconds on a Mac
with nothing else to do.

The tests in [`../tests`](../tests) and in the server hold what a case cannot: how
a terminal is after each end of a client, random output whose picture is
compared with a full redraw, and what a second user sees and may do.

This screen does some things in another way than the reference, on purpose. They
are under NOTES and LIMITS in [screen(1)](../../../docs/commands/screen.md). No
golden from the reference holds one of them.
