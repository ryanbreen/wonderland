<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/grep.1. Do not edit it by hand. -->

# grep

Search records for matching patterns.

Compared with **GNU Grep 3.11**, the version in Debian 13, in 226 of its [231 test cases](../../userland/grep/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Look for a word in the Rust files below src, in small or capital letters, with line numbers.

```sh
grep -rin --include='*.rs' TODO src
```

Show two lines before and after each match.

```sh
grep -C 2 'panic' server.log
```

List the files that have a word.

```sh
grep -rlw main src
```

Leave out comments and empty lines.

```sh
grep -Ev '^(#|$)' settings.conf
```

## Usage

```
grep [OPTION]... PATTERN [FILE]...
```

Use basic expressions by default. `-E` selects extended syntax, `-F` literal text, `-G` basic syntax, and `-P` Perl-style matching. Conflicting matchers fail. `-P` accepts one pattern only, in the syntax of pcre2pattern(3) but for what [Limits](#limits) names.

Read lines from files or standard input. Exit 0 for a selection, 1 for none, or 2 for trouble. A successful `-q` search takes precedence over earlier errors.

A repetition that starts an extended expression or one of its branches has nothing to repeat. A warning says so, and the search goes on without it. An interval there that ends before it begins, as in {3,2}, is text, and one above 32767 is an error. The original can find other text for `-o`, `-w`, and back references after such an interval than the lines it selects without them.

## Options

- **`-e PATTERN`**, **`-f FILE`**\
  Add patterns directly or one per line from a file. A record can match any of them.

- **`-i`**, **`-y`**, **`-v`**, **`-w`**, **`-x`**\
  Fold case with `-i` or `-y` (`--no-ignore-case` cancels it), invert selection, require word boundaries, or match only complete records.

- **`-c`**, **`-l`**, **`-L`**, **`-o`**\
  Print counts, names of files with or without selections, or each nonempty matching span.

- **`-q`**, **`--silent`**, **`-s`**, **`-m N`**\
  Stop quietly on a match, hide file errors, or limit selections per input.

- **`-n`**, **`-b`**, **`-H`**, **`-h`**, **`-T`**\
  Prefix record numbers or byte offsets, show or hide filenames, or align text with tabs. `--label=NAME` gives standard input a name. The old `-u` does nothing but warn.

- **`-A N`**, **`-B N`**, **`-C N`**\
  Show following, preceding, or surrounding records. Choose `--group-separator=TEXT` or `--no-group-separator` between groups.

- **`-r`**, **`-R`**, **`-d ACTION`**, **`-D ACTION`**\
  Recurse following only operand links or all links. Directories allow read, skip, or recurse. Devices allow read or skip. The files of a directory come in the order the file system gives them.

- **`--include=GLOB`**, **`--exclude=GLOB`**, **`--exclude-dir=GLOB`**\
  Limit names during traversal. `--exclude-from=FILE` reads exclusion patterns. An excluded file that is named as an operand is still opened first, so that a missing one is reported, and a FIFO without a writer makes grep wait, unless `-D` skip is given.

- **`-a`**, **`-I`**, **`-U`**, **`--binary-files=TYPE`**\
  Read binary data as text, treat it as having no matches, or use native byte input. TYPE is binary, text, or without-match. A file is binary from its first block of 96 KiB with a NUL byte on. Lines that match before that block are printed, and a line that matches after it gives a message in place of the text.

- **`-z`**, **`-Z`**\
  Use NUL records with `-z` or end printed filenames with NUL using `-Z`.

- **`--color[=WHEN]`**, **`--colour[=WHEN]`**, **`--line-buffered`**\
  Apply `GREP_COLORS` always, never, or automatically. Another WHEN shows the help. Use line buffering to flush each result.

## Environment

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first one that is not empty sets what a character is. In `C` and `POSIX`, and without any of them, each byte is one, and those outside ASCII are in no class and have no case. Otherwise text is UTF-8, also under a name that the original does not find installed and reads as C.

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose sequence says what is in a range. In that of a language, such as `en_US.UTF-8` on Linux, all small letters of a script come first there, each with its accents, and then its capital letters, so \[a-c] also has á, but not B. \[0-9] has the ten digits alone, unless the set has another range or starts with ^. A range with an end that has no place is an error. In C, POSIX, and C.UTF-8, on a system without such files, and with `-P`, a range goes by the numbers of the characters.

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Limits

After a selected line that is not text in this locale, the lines of context that `-A`, `-B`, or `-C` asks for are printed as usual. The original leaves some of them out, and with `-A` it can print lines before the selected one instead, from the place where its last read of the file began. Where a line of context is itself not text, it is left out here, and the original can print `--` there.

These items of the syntax of `-P` are refused with an error, and the original accepts them:

- script runs, (\*sr:...) and (\*asr:...), and scans of a group, (\*scs:...);
- the classes with operators, (?\[...]);
- the settings (\*CR), (\*CRLF), (\*ANYCRLF), (\*ANY), (\*NUL), `(*TURKISH_CASING)`, and `(*LIMIT_MATCH=...)` at the start of a pattern.

The classes of `-P`, such as \\w and \[\[:alpha:]], hold ASCII characters alone, as in the original, unless the pattern starts with (\*UCP). The properties that \\p names are those of Unicode 17, and the original has Unicode 16.

A verb that the search meets again on its way back, as in a+(\*PRUNE)c|ab, ends the attempt at that start of a match, as pcre2pattern(3) says. The original goes on with the other branch at some starts, unless the pattern begins with `(*NO_JIT)`.

A search with `-P` that needs too many steps, such as one for nested repetitions, ends with an error, as in the original. The number of steps differs, and a pattern such as ^(a+)+\$ needs few here.

A search with a back-reference ends with an error when one record takes more than 50 million steps, as records of many thousand characters can. The original has no such limit.

A range with an end outside ASCII, such as one from a-grave to u-umlaut, goes by the numbers of the characters in C.UTF-8. The original refuses it there.

An equivalence class such as \[\[=a=]] has that letter in both cases and with its accents where the locale of a language is installed as a compiled file, as on Linux. On other systems it has its one character alone. An element of several characters, such as \[\[.ch.]] in Czech, is refused everywhere.

With `-E`, a ^ or \$ with \* or ? after it need not match, and such an operator changes nothing after \\b, \\B, \\\<, or \\>. The original does so for most patterns, and differs between locales and with `-o`. Without `-E`, \\b, \\B, \\\<, and \\> take no such operator.

A back-reference to a group that a repetition with a bound took from an empty text, as in (\$)+\\1 or (b\*){2}\\1, matches an empty text, as POSIX says. The original finds nothing for these, and does match (b\*)+\\1. A round without text right after one with text does not count, so \\2 is the last field in ((\[^,]\*)\*,){2}\\2. The original lets it be empty too.

In UTF-8, no pattern matches the bytes of a surrogate (U+D800 to U+DFFF) or of a code above U+10FFFF. In the original an expression such as a\[^x]b matches the second kind.

With `-i` and without `-P`, the nine old shapes of Cyrillic letters, U+1C80 to U+1C88, are letters without case. In the original one of them in a pattern also stands for the letter of today, and that letter stands for it only in a line that has the letter of today too.

With `-o` and `-w`, the original can print a text of a list that starts where the last one ended, without a look at the letter before it. Here a word starts after no letter.

With `-w`, the original does not take an empty match where a longer one starts that ends next to a word, so that -\* does not select `-1` there. It does here.

With `-w`, `-x`, and `-o` together, a match that ends in a blank is followed by one more empty line in the original, and not here.

## Related

[egrep(1)](egrep.md), [fgrep(1)](fgrep.md), [find(1)](find.md)

[Manual page](../../userland/man/pages/man1/grep.1) · [All commands](README.md)
