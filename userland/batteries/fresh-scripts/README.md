# Fresh scripts

Ten scripts that other people wrote and use, chosen blind, to answer one question: does a
script that nobody prepared for just work? They call many ordinary commands each, and they are
not about downloads, as the [real-world scripts](../real-world/) are.

The first run with our programs is the score. It comes after the list is committed, and it stays
on record whatever it is. Fixes come after it. A later round takes ten new scripts by the same
rules, and these ten stay as ordinary tests.

## The rules

These rules were committed before the search began. Whoever chooses runs none of our programs on a
candidate, and does not open the issues, the lists of limits, or the lists of results.

A script fits when all of this is so:

1. **Shell.** Its first line starts with `#!` and names `sh` or `bash`. Five of the ten are for sh
   and five for bash, by that line alone.
2. **Commands.** It calls at least eight different programs of Debian's basic packages, which are
   listed below. A builtin of the shell (echo, printf, test, `[`, cd, pwd, read, kill, true, false,
   and the like) does not count, and a program counts once.
3. **Size.** At least 40 of its lines do something. Blank lines, comments, the text of
   here-documents, and lines with nothing but `then`, `else`, `fi`, `do`, `done`, `esac`, `;;`, or a
   brace do not count. It has at most 400 lines in all, so that it can be read in full before it runs.
4. **Pipes.** At least two of its pipes have three or more stages. A loop or a group is a stage.
5. **Work.** It does ordinary work: log reports, backups, builds and releases, text and data
   processing, checks of a system, or housekeeping.
6. **Needs.** It needs no download, root, password, service, compiler, or language runtime, no
   tool from outside the basic packages, and no second script of its project that would not fit
   beside it as input. A tool that it only tries, and does without when it is missing, is no need.
7. **Same result.** Two runs give the same result once the date and the like are fixed from
   outside, without a change to the script. What it prints or writes must say something: a script
   that only reports the machine it is on, such as its load or its free memory, does not fit.
8. **License.** MIT, BSD, ISC, Apache-2.0, 0BSD, Unlicense, or CC0, with its text in the project.
9. **Origin.** One script for a project and for an author, and no project that has a script in a
   real-world folder. It was not written to test a shell or a command, and it is not from a
   project that makes a shell, a command, a C library, or an operating system, or from a
   distribution's package.

The basic packages are coreutils, findutils, grep, sed, gawk, mawk, diffutils, tar, gzip, bzip2,
xz-utils, zstd, zip, unzip, cpio, util-linux, bsdextrautils, bsdutils, procps, psmisc, bc, dc, file,
less, ed, patch, time, hostname, debianutils, libc-bin, ncurses-bin, gettext-base, uuid-runtime,
and dos2unix.

### The search

GitHub's code search, by kinds of work and not by the names of commands: the words of a query say
what a script is for, or are a file's likely name. A filter over the text first drops what rules 1
to 4, 6, and 8 plainly exclude; its counts are kept, and `candidates.tsv` lists every script that
was read, with the reason for each that did not fit. The search ends when at least 40 scripts fit
on reading, and at least 15 of them for each of the two shells. A script that was read before it
ended stays in the table.

### The choice

The seed is `ea1be32a`, the short name of the commit that this branch starts from. The scripts that
fit are put in the order of the SHA-256 of the line `SEED PROJECT PATH`, with a newline at its end and
one space between its parts, written in hexadecimal. From the top, each script is taken until its
shell has five.

- When two scripts share a project or an author, the first in the order counts, and the other is
  passed over.
- When two digests are the same, the project's name decides, and then the path.
- A script that turns out not to run with the original programs alone, or not to give the same
  result twice, or not to fit a rule on a second look, is passed over, and the next of its shell in
  the order takes its place. `candidates.tsv` says why in one line.
- Nothing else is a reason to pass one over. That a script looks hard, or dull, or much like another is
  none.

### What is frozen

For each script: the unmodified original at its path, its license, its input, the line that starts
it, and the programs it calls. The input is the project's own sample when it has one, and otherwise
made in the shape that the script's text describes, large enough that every branch of its ordinary
use runs. Before the list is committed, Debian 13's programs, with its bash or dash, run each script
twice, with the same result, which is neither empty nor a failure. After that commit nobody changes
the choice, a script, or its input.
