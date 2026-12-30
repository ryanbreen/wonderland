# ncdu cases

The reference is ncdu 1.22 of Debian 13. Every case that a terminal shows was captured from it on a
pseudoterminal, with the colors of each cell, by `tools/bcapture`.

Most cases show an export, because the sizes on a disk are different on each file system. The fixture `exports`
has four: `project.json` has one of each kind of item, among them files with several names, folders that could not
be read, and what was left out, `many.json` has more than fits a screen, `names.json` has long names, wide
characters, and control characters, and `sorts.json` has numbers in names. The cases that read or delete a real
folder use `folder` and show the length of files.

| Cases | What they hold |
| --- | --- |
| `start`, `columns`, `si`, `graphs`, `half`, `eighth`, `dark`, `dark-bg`, `names`, `small` | The list, cell by cell, with its columns, bars, colors, and sizes from 10x50 to 30x100 |
| `folders`, `moves`, `sorts`, `sort-*`, `no-natural-sort`, `apparent`, `hidden`, `hide-hidden` | The keys that move, sort, and hide, and the options for them |
| `links`, `info` | The window about an item, and the other names of a file |
| `imported`, `read-only`, `confirm-quit`, `shell` | What is allowed and what is not, and the shell |
| `scan`, `exclude`, `exclude-caches`, `shell-tag` | A folder that is read, with what is left out, also when it is read again |
| `delete-*`, `shell-new-file` | Files, folders, links, the answers, and what is left in the folder and beside it |
| `export`, `export-*` | An export, byte by byte but for its time, and a file that stays when one fails |
| `settings`, `settings-mistake`, `says-*` | The file with options, and the messages for mistakes |
| `help`, `version`, `help-window`, `says-folder`, `says-import`, `says-bad-export`, `says-dumb` | Our own words and exit statuses |

The unit tests in `src/remove.rs` hold what no recording can: a folder that turns into a link or another folder
before it is deleted, a file that comes later, and trees that are deeper than folders can be open. Those in
`src/refresh.rs` read folders again that others have changed. `tests/terminal.py` runs the program on a terminal of
its own, for exports that are stopped, that go over their own input, and whose standard output is a file. The other
differences from the reference are under NOTES and LIMITS in [ncdu(1)](../../../docs/commands/ncdu.md).
