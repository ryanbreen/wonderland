# Fresh scripts

Ten scripts that other people wrote and use, chosen blind, to answer one question: does a script
that nobody prepared for just work with Wonderland's commands and shells? They call many ordinary
commands each, and they are not about downloads, as the [real-world scripts](../real-world/) are.

## The score

**Eight of the ten gave the same result as with Debian's programs, and two did not.** That is the
first run with our programs, on December 25, 2026, at `4c7caadc`, before anything was fixed for these
scripts. It stays on record. The same eight and the same two came out on both machines:

| Machine | The same in every way | Different |
|---|---|---|
| Debian 13 with only our commands and shells | 8 of 10 | 2 |
| Breenix on ARM64, at its commit `fe8af61a`, with the same programs | 8 of 10 | 2 |

The same means the same standard output, standard error, exit status, and files, with their bytes and modes.
The two that differ, differ only in the bytes of the compressed files that they write. Unpacked, the files that ours
wrote on Debian hold the same bytes as the originals'. No command was missing. One script stops early by its own
fault, with Debian's programs too: the last check of spring-boot-spikes-generate-docs, [as told below](#what-the-traces-showed).
The programs on the Breenix were from the same commit: it keeps a record of the commit of each, and the record said so.

| Script | First command that differs | Shortest command that shows it | Debian's | Ours |
|---|---|---|---|---|
| vb-shell-tools-backup | `tar -ca` with a name that ends in `.tar.xz` | `tar -cJf - -T /dev/null \| wc -c` | 116 | 108, and now 116 |
| rhesus-shiv-repair-corrupt-fastqs | `gzip -c` | `printf aaaa \| gzip -c \| wc -c` | 24 | 22 |

A script that compares such a file with a stored checksum would notice. One that unpacks it does not.

Ten scripts are few. They show what these ten do, and not which share of all scripts would work.
Another seed would have chosen others from the same search, and could have given another count. They
are also of one kind: short, without a download, a server, a password, or root, and from public
projects on GitHub.

### What the first comparison left out

A review of this battery found four things that the first comparison did not look at. So the programs of
the first run, at `4c7caadc`, ran all ten again on the same day, on both machines, with the runner
repaired. **The score stays eight of ten, with the same two.** `results.tsv` has this run in its
`later` columns, but for vb-shell-tools-backup, which ran once more after the fix below.

- **Seven exit statuses.** The lines that start neil-beat-health and club-quickbox-check-lang run the script
  six and three times, and only the last status was compared. They now print each one. All nine are the same on
  all sides, with the 1 that club-quickbox-check-lang gives for the copy with the mistakes.
- **The status of a timed run.** One that failed would have counted as a fast one. None of the timed
  runs of the second time failed: each gave the status and the standard output of its script's first run.
- **What mktemp was asked for.** The masks for a random name also covered the X's of its template, so a mktemp
  that gave the template back would have looked right. The first run's files and traces were compared again
  without that, and nothing new differs. In the traces, 5 commands now show their template.
- **Nine of the ten replays** of each command alone, [see below](#what-the-traces-showed).

### After the first run

- **tar was at fault, and is fixed.** The original starts the xz program, and ours compresses by
  itself. It did so with settings of its own. So `XZ_OPT=-9 tar -cJf` and the like had no effect,
  large archives were packed and unpacked by one processor, an archive with a dictionary of more
  than 128 MiB was refused, and the header of a block did not give its sizes. The script showed only
  the last of these. bzip2 and gzip were alike, with `BZIP2`, `BZIP`, and `GZIP`.
- **gzip stays as it is.** It writes `aaaa` as a letter and a copy, and the original writes four
  letters. The format ([RFC 1951](https://www.rfc-editor.org/rfc/rfc1951)) leaves that choice to the
  program. The script's four files are 9,309 to 38,268 bytes, each 1 to 3 percent smaller than the
  original's.
- **On Breenix**, gzip's four files are those of ours on Debian, byte for byte. The backup was 800
  bytes there and 804 on Debian, because the tar inside holds the name of the account that ran it,
  and lists a folder in the order in which the file system gives it. With the same names, order,
  times, and modes, tar writes the same bytes on both.

The fix reaches one script, which ran again on the same day, at `3fdcf3d9`:

| vb-shell-tools-backup | First run | After the fix |
|---|---|---|
| Ours on Debian | differs: 804 bytes against 812 | still differs: 812 bytes against 812, with other matches inside |
| Breenix | differs: 800 bytes against 812 | still differs: 808 bytes against 812. The tar inside is the machine's, as above |

So the count of the second run is eight of ten too. Our xz chooses other matches than the original,
and its files are not the same byte for byte, except for some small ones.

## What the traces showed

A script can give the right result by luck, with an error on the way that nothing shows. So each script has a
traced copy, which keeps what happens at every step: [how that works](#how-the-traces-work) is below.

On December 25, 2026, with the programs and machines of the first run, the results had differences
from three causes. A checkpoint is one command of the script, or one look at its variables and
files, each time that it runs.

| Machine | Checkpoints | Different | Shown by the final result | Follow from one that was shown | Hidden |
|---|---|---|---|---|---|
| Ours on Debian | 5,501 | 33 | 10 | 8 | 15, from 2 causes |
| Breenix, all but spring-boot-spikes-generate-docs | 4,580 | 33 | 10 | 8 | 15, from the same 2 causes |
| Breenix, spring-boot-spikes-generate-docs | 1,158 | see below | 0 | 0 | 10 hops, from 1 cause |

Shown, or following from one that was:

- vb-shell-tools-backup, lines 57 and 66: the bytes of the .tar.xz and of its copy.
- rhesus-shiv-repair-corrupt-fastqs, line 255, four passes: what gzip writes, and the file. Line 256 reads the size of
  that file, another number for ours, and the script prints it in megabytes: 0 on every side.

Hidden:

| Script | Lines | Checkpoints | What differs | Why nothing showed it |
|---|---|---|---|---|
| manus-generate-harness | 30, 31, 32, and 59, twice | 8 | The shell's message for a command that is missing. dash writes `1: git: not found`, and psh `line 1: git: command not found`, as bash does. For a path, dash writes `not found`, and psh `No such file or directory`. The status is 127 on both | The script sends it to /dev/null |
| rhesus-shiv-repair-corrupt-fastqs | 146, 149, and 308 | 7 | The order of `${!CLEAN_READS[@]}`. Our bash lists the keys of an associative array as they came, and the original in an order without a meaning | The script sorts them |
| spring-boot-spikes-generate-docs, on Breenix only | 184, 185, 186, 196, and 228 | 10 | The order in which find lists a folder, which is the file system's. The names are the same | The script counts them, or goes through them all |

None of the three is a wrong result. POSIX does not say how a shell words its messages. The order of
keys has no meaning in the original, and [the notes of our bash](../../bash/suite/README.md) say
what ours is. The third one could have shown:

- `validate` goes through the pages in the order of find, and ends at the first broken link.
  `((broken++))` is 1 when `broken` was 0, and under `set -e` that ends the script. Its last lines,
  which count the broken links, never run.
- So Debian's side read 9 pages before it stopped, and Breenix 16, of 24. With two broken links in
  different pages, the two machines could have reported different ones. That is the script's fault,
  and it depends on the folder on any system.
- 1,030 more checkpoints of that script differ on Breenix, and are not counted as hidden. In 8 of
  them wc reads the list. The others are in the loop over the pages, where the third pass, say, is
  about another page. The commands of that loop ran with the same 155 sets of arguments and input on
  both sides, and gave the same output, errors, and status for each. When Breenix goes on with
  Debian's lists, as below, none of the 1,030 differs.

The trace after the fix of tar has the same 24 checkpoints of vb-shell-tools-backup on both machines, and the same two
differ: the archive on line 57, and its copy on line 66.

Each command also runs alone ten times on the input that Debian's had, and the first trace compared only the last of
the ten. With the programs of the first run, all ten of every command were compared later, and nothing new differs. On
both machines 16 checkpoints do: 8 with the shell's messages, 3 with the keys, 4 of gzip, and the archive. On Breenix the
10 of find do too. Each is one that the first trace had, differed in ten runs of ten, and had the same bytes as then.

## Time

Each time is that of the whole script, its shell included, in milliseconds, and is the median of five runs
of the first programs. Debian's programs and ours took turns in one container with two processors. The Breenix
runs are **another machine's time**: a virtual machine with four processors on the same Mac, which was not idle. They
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

No script took longer with ours in the median. The one pair of manus-generate-harness that reached
1.00 is the closest.

After the fix of tar, vb-shell-tools-backup took 10.9 ms with ours, and 16.9 with Debian's.

### Each command alone

The traces also time each program by itself, on the input that Debian's had. `hops.tsv` has 248
hops, each the median of ten runs, with the two sides on Debian in turns, and Breenix by itself. The
time is from the start of the process to its end, as a bash sees it, and all passes of a hop are
added up. Builtins have none. `ratio` is ours on Debian over Debian's, and `share` is the hop's part
of the time of all the script's hops with ours. In milliseconds:

| Script | Hops | Debian's | Ours on Debian | Ratio | Breenix |
|---|---|---|---|---|---|
| manus-generate-harness | 22 | 363.3 | 212.3 | 0.58 | 160.7 |
| neil-beat-health | 28 | 228.4 | 142.4 | 0.62 | 92.7 |
| vb-shell-tools-backup | 8 | 11.6 | 7.2 | 0.62 | 6.1 |
| sandwormcheck-merge-package-list | 33 | 34.9 | 23.0 | 0.66 | 23.7 |
| club-quickbox-check-lang | 23 | 101.1 | 69.0 | 0.68 | 48.8 |
| jsonsettings-generate-llms-txt | 29 | 151.5 | 84.6 | 0.56 | 68.6 |
| software-engineering-word-counter | 21 | 41.4 | 23.9 | 0.58 | 21.3 |
| ssl-tls-verify-gen-release-notes | 22 | 18.4 | 10.1 | 0.55 | 8.7 |
| rhesus-shiv-repair-corrupt-fastqs | 36 | 68.1 | 53.6 | 0.79 | 45.7 |
| spring-boot-spikes-generate-docs | 26 | 217.5 | 142.5 | 0.66 | 138.9 |

No hop is slow. One passed 1.20 in the ten runs: `sort -u` on line 108 of sandwormcheck-merge-package-list, 1.00 ms
against 0.76, 4.4% of that script's time. In two more rounds of 30 runs it was 1.16 and 1.10. The Mac was busy with
other work all the while.

## How the ten were chosen

[The rules](#the-rules) were written down and committed first. Then came a search, a reading of what
it found, and a choice by a fixed seed among the scripts that fit. Then the list was committed with
each script's input, and only after that did our programs run one. Nobody took a script out because
it looked hard.

The search ran on December 25, 2026, and found 17,728 scripts with 241 queries. The first queries were words
that say what a script is for. GitHub's limit made each of those wait for minutes, so the later ones were
likely names of a file, such as `backup.sh`, `check-links.sh`, and `word-count.sh`.

The filter went over 17,370 of them before the search ended. It dropped 7,972 for their license,
1,749 that call a tool from outside the basic packages, 1,626 that are too long, 1,134 with too few
lines that do something, 389 with too few commands, 164 with too few pipes, 240 for another shell,
1,245 that are copies of one already seen, 128 from a project that rule 9 excludes, and 2,568 whose
text or license it did not have yet. It passed 155. Some that it had dropped for one or two words,
or for their pipes, had a second look by hand, because a word can be an optional tool or part of a
message.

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

Each script belongs to its author, whom the table names, and stays under the license beside it.

## How to run them

You need Docker, Python 3.11 or later, and the Rust toolchain of this repository. From its root:

    python3 userland/batteries/real-world/run.py build                              # once: the image
    python3 userland/batteries/real-world/run.py check batteries/fresh-scripts      # Debian's programs alone, twice
    python3 userland/batteries/real-world/run.py whole batteries/fresh-scripts      # and ours alone beside them
    python3 userland/batteries/real-world/run.py whole --breenix SSH_CONFIG:HOST    # and a copy of a Breenix
    python3 userland/batteries/real-world/run.py trace batteries/fresh-scripts      # the traced copies. --breenix too

The scripts are other people's. They run only in a throwaway container, or in a throwaway copy of a
Breenix, and never directly on your own machine. A run empties `/tmp`, `/work`, `/box`, and `/home/user` on that
copy, so it starts only where there is a file `/etc/throwaway`, which you make in the copy and nowhere else. The
copy's programs have to come from Breenix's `bdev sync-userland`, which writes down their commit. A name after the folder, such as
`batteries/fresh-scripts/neil-beat-health`, chooses one script.

[real-world/run.py](../real-world/run.py) runs them, as it runs the real-world scripts: in a container without
privileges or a way out, as an ordinary user, with the time that `date` tells fixed where a script
prints it. Two masks in [masks.tsv](../real-world/masks.tsv) are theirs, for the time inside a gzip file and for
a random name, and two more are for the same things in the traces.

### How a run works

`run.py whole` gives each machine shells and commands of its own:

- Debian's side is the container as it is, with its bash, and dash as `sh`.
- Our side is the same container after `/usr/bin`, `/bin`, and `/usr/sbin` have been covered with a folder of our
  programs, with our bash, and psh as `sh`. It has the programs that the ten scripts call, and chmod, env,
  md5sum, and whoami. No program of Debian's can be found by its name or its usual path there, so one that we lack
  would be missing.
- Breenix is a throwaway copy of a virtual machine, reached over ssh, as an ordinary user. Its folders
  `/work`, `/box`, and `/home/user` are made for the runs, so that a path that a script prints is the same.

Compared are standard output, standard error, the exit status, and each file made or changed, with
its bytes, its mode, and its time where a program set one. The masks are those that `masks.tsv` had
before the first run. None was added, and those for a random name no longer cover the template.

A small script of our own showed two faults of the runner on Breenix before any of the ten ran
there: `at.sh` called mkdir and chmod by a path that Breenix does not have, and a file of the
system's was in `/tmp`. Both were repaired first, so no run of the ten was made again.

| Column of `results.tsv` | Meaning |
|---|---|
| `side` | `debian`, `ours` (our programs on Debian), or `breenix` |
| `wonderland` | the commit of our programs. For Breenix it is what its own record says |
| `exit` | the exit status |
| `first run` | `same`, or what differs: stdout, stderr, status, or files. A later run never changes it |
| `later wonderland`, `later run` | the same for the last run since |
| `ms`, `debian ms` | the median time on that side, and that of Debian's programs |
| `ratio`, `spread` | ours over Debian's, and the lowest and the highest of the five pairs |
| the last three | for a difference, the first command that differs, the shortest that shows it, and whose fault it is |

## How the traces work

The traced copy of a script is beside it, as `NAME.traced`. The originals are not touched.

A copy is its original with three forms added, and a line that reads [trace.sh](../real-world/trace.sh). `run.py`
takes them away and refuses a copy that is not the original then:

| Form | Where | What it keeps |
|---|---|---|
| `hop 41.1 cat "$f"` | before a command that starts a pipe or stands alone, a builtin such as echo too | its arguments, output, errors, status, and time |
| `\| stage 42.1 tr a b` | before each later stage of a pipe | the same, and what it reads |
| `see 48 count -- "$list"` | after a line that sets variables or changes files, and at the start of a loop's pass | the status of that line, the variables, and the bytes of the files |

The numbers are the original's line and the command's place in it. Each pass of a loop or a call of a function adds
one to a count, so `41.1`, pass 3, is the same moment on every machine. Lines in a row that add to one file have one
look, after the last. Tests such as `[ -f x ]` have none: what the script does next shows how they went.

The trace must not change the script, so:

- A stage that ends early, such as `head -1`, would stop the tap before it. `tee -p` goes on, so the stage
  before writes all that it has, and the kept bytes are the same each time. The status of that stage can then be 0
  where the untraced one was ended by a signal. No script here looks at it. Such a stage also does more than
  without the trace: the loop on line 87 of software-engineering-word-counter prints all of its 1,002 words, of
  which `head -n 10` reads ten. Those 1,002 checkpoints are among that script's 1,208. printf is a builtin
  there, so they add nothing to the times of the commands.
- Only `stage` reads standard input. `hop` leaves it to the command, and in a loop that reads a file to the loop.
- `hop` and `stage` return the command's own status, for `set -e`, `||`, and `PIPESTATUS`, and `see` returns 0.
  Where a look comes last in a function whose status counts, `return "$trace_s"` follows it on its line, and gives
  the status that the look found. That is so once, in vb-shell-tools-backup.
- They keep counts and statuses in files, because a stage or a `$(...)` is a subshell, whose variables are lost.

On each of the three machines, the traced copy of each of the ten gave the output, files, and status of its
original there.

A second run of the traced copies gives each command the input that Debian's programs had, once
everything before it has ended, and lets the script go on with what Debian's wrote. An early
difference then stays in its own hop. Only these differ alone: the messages of the shell, the order
of the keys, tar, gzip, and on Breenix find.

### The records

`traces/SCRIPT.SIDE.jsonl` has a line of JSON for each checkpoint, in the order in which they began,
so that a page can play the sides next to each other:

| Key | Meaning |
|---|---|
| `line`, `hop`, `pass` | the original's line, the command's place in it, or 0 for a look, and the count |
| `at`, `ms` | when it began, in milliseconds since the first, and how long it took in the traced run. A builtin has no `ms` |
| `command`, `status` | the arguments, up to 120 characters, and the exit status |
| `in`, `out`, `err`, and a path | the size, the start of the SHA-256, and the first 40 characters, after the masks. Empty ones are left out |
| `$NAME` | a variable, up to 120 characters |
| `differs` | for each part that is not Debian's, the first byte that differs, and 24 bytes of both from there. `reached` is a checkpoint that only one side has |
| `alone` | the median time of the hop alone, and what differed then. In a later trace, `runs` says in how many of the runs, and one that did not come to the hop counts |

`SCRIPT.ours.later.jsonl` is a trace after a fix, and the first one stays. The whole bytes stay out of the
repository. `run.py trace` leaves them in its cache.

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
the choice, a script, or its input. The lines that start two of them print more since the first run,
[as told above](#what-the-first-comparison-left-out).
