# vi's cases

Capture with `bcapture --linux` and the PTY driver that
[bcapture's guide](../../../tools/bcapture/README.md) describes. VIMINIT selects Vim's
multi-level undo for the reference. Each case ends with a command line, which gives the
cursor a known place.

[`../tests/keys.tsv`](../tests/keys.tsv) holds thousands of commands with what Vim leaves:
the text, the cursor, and the register. `cargo test -p vi` compares them all.
[`../tests/keys.py`](../tests/keys.py) records them, and its `--all` option records every
combination of operator, motion, count, and place.
[`../tests/typed.tsv`](../tests/typed.tsv) has the cases with texts of their own, among them
patterns, :s, :g, :sort, mappings, macros, gq, and the marks that a command leaves. keys.py
lists the few commands that vi answers differently on purpose, and vi's manual page names them.

The cases `script-language`, `script-functions`, and `script-changes` run `run.vim` of the fixture `language`, which
works out each line of a text, an expression or some commands, and writes what it gives or its
error. The texts have the lines on which vi and Vim agree. What differs is in the manual page
vimscript(5), under Limits. `script-changes` has locks, slices, values that change while something walks
over them, deferred calls, `:finally`, `:sandbox`, and wrong flags, and `script-folders` the folders of
other windows and pages. [`../tests/scripts.py`](../tests/scripts.py) makes random programs of the
script language, runs them in Vim and in vi, and shows where they differ. They have all of these too.

The cases that start with `vim9-` run `run.vim` of the fixture `vim9`: 1,326 scripts in Vim9 script and beside it, each in a
folder of its own and some with files that they import, whose output and errors `out` has: values and built-in functions, functions and
types, commands, classes, files that import one another, and mistakes with the number of their error. They have the scripts on which vi
and Vim agree when one process runs them all.

The cases that start with `plugins-` run a file of the fixtures `events`, `completing`, and `scripted-` with a kind after the start of the editor, which
notes what functions, events, options, and commands for plug-ins give. Those that start with `start-` have folders of settings in the fixture `start`, with `plugin`,
`after`, `ftplugin`, `indent`, `autoload`, and `pack`, and note which files run, in what order, and with what options. No file of a plug-in
that somebody else wrote is in them.

The cases of `lists-`, `syntax-`, `beside-` (signs and spelling), `comparing-`, `sessions-`, `jobs-`, `terminals-`, `popups-`,
`properties-`, `changes-`, `preview-`, `include-`, `menus-`, `selection-`, `keymaps-`, `lisp-`, `words-` (completion), and
`further-` note what the commands and functions of each part give, in the same way. The
programs that those of `jobs-` and `terminals-` start are cat, sleep, printf, and the shell. The menus, keymaps, and lists of words are
ours, and Vim starts without its plug-ins where a case is about them.

Those of `errors-` (lists of errors, `errorformat`, and `:compiler`), `buffers-`, `windows-`, `tabs-` (tab stops), `filling-`
(`formatoptions`), `synstack-`, `typing-` (completion, abbreviations, and where the cursor goes), and `select-`
(Select mode, and a cursor after the end of a line) do the same. No program runs in them: the lists come from files and
from texts.

[`../tests/windows.tsv`](../tests/windows.tsv) has the sizes of windows after random commands, which
[`../tests/windows.py`](../tests/windows.py) records. It names the few cases that are left out.

These cases have expectations that Vim did not give:

- `recover-edit` recovers an insertion that `:preserve` saved. vi and Vim keep such edits
  in formats of their own, so vi's file cannot be compared.
- `hangup` and `term` send a signal. Vim leaves the terminal in its editing mode, and vi
  restores the mode it found. The screen, the mode while it runs, and the status are Vim's.

vi keeps an automatic copy of a file from its first change on, and adds each change to it before
it draws the screen. The copy goes to the disk after `updatecount` keys, and when nothing was
typed for `updatetime`. It has all of the text, or for a file over 1 MiB the name, the size, and
the time of the file and what is another in the text, so that a change takes no longer in a long
file. When the changes take much more room than a new copy, vi writes one under a name that ends in
`.new`, which `-r` reads only if all of it is there, and gives it the name of the old one once it is whole and on the
disk. vi writes a copy of all of the text on `:preserve`, on a signal that ends it, and before it
writes over the file that a copy needs, and removes the copy when it leaves normally.
[`journal.rs`](../../crates/bu-lines/src/journal.rs) describes the format.

## Other tests

`sh userland/vi/tests/recovery.sh` runs on macOS from the root of the checkout, after a
debug build of ex and vi. It covers the startup files and recovery.

`python3 userland/vi/tests/kill.py VI` stops vi with SIGKILL in the middle of an insertion,
between commands, and at other moments, in a small file and in one of 3 MB, and compares what
`-r` brings back. Then it stops vi at 200 moments while the copy of a file of 1.5 MB is written
again. recovery.sh runs it, and it runs in a Linux container too. Killed with 1, 199,
200, and 201 typed characters after 0, 3, 5, and 10 seconds, Vim 9.1.1230 brings back what was
typed up to 200 characters before, or all of it after 4 seconds without a key. vi brings back
all of it each time.

`full-disk.sh`, `interrupt.sh`, `question.sh`, and `shell.sh` run in a Linux container. Build vi and the PTY
driver for it, and give each script a fresh `/work`, for example:

```sh
bin="$PWD/userland/target/aarch64-unknown-linux-musl/debug"
docker run --rm --network none --read-only \
  --tmpfs /work:size=4096 --tmpfs /copies:size=8192,mode=700 \
  -v "$bin/vi:/editor:ro" -v "$bin/examples/bcapture-pty:/pty:ro" \
  -v "$PWD/userland/vi/tests/full-disk.sh:/case:ro" debian:trixie-slim /bin/sh /case
```

`question.sh` holds the question that ex asks on a terminal before it
writes over a file that another program changed.
Leave out `/copies` and `size=4096` for the others, and give `question.sh` a `--tmpfs /tmp`. `full-disk.sh` needs a disk of one page, and
one of two pages for the copies.
