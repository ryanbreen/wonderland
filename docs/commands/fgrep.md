<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fgrep.1. Do not edit it by hand. -->

# fgrep

Search records for literal strings.

Compared with **GNU Grep 3.11**, the version in Debian 13, in all of its [3 test cases](../../userland/fgrep/suite).

> [!NOTE]
> **Limits:** The name of a locale that is not installed counts as UTF-8.
>
> The lines of context near a line that is not text in this locale differ from the original's: see [grep(1)](grep.md).

## Examples

Find text that has special characters, as it is.

```sh
fgrep -n '[done]' events
```

## Usage

```
fgrep [OPTION]... PATTERN [FILE]...
```

The matcher starts in grep `-F` mode. A dot or bracket stands for itself. Selecting a different matcher is an error.

Read lines from files or standard input. Exit 0 for a selection, 1 for none or 2 for trouble. A successful `-q` search takes precedence over earlier errors.

## Options

- **`-e PATTERN`**, **`-f FILE`**\
  Add patterns directly or one per line from a file. A record can match any of them.

- **`-i`**, **`-y`**, **`-v`**, **`-w`**, **`-x`**\
  Fold case with `-i` or `-y` (`--no-ignore-case` cancels it), invert selection, require word boundaries or match only complete records.

- **`-c`**, **`-l`**, **`-L`**, **`-o`**\
  Print counts, names of files with or without selections, or each nonempty matching span.

- **`-q`**, **`--silent`**, **`-s`**, **`-m N`**\
  Stop quietly on a match, hide file errors or limit selections per input.

- **`-n`**, **`-b`**, **`-H`**, **`-h`**, **`-T`**\
  Prefix record numbers or byte offsets, show or hide filenames or align text with tabs. `--label=NAME` gives standard input a name.

- **`-A N`**, **`-B N`**, **`-C N`**\
  Show following, preceding or surrounding records. Choose `--group-separator=TEXT` or `--no-group-separator` between groups.

- **`-r`**, **`-R`**, **`-d ACTION`**, **`-D ACTION`**\
  Recurse following only operand links or all links. Directories allow read, skip or recurse. Devices allow read or skip.

- **`--include=GLOB`**, **`--exclude=GLOB`**, **`--exclude-dir=GLOB`**\
  Limit names during traversal. `--exclude-from=FILE` reads exclusion patterns.

- **`-a`**, **`-I`**, **`-U`**, **`--binary-files=TYPE`**\
  Read binary data as text, treat it as having no matches or use native byte input. TYPE is binary, text or without-match.

- **`-z`**, **`-Z`**\
  Use NUL records with `-z` or end printed filenames with NUL using `-Z`.

- **`--color[=WHEN]`**, **`--colour[=WHEN]`**, **`--line-buffered`**\
  Apply `GREP_COLORS` always, never or automatically. Use line buffering to flush each result.

## Environment

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Related

[grep(1)](grep.md), [egrep(1)](egrep.md)

[Manual page](../../userland/man/pages/man1/fgrep.1) · [All commands](README.md)
