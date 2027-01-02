<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/make.1. Do not edit it by hand. -->

# make

Bring files up to date by the rules of a makefile.

Compared with **GNU Make 4.4.1**, the version in Debian 13, in 300 of its [302 test cases](../../userland/make/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Rules](#rules) · [Variables](#variables) · [Functions](#functions) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

A makefile for a program in C, which notes what headers each file includes.

```
CFLAGS = -O2 -MMD
objects = $(patsubst %.c,%.o,$(wildcard *.c))

prog: $(objects)
	$(CC) -o $@ $^

clean: ; rm -f prog $(objects) $(objects:.o=.d)

.PHONY: clean
-include $(objects:.o=.d)
```

Build with eight jobs, and do not mix their output.

```sh
make -j8 -O
```

See what would be done if a file had changed.

```sh
make -n -W parse.h
```

Find out why something is made again.

```sh
make --trace
```

Print the value of a variable.

```sh
make --eval='show: ; @echo $(CFLAGS)' show
```

Build and install below another folder, with other flags.

```sh
make CFLAGS=-g
make install prefix=/usr DESTDIR=/tmp/root
```

## Usage

```
make [option]... [target...] [name=value]...
```

make reads a makefile, which says what each file is made from, and how. It compares the times of the files, and runs the recipes of those that are missing, or older than something that they are made from.

The makefile is the first of GNUmakefile, makefile, and Makefile that is in the folder. Without a target, make takes the first one of the makefile whose name does not begin with a point. A value on the command line wins over the makefile's.

make reads the makefiles of GNU Make 4.4.1, and says what that says. This page has what is needed every day. The published manual of GNU Make describes the language as a whole, and is right for this program too, but for what [Limits](#limits) says.

A makefile is a program: it can run any command, even with `-n`. Look at one that comes from somebody else before you run make on it.

## Options

### What to do

- **`-B`**, **`--always-make`**\
  Make every target, whether it is old or not.

- **`-n`**, **`--just-print`**, **`--dry-run`**, **`--recon`**\
  Print the recipes, and do not run them. Lines that begin with + or name `$(MAKE)` run nevertheless.

- **`-q`**, **`--question`**\
  Run nothing and say nothing. The exit status tells whether there is something to do.

- **`-t`**, **`--touch`**\
  Set the time of the targets, as if they had been made.

- **`-k`**, **`--keep-going`**\
  After an error, go on with all that does not need the target that failed.

- **`-S`**, **`--no-keep-going`**, **`--stop`**\
  Stop at the first error, also below a make with `-k`.

- **`-i`**, **`--ignore-errors`**\
  Pass over every error of a recipe.

- **`-o file`**, **`--old-file=file`**, **`--assume-old=file`**\
  Take this file as very old: do not make it, and make nothing because of it.

- **`-W file`**, **`--what-if=file`**, **`--new-file=file`**, **`--assume-new=file`**\
  Take this file as changed just now. With `-n` this shows what a change would bring about.

- **`-L`**, **`--check-symlink-times`**\
  Use the time of a symbolic link too, if it is newer than that of its target.

### What to read

- **`-f file`**, **`--file=file`**, **`--makefile=file`**\
  Read this makefile. `-` is standard input. Several are read one after the other.

- **`-C folder`**, **`--directory=folder`**\
  Go to this folder first. A second one is seen from the first.

- **`-I folder`**, **`--include-dir=folder`**\
  Look there for included makefiles. With the folder `-` the ones before it, and the usual ones, are forgotten.

- **`-E text`**, **`--eval=text`**\
  Read this text as part of the makefile, ahead of it.

- **`-e`**, **`--environment-overrides`**\
  The environment wins over the makefile.

- **`-r`**, **`--no-builtin-rules`**\
  Do without the built-in rules, such as the one that makes x.o from x.c.

- **`-R`**, **`--no-builtin-variables`**\
  Do without the built-in variables, such as CC, and without the rules.

### Several jobs

- **`-j [n]`**, **`--jobs[=n]`**\
  Run up to n recipes at once, or as many as there are without a number. Each make below shares them. The number can also be the next word.

- **`-l [n]`**, **`--load-average[=n]`**, **`--max-load[=n]`**\
  Start no further recipe beside another one while the load of the system is n or more. Without a number there is no such limit.

- **`-O[type]`**, **`--output-sync[=type]`**\
  Keep the output of each recipe together. The type is `line` for each line of a recipe, `target` for a whole recipe, as without a type, `recurse` for all that a make below prints, or `none`.

- **`--jobserver-style=style`**\
  How the makes share their jobs: `fifo` for a named pipe, which is the usual one, or `pipe` for the way of make before 4.4, which some older programs need.

- **`--shuffle[=how]`**\
  Go through goals and prerequisites in another order, which finds rules that forgot to name a prerequisite. It is `random` as without a word, `reverse`, `none`, or the number of a random order that make printed after an error.

### What to say

- **`-s`**, **`--silent`**, **`--quiet`**\
  Do not print the recipes.

- **`--no-silent`**\
  Print them, also below a make with `-s`.

- **`-w`**, **`--print-directory`**\
  Say which folder make works in, at the start and at the end. It does so without the option with `-C`, and below another make.

- **`--no-print-directory`**\
  Never say it.

- **`-p`**, **`--print-data-base`**\
  Print all variables and rules, after the work. With `-n` and `-q` it only prints, as in make `-qp`.

- **`-d`**\
  Print why each file is made or not, with all details: `--debug=a`.

- **`--debug[=what]`**\
  Print a part of that. The words are `basic` (as without one), `verbose`, `implicit` for the search for rules, `jobs`, `makefile` for makefiles that are made again, `print` for the recipes in spite of `-s`, `why` for the reason of each recipe, `all`, and `none`. A comma stands between two, and the first letter is enough.

- **`--trace`**\
  Print each recipe with its file, its line, and its reason: `--debug=print,why`.

- **`--warn-undefined-variables`**\
  Say so when a variable has no value.

- **`-h`**, **`--help`**\
  Print a summary, and exit.

- **`-v`**, **`--version`**\
  Print the version, and exit.

- **`-b`**, **`-m`**\
  These do nothing. Other makes have them.

## Rules

```
target ... : prerequisite ... | order-only ...
	recipe
```

Each line of a recipe begins with a tab, or with the first character of `.RECIPEPREFIX`. A recipe can also follow the prerequisites after a semicolon. Files behind the bar have to be there, but it does not matter how old they are.

A backslash in front of a blank, :, |, ;, =, or # makes that sign a part of the name, as in `a\ b` for the file 'a b'. In front of \*, ?, and \[ it asks for the file that has this sign in its name. Two of them in front of such a sign are one backslash, and the sign keeps its meaning. In \$(wildcard ...), too, a backslash keeps a blank in a name.

- **`%.o: %.c`**\
  A pattern rule. The part that % stands for is the stem, and is the same on both sides. Of several rules that fit and whose prerequisites can be had, the one with the shortest stem is taken.

- **`a.o b.o: %.o: %.c`**\
  A static pattern rule: the pattern, for these targets only.

- **`all:: x`**\
  A double-colon rule. A target can have several, each with a recipe of its own.

- **`a b &: x`**\
  Grouped targets: one run of the recipe makes all of them.

- **`.c.o:`**\
  A suffix rule, the old form of %.o: %.c. .SUFFIXES lists the suffixes that count.

- **`lib.a(x.o)`**\
  A member of an archive, as a target or a prerequisite.

A target that no rule has a recipe for is looked for in the built-in rules, which know C, C++, Fortran, Pascal, Modula-2, assembler, Lex, Yacc, TeX, Texinfo, RCS, SCCS, and archives. make `-p` shows them.

### Special targets

- **`.PHONY`**\
  Its prerequisites are names of tasks, not files. They are always made.

- **`.DEFAULT_GOAL`**\
  A variable: the target that is made when none is named.

- **`.DEFAULT`**\
  Its recipe is used for a target that no rule makes.

- **`.DELETE_ON_ERROR`**\
  Delete a target whose recipe failed after it had changed the file.

- **`.PRECIOUS`**, **`.INTERMEDIATE`**, **`.NOTINTERMEDIATE`**, **`and .SECONDARY`**\
  Which files are kept that a chain of rules made in between.

- **`.SECONDEXPANSION`**\
  Expand the prerequisites that follow a second time, when `$$@` and `$$*` are known.

- **`.ONESHELL`**\
  Give the whole recipe to one shell, not each line to its own.

- **`.SILENT`**, **`.IGNORE`**\
  As `-s` and `-i`, for their prerequisites, or for all without any.

- **`.NOTPARALLEL`**, **`.WAIT`**\
  Make the prerequisites one after the other, or finish those on the left of .WAIT first.

- **`.EXPORT_ALL_VARIABLES`**\
  Give all variables to the recipes.

- **`.SUFFIXES`**, **`.LOW_RESOLUTION_TIME`**, **`and .POSIX`**\
  As in the manual.

### Recipes

- **`@`**\
  At the start of a line: do not print it.

- **`-`**\
  Pass over an error of this line.

- **`+`**\
  Run the line also with `-n`, `-q`, and `-t`.

The shell is `/bin/sh`, or the variable SHELL of the makefile, and never that of the environment. A line that needs no shell runs as a program without one. When make is interrupted, it deletes the target that a recipe had changed, unless it is precious or phony.

## Variables

`$(name)` or `${name}` is the value, and `$$` is a dollar.

- **`name = value`**\
  Expanded when it is used.

- **`name := value`**, **`name ::= value`**\
  Expanded now.

- **`name :::= value`**\
  Expanded now, and again when it is used, with the dollars of the value kept.

- **`name ?= value`**\
  Only if it has none.

- **`name += value`**\
  Add to it, with a blank between.

- **`name != command`**\
  The output of the command.

- **`define name ... endef`**\
  A value of several lines.

- **`target: name = value`**\
  For this target and all that it needs.

`override` ahead of an assignment wins over the command line, `export` gives the variable to the recipes, `unexport` does not, `private` keeps it from the prerequisites, and `undefine` removes it. `ifeq`, `ifneq`, `ifdef`, and `ifndef`, with `else` and `endif`, leave out lines. `include` reads another makefile, and `-include` does not mind if it is missing. An included file that a rule makes is made first, and then make starts again. `vpath` with a pattern, and the variable VPATH, name folders in which prerequisites are looked for.

### Automatic variables

- **`$@`**\
  The target.

- **`$<`**\
  The first prerequisite.

- **`$^`**\
  All prerequisites, each once.

- **`$+`**\
  All prerequisites, with those that are named twice.

- **`$?`**\
  The prerequisites that are newer than the target.

- **`$|`**\
  The order-only ones.

- **`$*`**\
  The stem.

- **`$%`**\
  The member, for a target in an archive.

`$(@D)` is the folder of `$@`, and `$(@F)` its name in the folder, and so for the others.

## Functions

- **`Text`**\
  subst, patsubst, strip, findstring, filter, filter-out, sort, word, wordlist, words, firstword, and lastword. `$(name:.c=.o)` is short for patsubst.

- **`Names of files`**\
  dir, notdir, suffix, basename, addsuffix, addprefix, join, wildcard, realpath, and abspath.

- **`Conditions`**\
  if, or, and, and intcmp.

- **`Programs of functions`**\
  foreach, let, call, eval, value, origin, and flavor.

- **`The world outside`**\
  shell runs a command, and file reads or writes a file.

- **`Messages`**\
  info, warning, and error.

## Exit status

- **`0`**\
  Everything is up to date now.

- **`1`**\
  With `-q`: something is not.

- **`2`**\
  An error, in the makefile, in a recipe, or of make itself.

make ends with the signal that interrupted it, but with 1 after SIGQUIT (`Ctrl-\`).

## Environment

Each variable of the environment is a variable of the makefile, which can change it.

- **`MAKEFLAGS`**\
  Further options, as in `MAKEFLAGS=-j8`. make also gives its own options to the makes below in it, and the place of the shared jobs.

- **`GNUMAKEFLAGS`**\
  The same, for GNU Make and this one alone.

- **`MAKEFILES`**\
  Makefiles to read ahead of the others.

- **`MAKELEVEL`**\
  How many makes are above this one.

- **`TMPDIR`**\
  Where the pipe of the jobs and kept output go. `MAKE_TMPDIR` comes first. Otherwise it is `/tmp`.

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Files

- **`GNUmakefile`**, **`makefile`**, **`Makefile`**\
  The first of them is read.

- **`/usr/local/include`**, **`/usr/include`**\
  Where included makefiles are looked for last.

## Limits

- Two things are left out on purpose. There is no `load`: it takes plug-ins that are compiled against the inner C interface of GNU make, and would run other people's C code inside this program. And there is no Guile, which is a whole Scheme interpreter inside make. Debian's standard make has none either, only its package make-guile does. Here \$(guile ...) does nothing, and .FEATURES names neither. A makefile that asks .FEATURES first goes on.
- `--version` says that this is Wonderland's make. A script that looks for the words "GNU Make" at the start of the first line does not find them. `MAKE_VERSION` is 4.4.1.
- A random order of `--shuffle` with a number is another one than that of GNU Make with the same number.
- `-p` lists variables and rules in another order, and has no figures about its own tables. With `-d` and more than one job, the lines can be fewer.
- Files that a chain of rules made in between are deleted at the end in the order of their making.
- The rules of an archive member do not count for a goal with a wildcard, as in make 'lib.a(\*.o)'. A target or prerequisite of the makefile can have one.
- A file that was there before make began, and that no recipe changed, is not deleted as one in between, also when it is a second target of a pattern rule.
- Makefiles that have to be made are made one after the other. `-j` counts for what each of them needs.
- Where rules need each other in a circle, another one of the prerequisites can be dropped. The same holds for a file that groups of targets, patterns, and rules of its own make at once.
- \\; and \\= are parts of a name among the prerequisites here, as in all: a\\;b. No recipe begins there, and no variable of the target is set. In the value of a variable of a target, \\; stays as it is.
- What stands in MAKEFLAGS in the environment is taken as it is: a `$(...)` in it is not expanded.
- Some rules that need themselves without end, such as sub/%: sub/%, end with a message.

## Related

cc(1), [ar(1)](ar.md), [m4(1)](m4.md), sh(1), [touch(1)](touch.md)

[Manual page](../../userland/man/pages/man1/make.1) · [All commands](README.md)
