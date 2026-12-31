# less option inventory

The reference is Debian less 668-1. The image digest and package revision
are in [golden/ORACLE](golden/ORACLE). The inventory uses the top-level
entries in [less(1) 668, OPTIONS](https://manpages.debian.org/trixie/less/less.1.en.html#OPTIONS).
Short and long spellings on the same entry count once. The two daily
commands `+G` and `+F` share the single initial-command entry in the full
list. The end-of-options delimiter has its own entry and a dash-leading
operand in the files case.

Of the 90 entries, the 88 below cover interactive paging. Help and version are outside the count.
The history file has the full name of a file with each mark, so the [host PTY cases](../tests/pager.py) test
`--save-marks`. The compiled-keys case loads the binary format observed with lesskey 668 through bcapture.

[less(1)](../../../docs/commands/less.md) lists what is missing under Limits. Our page for `h` is in our own
words, so no case shows it. The case help-files opens other files from it. After `:e` there, the original
counts its page as one of the files, and goes back to it with `:p`. Ours does not.

The tables link options to scripted steps in [manifest.json](manifest.json).
The screen, cursor, terminal attributes and exit results come from
`bcapture --linux` running those steps. Some options affect terminal output
sequences, buffer policy or future input. Their screen cases exercise them
in combination. They do not measure memory use or terminal traffic. In
particular the follow-name case changes the interrupt key on a static
file, and pipe-close uses a finite input. The host PTY cases
also replace a followed file with another of the same length and check
non-UTF-8 bytes in the initial search, prompt and file name.

## Commands and mistakes

| What | Cases |
| --- | --- |
| Changing and showing options with `-`, `--`, `_`, `__`, `-+`, and `-!` | option-letters, option-values, option-names, option-search, option-faults |
| Options that are not there, or whose value is wrong | option-unknown, option-width, option-number, option-missing, option-notice |
| A pattern for the start with a mistake | start-fault |
| An option after the first file | operands |
| Key files with mistakes, and the names of their actions | keys-fault, keys-content, keys-absent, lesskey, compiled-file, keys-actions |
| Moving by percent, past the end, and with other names of the keys | percent, beyond, more-names |
| `=`, `:f`, and `^G` | info |
| Marks, in other files too | marks |
| `:n`, `:p`, `:x`, `:d`, and `:e`, with files that do not open | list, list-absent, examine, examine-several, examine-troubles, absent-first, device, device-forced |
| The same commands after a pipe, and on the page of `h` | pipe-again, pipe-stays, help-files |
| Shifting long lines, and where a match lands | ruler, ruler-folded |
| Hiding matches, searches that find nothing, and searches across files | matches, matches-none, matches-files, across-next |
| An empty search after one with `^R`, and searches that go around the end | search-again, search-refused, wrap-search, wrap-nothing |
| A search backwards in a long line that starts on the screen | search-in-rows |
| A number before a search | count-search |
| `&`, and its `!`, `^N`, and `^R` | filter, filter-switches |
| Brackets with `{`, `}`, `]`, and `ESC-^F` | brackets |
| `!`, `!!`, and `#`, with the names of files in them | shell, shell-quiet |
| <code>&#124;</code> with a mark, the screen, the start, and the end | pipe-marks |
| `v`, with VISUAL and LESSEDIT | edit, edit-form |
| `s`, also with a file that is there | save, log-file-there |
| `+` for every file | each-file |
| `K`, `J`, and `Y` past the ends | back-force |
| The keys that edit a line, and complete a name | editing, complete |
| A file that looks binary | binary-yes, binary-no |
| `^O^N`, `^O^P`, and `^O^L`, with the place of a link on the screen | links, links-chopped, links-place, links-none, links-prompt, links-odd |
| `^O^O`: links within a file, to other files, and with a program of LESS_OSC8_xxx | links-within, links-file, links-handler, links-refused |
| Links with LESSSECURE, and clicks on them | links-secure, links-secure-allow, links-mouse |

## Variables and files

| What | Cases |
| --- | --- |
| LESSHISTFILE and LESSHISTSIZE | history-file, history-size, history-recall |
| `~/.lesskey`, LESSKEYIN, LESSKEY_CONTENT, and `#stop` | home-keys, keys-source, keys-variable, keys-faults |
| LESSCLOSE | close-command |
| LESSCHARSET, LESSCHARDEF, and LESSBINFMT | latin1, character-table, byte-format |
| LESSSECURE and LESSSECURE_ALLOW | secure, secure-keys, secure-allow |
| LESS_LINES and LESS_COLUMNS | screen-size |
| LESS_TERMCAP_md, LESS_TERMCAP_us, and LESS_TERMCAP_so | font-variables |
| Bold and underlined text from backspaces | fonts |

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
| `-c` `-h` `-y` `-z` | window, scroll-size |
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
| `-t` | tag, tag-places |
| `-T` | tag-file |
| `--` | files |
| `-"` | quotes |
| `-L` | no-open |
| `--show-preproc-errors` | open-error |
| `-o` | log-file |
| `-O` | log-file-force |
| `--mouse` `--wheel-lines` | mouse, wheel-and-click |
| `--MOUSE` | reverse-mouse |
| `--save-marks` | host |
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
