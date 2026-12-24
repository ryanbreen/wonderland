# less option inventory

The reference is Debian less 668-1. The image digest and package revision
are in [golden/ORACLE](golden/ORACLE). The inventory uses the top-level
entries in [less(1) 668, OPTIONS](https://manpages.debian.org/trixie/less/less.1.en.html#OPTIONS).
Short and long spellings on the same entry count once. The two daily
commands `+G` and `+F` share the single initial-command entry in the full
list. The end-of-options delimiter has its own entry and a dash-leading
operand in the files case.

Of the 90 entries, the 81 below cover interactive paging. Help and version are outside the count.
The other seven are missing: pipe logging (`-o`, `-O`), saved marks (`--save-marks`), warnings about the
preprocessor (`--show-preproc-errors`), and the mouse (`--mouse`, `--MOUSE`, `--wheel-lines`). less says so and
goes on. The manual cases mouse, reverse-mouse, and wheel record that. The compiled-keys case loads the binary
format observed with lesskey 668 through bcapture.

[less(1)](../../man/pages/man1/less.1) lists what else is missing under LIMITS. Our page for `h` is in our own
words, so no case shows it. The case help-files opens other files from it. After `:e` there, the original
counts its page as one of the files, and goes back to it with `:p`. Ours does not.

The tables link options to scripted steps in [manifest.json](manifest.json).
The screen, cursor, terminal attributes and exit results come from
`bcapture --linux` running those steps. Some options affect terminal output
sequences, buffer policy or future input. Their screen cases exercise them
in combination. They do not measure memory use or terminal traffic. In
particular the follow-name case changes the interrupt key on a static
file, and pipe-close uses a finite input. The [host PTY cases](../tests/pager.py)
also replace a followed file with another of the same length and check
non-UTF-8 bytes in the initial search, prompt and file name.

## Commands and mistakes

| What | Cases |
| --- | --- |
| Changing and showing options with `-`, `--`, `_`, `__`, `-+`, and `-!` | option-letters, option-values, option-names, option-search, option-faults |
| Options that are not there, or whose value is wrong | option-unknown, option-width, option-number, option-missing, option-notice |
| An option after the first file | operands |
| Key files with mistakes, and the names of their actions | keys-fault, keys-content, keys-absent, lesskey, compiled-file, keys-actions |
| Moving by percent, past the end, and with other names of the keys | percent, beyond, more-names |
| `=`, `:f`, and `^G` | info |
| Marks, in other files too | marks |
| `:n`, `:p`, `:x`, `:d`, and `:e`, with files that do not open | list, list-absent, examine, absent-first, device, device-forced |
| The same commands after a pipe, and on the page of `h` | pipe-again, pipe-stays, help-files |
| Shifting long lines, and where a match lands | ruler, ruler-folded |
| Hiding matches, searches that find nothing, and searches across files | matches, matches-none, matches-files |

## Prompts and display

| Entries | Screen cases |
| --- | --- |
| `-m` | medium |
| `-M` `--file-size` | long, file-info |
| `-n` | no-lines |
| `-P` `--use-backslash` | custom |
| `-D` `-J` `--use-color` `--status-col-width` `--line-num-width` | status |
| `-N` `-S` | columns |
| `-R` | columns, colors, palette |
| `-F` | short |
| `-X` | keep-screen |
| `-s` `-~` | squeeze |
| `-c` `-h` `-y` `-z` | window |
| `-C` `-q` `--no-keypad` `--no-vbell` | quiet |
| `-d` `-Q` `--redraw-on-quit` | dumb |
| `-e` | eof-twice |
| `-E` | eof-once |
| `-K` | interrupt |
| `-r` `-f` | raw |
| `-u` | overstrike |
| `-U` | controls |
| `--proc-backspace` `--proc-return` `--proc-tab` | process |
| `--PROC-BACKSPACE` `--PROC-RETURN` `--PROC-TAB` | literal-controls |
| `-x` | tab-stops |
| `--modelines` | modeline |
| `-w` | unread |
| `-W` `--status-line` | unread-line |

## Searching

| Entries | Screen cases |
| --- | --- |
| `-i` | search |
| `-a` `-I` | skip-screen |
| `-A` | skip-target |
| `-j` `-p` | jump, startup-shift |
| `-g` | one-match |
| `-G` | no-match-color |
| `--incsearch` | incremental |
| `--search-options` | literal-search, across |
| `--no-histdups` | history |
| `--match-shift` | match-shift, startup-shift |

## Tags and multiple files

| Entries | Screen cases |
| --- | --- |
| `-t` | tag |
| `-T` | tag-file |
| `--` | files |
| `-"` | quotes |
| `-L` | no-open |
| `--lesskey-src` | custom-keys |
| `--lesskey-content` | inline-keys, key-sequence |
| `+` | last, follow |
| `--follow-name` `--intr` | follow-name |
| `-b` `-B` `--exit-follow-on-close` | pipe-close |

## Headers and word wrap

| Entries | Screen cases |
| --- | --- |
| `--header` `--no-number-headers` | header, fixed-title |
| `--no-search-header-lines` | skip-head |
| `--no-search-header-columns` | skip-cols |
| `--no-search-headers` | skip-both |
| `-#` `--rscroll` | shift |
| `--wordwrap` | wrap |

Text key bindings follow [lesskey(1) 668](https://manpages.debian.org/trixie/less/lesskey.1.en.html).
The pager supports bindings to its own actions, including sequences and
extra input. The tag reader
accepts traditional tab-separated ctags records with line numbers or
delimited searches. It does not execute editor commands from a tags file.
