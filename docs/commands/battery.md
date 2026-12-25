<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/battery.1. Do not edit it by hand. -->

# battery

Run an integration battery and compare it with its goldens.

## Usage

```
battery [OPTION]... BATTERY WORK_ROOT
battery --check BATTERY
battery --coverage=INVENTORY BATTERY...
```

Run BATTERY/battery.sh one line at a time, each line as a step, in a new directory under `WORK_ROOT` that starts as a copy of BATTERY/input. For each step, record the step, its exit status, its standard output and error, and every file it writes, removes, or changes, with the SHA-256 digest of each file. Compare the records with BATTERY/golden/records and report the first step that differs, with a diff, and every other differing step.

The steps run with a fixed environment: PATH as given, HOME set to the work directory, `TZ=UTC`, `LC_ALL` from the battery's header, and `FIXTURE_HOST` when the battery has a fixture, which runs under [fixtured(1)](fixtured.md) for the whole run.

The header block lists every command the steps run, sorted. The run fails when the block and the steps disagree, and `--check` reports the block the steps call for. A command that another command runs counts too: the command of find's `-exec`, `-execdir`, `-ok`, and `-okdir`, of xargs (echo when it names none), env, nice, nohup, timeout, and time, and each command of an sh `-c` or bsh `-c` string.

A step that runs a command named only at run time is refused as a setup error: awk's `system()` or a pipe, sed's e command or s///e flag, an ! in the commands ed or ex reads, split `--filter`, sort `--compress-program`, env `-S`, and a shell that reads a script file or its standard input. The commands ed and ex read, and the scripts of sed `-f` and awk `-f`, must come from files of BATTERY/input.

## Options

- **`-p`**, **`--path PATH`**\
  The steps' PATH, which selects the commands under test.

- **`--sh SHELL`**\
  Run each step as SHELL `-c` STEP. The default is sh in PATH.

- **`--fixtured PROGRAM`**\
  The fixture server. The default is fixtured in PATH.

- **`--reference-path PATH`**, **`--reference-sh SHELL`**\
  Also run with this PATH and shell, alternating with the first. The battery fails when the candidate's median time is over 1.2 times the reference's, with a message of its own, whether or not the outputs match.

- **`-n`**, **`--runs N`**\
  Run N times and report the median of the summed step times. The default is 1, or 5 with `--reference-path`.

- **`-r`**, **`--record DIR`**\
  Write DIR/records and DIR/final.out instead of comparing. Every run must record the same bytes.

- **`--step-limit SECONDS`**\
  Stop a step after SECONDS. The default is 60.

- **`--check`**\
  Only check the header block against the steps.

- **`--coverage INVENTORY`**\
  Print the (command, option) pairs the batteries use, counted against the options inventory INVENTORY.

- **`--json`**\
  Print the result as one JSON object.

- **`-k`**, **`--keep`**\
  Keep `WORK_ROOT`.

- **`--help`**\
  Display a summary of the options and exit.

- **`--version`**\
  Output version information and exit.

## Exit status

Zero when every run matches the goldens, one when a step differs, the time ratio is over 1.2, or the header disagrees with the steps, and two for a setup error, a refused step included.

## Related

[fixtured(1)](fixtured.md), sh(1)

[Manual page](../../userland/man/pages/man1/battery.1) · [All commands](README.md)
