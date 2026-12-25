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

## The first run

On December 25, 2026, with the programs of `4c7caadc`, before anything was fixed for these scripts:

| Machine | The same in every way | Different |
|---|---|---|
| Debian 13 with only our commands and shells | 8 of 10 | 2 |
| Breenix on ARM64, at its commit `fe8af61a`, with the same programs | 8 of 10 | 2 |

This is the score of the round, and it stays. `results.tsv` has a row for each script and machine.
No command that Debian's side ran was missing, no script stopped early, and standard output, standard error, and the exit
status were the same in all twenty runs. The two scripts that differ are the same two on both machines,
and each differs only in the bytes of the compressed files that it writes. Unpacked, the files
that ours wrote on Debian hold the same bytes as the originals'.

| Script | First command that differs | Shortest command that shows it | Debian's | Ours | Fault |
|---|---|---|---|---|---|
| vb-shell-tools-backup | `tar -ca` with a name that ends in `.tar.xz` | `tar -cJf - -T /dev/null \| wc -c` | 116 | 108 | our tar |
| rhesus-shiv-repair-corrupt-fastqs | `gzip -c` | `printf aaaa \| gzip -c \| wc -c` | 24 | 22 | our gzip |

- **tar** starts the xz program on Debian, and ours compresses by itself. Ours leaves out the two sizes that
  Debian's xz writes in the header of a block, and it chooses other matches. The script's archive is 804
  bytes and not 812. Our `xz` program differs too, and the script does not reach it: it writes the
  sizes in a shorter header, so `echo a | xz -c` gives 60 bytes and not 68.
- **gzip** finds other matches: it writes `aaaa` as a letter and a copy, and the original writes four letters. The
  script's four files are 9,309 to 38,268 bytes, each 1 to 3 percent smaller than the original's.
- **On Breenix** gzip's four files are ours on Debian, byte for byte. The backup is 800 bytes, for two reasons
  that are the machine's: the tar inside holds the name of the account that ran it, and lists a folder in the
  order in which the file system gives it. With the same names, order, times, and modes, tar writes the same bytes on both.
  Nothing pointed to Breenix's kernel.

A script that compares such a file with a stored checksum would notice. One that unpacks it does not.

### Time

Each time is that of the whole script, its shell included, in milliseconds, and is the median of five runs.
Debian's programs and ours took turns in one container with two processors. The Breenix runs
are **another machine's time**: a virtual machine with four processors on the same Mac, which was not idle. They
say how long a script takes there, and not that Breenix is faster or slower than Linux.

| Script | Debian's | Ours on Debian | Ratio | Spread | Breenix |
|---|---|---|---|---|---|
| manus-generate-harness | 352.9 | 237.9 | 0.67 | 0.63-1.00 | 181.4 |
| neil-beat-health | 229.4 | 166.0 | 0.72 | 0.67-0.78 | 118.7 |
| vb-shell-tools-backup | 13.3 | 10.7 | 0.81 | 0.56-0.87 | 6.8 |
| sandwormcheck-merge-package-list | 31.8 | 24.4 | 0.77 | 0.64-0.83 | 24.6 |
| club-quickbox-check-lang | 70.4 | 52.7 | 0.75 | 0.71-0.79 | 39.3 |
| jsonsettings-generate-llms-txt | 153.7 | 79.4 | 0.52 | 0.49-0.52 | 55.8 |
| software-engineering-word-counter | 59.0 | 32.1 | 0.54 | 0.53-0.60 | 26.3 |
| ssl-tls-verify-gen-release-notes | 25.9 | 16.0 | 0.62 | 0.52-0.86 | 11.7 |
| rhesus-shiv-repair-corrupt-fastqs | 111.4 | 73.6 | 0.66 | 0.55-0.75 | 50.8 |
| spring-boot-spikes-generate-docs | 415.3 | 233.3 | 0.56 | 0.56-0.68 | 193.8 |

No script took longer with ours. The one pair of manus-generate-harness that reached 1.00 is the closest.

### How a run works

`run.py whole` in [real-world](../real-world/) runs them, each machine with shells and commands of its own:

- Debian's side is the container as it is, with its bash, and dash as `sh`.
- Our side is the same container after `/usr/bin`, `/bin`, and `/usr/sbin` have been covered with a folder of our
  programs, with our bash, and psh as `sh`. It has the programs that the ten scripts call, and chmod, env,
  md5sum, and whoami. No program of Debian's can be found by its name or its usual path there, so one that we lack
  would be missing.
- Breenix is a throwaway copy of a virtual machine, reached over ssh, as an ordinary user. Its folders
  `/work`, `/box`, and `/home/user` are made for the runs, so that a path that a script prints is the same.

Compared are standard output, standard error, the exit status, and each file made or changed, with its bytes,
its mode, and its time where a program set one. The masks are those that `masks.tsv` had before the first run, and none
was added.

A small script of our own showed two faults of the runner on Breenix before any of the ten ran there:
`at.sh` called mkdir and chmod by a path that Breenix does not have, and a file of the system's was in `/tmp`. Both were
repaired first, so no run of the ten was made again.

| Column of `results.tsv` | Meaning |
|---|---|
| `side` | `debian`, `ours` (our programs on Debian), or `breenix` |
| `wonderland` | the commit of our programs |
| `exit` | the exit status |
| `first run` | `same`, or what differs: stdout, stderr, status, or files. A later run never changes it |
| `ms`, `debian ms` | the median time on that side, and that of Debian's programs |
| `ratio`, `spread` | ours over Debian's, and the lowest and the highest of the five pairs |
| the last three | for a difference, the first command that differs, the shortest that shows it, and whose fault it is |

## How the ten were chosen

The search ran on December 25, 2026, and found 17,728 scripts with 241 queries. The first queries were words
that say what a script is for. GitHub's limit made each of those wait for minutes, so the later ones were
likely names of a file, such as `backup.sh`, `check-links.sh`, and `word-count.sh`.

The filter went over 17,370 of them before the search ended. It dropped 7,972 for their license, 1,749 that
call a tool from outside the basic packages, 1,626 that are too long, 1,134 with too few lines that do something,
389 with too few commands, 164 with too few pipes, 240 for another shell, 1,245 that are copies of one already seen,
128 from a project that rule 9 excludes, and 2,568 whose text or license it did not have yet. It passed 155. Some that it had dropped for one
or two words, or for their pipes, had a second look by hand, because a word can be an optional tool
or part of a message.

229 scripts were read, 79 of them only as far as the call that settled it. 40 fit: 17 for sh and 23 for bash. The
search ended there, with 68 that had passed the filter still unread. `candidates.tsv` has them all, in the
order of the seed. The first five of each shell are the ten, and none was passed over: each ran with
Debian's programs alone, twice, with the same result. On the second look one was close: of the two long pipes of
vb-shell-tools-backup, one is in a function that the script never calls. Rule 4 counts the pipes that a
script has, so it stays.

## The ten

<!-- scripts: written by run.py readme -->
| Script | Project | Author | License | What it does | Options | Commands |
|---|---|---|---|---|---|---|
| [manus-generate-harness](manus-generate-harness/generate-harness) | [clpi/manus](https://github.com/clpi/manus/blob/23c7235ee0892f3bc9478f7185b0721b583c756c/tools/node/dev/generate-harness) | Chris Pecunies | [MIT](manus-generate-harness/LICENSE) | Writes two status documents of a project from a template and the open urgent items in a folder of Markdown files | `-` | basename cat cmp cp date dirname grep head mkdir mktemp rm sed tr wc |
| [neil-beat-health](neil-beat-health/beat_health.sh) | [arian-shamaei/neil](https://github.com/arian-shamaei/neil/blob/c7c1010b912c35469c5a4a45f1716efb0c7eb051/self/beat_health.sh) | Arian Shamaei | [MIT](neil-beat-health/LICENSE) | Grades the last 20 entries of a log: the rate of success, the streak, and the longest run of failures | `-` | cat grep mktemp rm sed tac tail wc |
| [vb-shell-tools-backup](vb-shell-tools-backup/backup) | [vbrozik/vb-shell-tools](https://github.com/vbrozik/vb-shell-tools/blob/4f1ccccfeda53bb24f039fc38650ec99ac2c182b/scripts/backup) | Václav Brožík | [MIT](vb-shell-tools-backup/LICENSE) | Backs up a folder to a dated .tar.xz, copies it to a second place, and keeps the newest three | `-` | cp date head ls mkdir rm tar xargs xz |
| [sandwormcheck-merge-package-list](sandwormcheck-merge-package-list/merge-package-list.sh) | [RealDougEubanks/SandwormCheck](https://github.com/RealDougEubanks/SandwormCheck/blob/c913fae6e1e705765b7f15808f7795af227d1e2b/tools/merge-package-list.sh) | Doug Eubanks | [BSD-3-Clause](sandwormcheck-merge-package-list/LICENSE) | Merges lists of compromised packages, as CSV or plain text, into one sorted list, and reports what each adds | `-` | awk cat comm cp grep head mktemp mv rm sed sort tr uniq wc |
| [club-quickbox-check-lang](club-quickbox-check-lang/check-lang.sh) | [QuickBox/club-QuickBox](https://github.com/QuickBox/club-QuickBox/blob/6081dcb435b498a692687a19289a77e152136714/bin/check-lang.sh) | QuickBox | [Unlicense](club-quickbox-check-lang/LICENSE) | Checks that every string that a program reads has a translation, and that all translations have the same keys | `-` | basename comm dirname grep mkdir mktemp rm sed sort tr wc |
| [jsonsettings-generate-llms-txt](jsonsettings-generate-llms-txt/generate-llms-txt.sh) | [Nucs/JsonSettings](https://github.com/Nucs/JsonSettings/blob/a638ae300766f01d464c12651173fd1febc08f13/docs/website-src/scripts/generate-llms-txt.sh) | Eli Belash | [MIT](jsonsettings-generate-llms-txt/LICENSE) | Builds an index and one long text file from the Markdown files of a project's documentation | `-` | awk basename cat dirname grep head mkdir sed tr wc |
| [software-engineering-word-counter](software-engineering-word-counter/03_word_counter.sh) | [nhingthao1203/Fundamentals-of-Software-Engineering](https://github.com/nhingthao1203/Fundamentals-of-Software-Engineering/blob/85d20e2bc9519ad1b6648f60925f270cc6816491/Lesson_1/Lesson_1/Linux_lab/03_word_counter.sh) | Nhi Ng Thao | [MIT](software-engineering-word-counter/LICENSE) | Counts the words of a book: the most frequent, the longest, the characters' names, and each chapter's | `-` | basename cat grep head nl rm sort tr uniq wc |
| [ssl-tls-verify-gen-release-notes](ssl-tls-verify-gen-release-notes/gen_release_notes.sh) | [muquit/ssl-tls-verify](https://github.com/muquit/ssl-tls-verify/blob/f1342e2fc21f545d639167c1ab3642bf6d05f0f2/scripts/gen_release_notes.sh) | Muhammad Muquit | [MIT](ssl-tls-verify-gen-release-notes/LICENSE) | Writes the notes of a release from its version, its checksums, and the contents of its archives | `-` | awk basename cat gzip head ls sed tar tr xargs |
| [rhesus-shiv-repair-corrupt-fastqs](rhesus-shiv-repair-corrupt-fastqs/repair_corrupt_fastqs.sh) | [JakeLehle/Rhesus_SHIV](https://github.com/JakeLehle/Rhesus_SHIV/blob/59905b10ecc303437e35d46039384b76933c19ca/scripts/repair_corrupt_fastqs.sh) | Jake Lehle | [MIT](rhesus-shiv-repair-corrupt-fastqs/LICENSE) | Repairs a set of truncated .fastq.gz files: recovers what can be read, cuts all to the same number of reads, and compresses them again | `-` | basename cp date grep gzip head ls mkdir mv sort stat tail tr wc zcat |
| [spring-boot-spikes-generate-docs](spring-boot-spikes-generate-docs/generate-docs.sh) | [cebartling/spring-boot-spikes](https://github.com/cebartling/spring-boot-spikes/blob/ba073127fb2885fbf81adffc98192b89231c509a/cqrs-spike/scripts/generate-docs.sh) | Christopher Bartling | [MIT](spring-boot-spikes-generate-docs/LICENSE) | Checks that a project's documentation is complete, writes its table of contents, and counts its files, lines, and words | `-` | cat dirname find grep mkdir realpath tr wc |
<!-- scripts: end -->

Each folder has the script as its project has it, its project's license, and `input/`, which is laid out as the
project is. `scripts.tsv` has the line that starts each one and the programs that it called, which
the first check wrote down. The shells are not in that list, and neither are Git, curl, and the
like that a script only tries.

The input is the project's own where it has some:

- club-quickbox-check-lang, manus-generate-harness, and spring-boot-spikes-generate-docs read files of
  their projects. Each has a part of them. The first also gets a copy with three mistakes, and the last
  a page with a broken link, so that they have something to report.
- jsonsettings-generate-llms-txt and sandwormcheck-merge-package-list read files of their projects, and
  some made for them: the pages of an API, and two feeds of packages.
- software-engineering-word-counter reads *Alice's Adventures in Wonderland* by Lewis Carroll, as its
  project does. The book is in the public domain.
- neil-beat-health, rhesus-shiv-repair-corrupt-fastqs, ssl-tls-verify-gen-release-notes, and
  vb-shell-tools-backup read files made for them: logs, sequences of which one archive is cut short,
  the archives of a release, and a folder of settings with older backups of it.

[real-world/run.py](../real-world/run.py) runs them, as it runs the real-world scripts: in a container without
privileges or a way out, as an ordinary user, with the time that `date` tells fixed where a script
prints it. Two masks in [masks.tsv](../real-world/masks.tsv) are theirs, for the time inside a gzip file and for
a random name.

    python3 userland/batteries/real-world/run.py check batteries/fresh-scripts      # Debian's programs alone, twice
    python3 userland/batteries/real-world/run.py whole batteries/fresh-scripts      # and ours alone beside them
    python3 userland/batteries/real-world/run.py whole --breenix SSH_CONFIG:HOST    # and a copy of a Breenix
