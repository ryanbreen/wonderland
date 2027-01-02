# Integration batteries

A battery is a shell script of about a hundred steps that drives several
commands together the way a person at a terminal would, from a committed
input tree, and compares each step with goldens recorded from the reference.
Each battery lives in its own directory:

| Path | Contents |
|---|---|
| `battery.sh` | the header block and the steps, one step per line |
| `input/` | the tree each run starts from, copied with fixed times and modes |
| `fixture/` | the canned network replies, for a battery that names one |
| `golden/records` | each step's line, exit status, output, and file changes |
| `golden/final.out` | the last step's standard output |
| `golden/ORACLE` | the reference image and each command's path and package version |

The batteries are:

- `text-pipeline`: text processing in a pipeline;
- `archive-roundtrip`: archives and compressors, packed and unpacked again;
- `net-edit`: curl, wget, ftp, tftp, telnet, nc, dig, host, nslookup, and
  whois against the fixture server, with the results edited by ed and ex;
- `file-trees`: a tree surveyed with find, stat, du, and ls, then copied,
  moved, linked, installed, and its modes changed;
- `report-generator`: a report built with sort, awk, grep, sed, join, uniq,
  paste, column, fmt, fold, and pr;
- `numbers-dates`: date, numfmt, printf, seq, expr, factor, bc, od, the
  base encoders, iconv, and the checksum commands, in C.UTF-8;
- `compare-merge`: diff in each format and over trees, cmp, diff3, sdiff,
  comm, split, csplit, tsort, and shuf with a random source;
- `bytes-tar`: tar's selection, transform, and update options, then dd,
  truncate, strings, sum, head, tail, cat, tac, nl, cut, wc, and tee;
- `web-server`: a site served by nginx (ours is teapot), asked by curl and nc for pages, parts of
  files, passwords, and things that are wrong, plain, over TLS, and over HTTP/2, some of them from a server
  behind it, with a reload, a renewed certificate, and new logs in between, and then streams that it
  passes on by the name that the client asks for, and mail over IMAP, POP3, and SMTP.
  The server keeps long bodies below `/var/lib/nginx`, which Debian's package brings. Where there is
  none, as on macOS, make that folder for the account that runs the battery first.

## The script

Lines before `# commands:` are comments and settings:

- `# battery: NAME. Description` names the battery.
- `# locale: C` or `# locale: C.UTF-8` sets LC_ALL for each step.
- `# fixture: DIR` starts `fixtured DIR` for the run and sets FIXTURE_HOST
  to its address.
- `# mask: loopback REASON` writes the fixture address as `{loopback}` in
  recorded output, because the address differs between hosts.
- `# mask: encoded .SUFFIX|FOLDER/,... REASON` records a file whose name ends in one
  of the suffixes, or that is below the folder, by mode and path, without its digest. Compressed formats
  allow more than one encoding of the same input, so the steps check those
  files by unpacking them and listing them, not by their bytes.

The header block, `# commands:` to `# end`, lists each command the steps
run, sorted, one per line after `#   `. The runner fails a battery whose block
disagrees with its steps; `battery --check DIR` prints the block the steps
call for. After the block, each line that is not empty and does not start
with `#` is a step. A step is a pipeline of installed commands: shell
builtins, subshells, command substitution, here-documents, and background
jobs are refused, so each command a step runs is one the battery tests.
Steps read no standard input except through a redirection from the work tree.

A command that another command runs belongs in the block too: the command
of `find -exec`, `-execdir`, `-ok`, and `-okdir`, of `xargs` (`echo` when it
is given no command), `env`, `nice`, `nohup`, `timeout`, and `time`, and each command
in an `sh -c` or `bsh -c` string. A step whose command runs a command named
only at run time is refused as a runner error (exit 2), because the block
could not name it: awk's `system()` or a pipe, sed's `e` command or `s///e`
flag, an `!` in the commands ed or ex reads (ex's `q!` included), `split
--filter`, `sort --compress-program`, `env -S`, and a shell that reads a
script file or its standard input. The commands ed and ex read, and the
scripts of `sed -f` and `awk -f`, come from files of `input/`, so the runner
can read them.

## Running

`battery` (userland/battery) runs the steps one at a time with `SH -c STEP`
in a fresh work directory, records each, and compares the records with the
goldens. It names the first step that differs with a diff, and lists the
other differing steps:

    battery --path DIR --sh DIR/psh --fixtured PROGRAM BATTERY WORK_ROOT

Add `--reference-path` and `--reference-sh` to run the reference alongside,
alternating, for the timing gate. Each side then runs five times unless
`--runs` gives another count, and the battery fails when the candidate's
median time is over 1.2 times the reference's, with a `TIME FAIL` line of
its own (`"timing": "fail"` in `--json`), whether or not the outputs match.
The time is the sum of the steps' wall times, so the runner's own recording
is not counted.

## Whole projects

`projects.py` builds zlib, Expat, popt, and Lua twice on Linux, once with the system's commands and once
with ours, and compares the exit statuses, the results of each project's own tests, and every installed
file by its mode, its links, and its bytes. It also prints the time of each step. A change to a shell, to
make, to an object tool, or to what `--version` says can alter a build without an error, and this shows it:

    sh scripts/install.sh --privileged --object-tools --original-names /tmp/commands
    python3 userland/batteries/projects.py /tmp/commands

It takes about two minutes, and needs a C compiler and Python. It runs the scripts of other projects, so
start it in a container, as an ordinary user. The script has the address and the checksum of each archive.
Everything is built in a new folder below `--work`, which is removed at the end. If something differed, the
logs stay beside it, and the last line says where.

## Goldens

Goldens come only from the reference, through bcapture:

    BCAPTURE_BATTERY_BIN=<static Linux battery and fixtured> \
        bcapture --linux --battery userland/batteries/NAME

bcapture runs the battery twice in the pinned Linux image, unprivileged and
without a network, refuses to write anything unless both runs agree, and
records the image ID and each header command's package in `golden/ORACLE`.
Goldens are not edited by hand, and a step is not changed so that a command
under test passes: a step that differs is a finding about that command.

## Selection and coverage

`selector.py` maps a change's paths to the batteries it can affect: a
battery's own files select it, a runner change selects each battery, the fixture
server selects the batteries with a fixture, and a file in a userland package
selects the batteries whose header names a command depending on that package
(the Cargo metadata closure; psh runs each step, so a package psh depends on
selects each battery). A path outside the userland workspace selects no battery.
Each line it prints is a battery, a tab, and why it was picked: each changed
path that picks it, with the package or command that ties the two.

    $ python3 userland/batteries/selector.py userland/fmt/src/lib.rs
    text-pipeline	userland/fmt/src/lib.rs changes fmt, which the header names
    $ python3 userland/batteries/selector.py --base origin/main

It also names the scripts in the real-world folders whose tables list a command the change
affects. Those are other people's scripts, run against recorded servers;
[`real-world/README.md`](real-world/README.md) describes them.
[`fresh-scripts/README.md`](fresh-scripts/README.md) has ten more, chosen blind, and their first run.
[`large-scripts/README.md`](large-scripts/README.md) has forty large ones, run several ways each, and the results of 173 others.

`coverage.tsv` lists each (command, option group) the steps use, counted
against `tools/breplay/options.tsv`. An option that requires an argument
takes the next word as that argument when the word itself gives none, so
`head -c -200` counts `-c` and not `head -NUM`, and a negative number that
no option starts with (`seq 10 -2 1`) is an operand. Regenerate it after
changing a battery:

    battery --coverage=tools/breplay/options.tsv userland/batteries/*/ > userland/batteries/coverage.tsv
