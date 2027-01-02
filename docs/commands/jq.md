<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/jq.1. Do not edit it by hand. -->

# jq

Filter, change, and format JSON.

Compared with **jq 1.7.1**, the version in Debian 13, in 100 of its [104 test cases](../../userland/jq/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Language](#language) · [Functions](#functions) · [Modules](#modules) · [Colors](#colors) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Limits](#limits) · [Hosts](#hosts) · [Related](#related)

## Examples

Format a file.

```sh
jq . data.json
```

Make a table of an array of objects.

```sh
jq -r '.[] | [.name, .age] | @csv' people.json
```

Change one member, and take another away.

```sh
jq '.version = "2.0" | del(.private)' package.json
```

Make an object from the values of a shell, with the quotes that it needs.

```sh
jq -n --arg user "$USER" '{user: $user, time: (now | todate)}'
```

Count the lines of a log by their level.

```sh
jq -s 'group_by(.level) | map({level: .[0].level, count: length})' log.jsonl
```

Pick lines.

```sh
jq -c 'select(.status >= 500)' requests.jsonl
```

Lay one file over another.

```sh
jq -s '.[0] * .[1]' defaults.json mine.json
```

## Usage

```
jq [OPTION]... FILTER [FILE]...
```

Read JSON values from each FILE, or from standard input, give them to FILTER one after another, and write each result, indented and one after another. The filter . gives each value as it is, so jq . only formats. A file can hold any number of values, with white space or nothing between them.

A filter is a small program: `.name` takes a member of an object, .\[] all members, and a | sends the results of one filter to the next. See [Language](#language). Put it in single quotes, so that the shell leaves it alone. The first word that is no option is the filter.

## Options

Letters can be joined, as in `-rc`. A long option is written in full.

- **`-n`**, **`--null-input`**\
  Run the filter once, with null as its input. The values of the files are there for input and inputs.

- **`-R`**, **`--raw-input`**\
  Take each line as a string, and not as JSON.

- **`-s`**, **`--slurp`**\
  Make one array of all values and run the filter once. With `-R`, make one string of all text.

- **`--stream`**\
  Take each value apart while it is read: \[PATH, LEAF] for each value that holds no others, and \[PATH] at the end of each array and object. Files larger than the memory can be read so. With `-n`, fromstream(inputs) puts values together again.

- **`--stream-errors`**\
  As `--stream`, and broken JSON gives an array with the message and the path to its place.

- **`--seq`**\
  Write a record separator, U+001E, before each result, and read values that begin with one (RFC 7464). A string that `-r` writes as its text gets none.

- **`-c`**, **`--compact-output`**\
  Write each result on one line, without spaces.

- **`-r`**, **`--raw-output`**\
  Write a string as its text, without quotes and escapes.

- **`-j`**, **`--join-output`**\
  As `-r`, without a newline after each result.

- **`--raw-output0`**\
  As `-r`, with a NUL byte in place of each newline, for xargs `-0`. A string with a NUL in it is an error.

- **`-a`**, **`--ascii-output`**\
  Write all characters outside ASCII as \\u escapes.

- **`-S`**, **`--sort-keys`**\
  Write the members of each object in the order of their names.

- **`--tab`**\
  Indent with a tab for each level.

- **`--indent N`**\
  Indent with N spaces, from 0 to 7. With 0, the result is on one line.

- **`-C`**, **`--color-output`**, **`-M`**, **`--monochrome-output`**\
  Write with colors, or without any. By default there are colors on a terminal. See [Colors](#colors).

- **`--unbuffered`**\
  Write out each result at once.

- **`-f`**, **`--from-file`**\
  Read the filter from a file. The first word that is no option is its name, wherever `-f` is. So a script can begin with `#!/usr/bin/jq` `-f`.

- **`-L DIRECTORY`**, **`-LDIRECTORY`**\
  Look for modules in DIRECTORY. May be repeated.

- **`--arg NAME VALUE`**\
  Set the variable `$NAME` to VALUE, a string.

- **`--argjson NAME JSON`**\
  Set `$NAME` to a JSON value.

- **`--slurpfile NAME FILE`**\
  Set `$NAME` to an array of all JSON values in FILE.

- **`--rawfile NAME FILE`**\
  Set `$NAME` to the text of FILE.

- **`--args`**, **`--jsonargs`**\
  Take the words that follow the filter as strings, or as JSON values, and not as files. They are in `$ARGS.positional`, and all named ones in `$ARGS.named`.

- **`-e`**, **`--exit-status`**\
  Let the last result choose the exit status. See [Exit status](#exit-status).

- **`-h`**, **`--help`**\
  Print a summary of the options, and at its end the version of this jq.

- **`-V`**, **`--version`**\
  Print jq-1.7, as Debian's jq does: the version of the language, whose number many scripts take out of this line. This jq is Wonderland's, and its own version is at the end of `--help`.

- **`--build-configuration`**\
  Print what this jq was built for, which is also in `$JQ_BUILD_CONFIGURATION`.

- **`--run-tests [FILE] [--skip N] [--take N]`**\
  Run the tests in a file, or in the standard input, and end with 1 if one of them fails. A test is a line with a filter, a line with its input, and a line for each result that it has to give. An empty line or a comment ends it. After a line %%FAIL comes a filter that must not compile, and its message; after %%FAIL IGNORE MSG, the message can be any. Skip the first N tests, or run no more than N. Options that are to hold for the tests come before this one.

- **`--`**\
  End the options.

## Language

Each filter takes one value and gives any number of results: none, one, or many. A filter in the place of an operand is run for all of its results, so (1, 2) + (10, 20) gives four sums.

- **`.`**\
  The input itself. .. is it and all values within it.

- **`.NAME`**, **`."NAME"`**, **`.[EXPRESSION]`**\
  The member of an object with that name, or null if there is none. A number takes the element of an array, counted from 0, or from the end if it is negative.

- **`.[FROM:TO]`**\
  A part of an array or a string. Either end can be left out.

- **`.[]`**\
  All elements of an array, or all values of an object, one after another.

- **`F?`**\
  The results of F without its errors, as with try F. After .\[EXPRESSION], .\[FROM:TO], .NAME, or .\[], only an error of that step is left out: in A.b?, one of A is told.

- **`A,B`**\
  The results of A, then those of B, for the same input.

- **`A | B`**\
  Give each result of A to B.

- **`[F]`**\
  An array of all results of F.

- **`{NAME: F,(F): F}`**\
  An object. {a, `$b`, "c d", `@base64` "e"} is short for the members of the input or the variables with these names.

- **`+ - * / %`**\
  Add numbers, join strings and arrays, and merge objects, where the right side wins; null adds nothing. `-` also takes elements out of an array. \* repeats a string, and merges objects in all depths. / also splits a string. % works with whole numbers.

- **`== != < <= > >=`**\
  Compare any two values. The order is null, false, true, numbers, strings by codepoint, arrays, and objects.

- **`and`**, **`or`**, **`not`**\
  Truth. Only false and null are not true. not is a function: F | not.

- **`A // B`**\
  The results of A that are neither false nor null, or B if there is none.

- **`if A then B elif C then D else E end`**\
  A choice for each result of A. Without else, the input itself.

- **`try F catch G`**\
  Give the message of an error in F to G. Without catch, say nothing of it. break `$NAME` leaves label `$NAME` | F.

- **`F as $NAME | G`**\
  Run G for each result of F, with the variable set to it. A pattern takes a value apart: . as `[$a`, {b: `$c`, `$d}]` | F. With several patterns between ?//, the next one is tried when one fails.

- **`reduce F as $NAME (START; NEXT)`**\
  Begin with START, and let NEXT make a new value for each result of F. foreach F as `$NAME` (START; NEXT; SHOW) gives SHOW for each step, or the value itself without it.

- **`def NAME: F; def NAME(f; $x): F;`**\
  Define a function. A parameter is itself a filter, which runs where the function uses it, and `$x` is the value of one. A function that ends in a call of itself takes no more memory for it, however often it does.

- **`"text \(F) text"`**\
  A string with results in it. `@FORMAT` "\\(F)" writes each of them in a format.

- **`PATH = F`**, **`PATH |= F`**, **`PATH += F`**\
  The input with other values at all places that PATH leads to. |= gives F the old value, and takes the place away if F gives nothing. = and the operators +=, -=, \*=, /=, %=, and //= give F the input itself.

- **`$__loc__`**, **`$ENV`**, **`$ARGS`**\
  The file and line of these words in the program, the environment, and the arguments.

- **`# COMMENT`**\
  The rest of a line. In a file that begins with #!, a second line that is a comment and ends in a backslash hides the third, which can be for the shell: exec jq `-f` `"$0"` `"$@"`

From loose to tight, the operators are | and as, then the comma, //, the assignments, or, and, the comparisons, + and `-`, and \*, /, and %.

## Functions

A name with several forms has their arguments behind it. f stands for a filter, and all others are values.

- **`Values`**\
  type, length, utf8bytelength, not, tojson, fromjson, tostring, tonumber, empty, error, error(message), halt, `halt_error`, `halt_error(status)`, and select(f). arrays, objects, iterables, booleans, numbers, strings, nulls, values, scalars, normals, and finites let only their kind through.

- **`Arrays and objects`**\
  keys, `keys_unsorted`, has(key), in(object), map(f), `map_values(f)`, add, any, all, any(f), all(f), any(f; g), all(f; g), flatten, flatten(depth), range(end), range(from; end), range(from; end; step), sort, `sort_by(f)`, `group_by(f)`, unique, `unique_by(f)`, min, max, `min_by(f)`, `max_by(f)`, reverse, contains(b), inside(b), index(x), rindex(x), indices(x), bsearch(x), first, last, nth(n), transpose, combinations, combinations(n), `to_entries`, `from_entries`, `with_entries(f)`, and walk(f). The f of the functions with `_by` can give several results, which are compared one after another.

- **`Paths`**\
  path(f), paths, paths(f), getpath(path), setpath(path; value), del(f), delpaths(paths), pick(f), tostream, fromstream(f), and `truncate_stream(f)`.

- **`Flow`**\
  first(f), last(f), nth(n; f), limit(n; f), until(end; next), while(condition; next), repeat(f), recurse, recurse(f), recurse(f; condition), isempty(f), IN(f), IN(f; g), INDEX(f), INDEX(f; key), JOIN(index; key), JOIN(index; f; key), and JOIN(index; f; key; make).

- **`Strings`**\
  split(text), join(text), startswith(text), endswith(text), ltrimstr(text), rtrimstr(text), explode, implode, `ascii_downcase`, and `ascii_upcase`.

- **`Regular expressions`**\
  test(re), match(re), capture(re), scan(re), split(re; flags), splits(re), sub(re; f), and gsub(re; f), each also with flags as its last argument. match gives an object with offset, length, string, and captures, whose numbers count characters. capture gives the named groups, (?\<name>...), as an object, which is also the input of f. The flags are g for all matches, i for either case, x for white space and comments in the pattern, p to let . match a newline, n to leave out empty matches, l for the longest match of the text, and the first of those that are as long, and s, which changes nothing. \\w, \\s, \\d, and classes such as \[\[:alpha:]] know the letters, spaces, and digits of all languages. \\p{NAME} is a character with a property, such as \\p{Letter}, \\p{Lu}, \\p{Punct}, \\p{Emoji}, or that of a script, \\p{Greek}, and \\p{^NAME} is any other one. \\X is a whole character with its marks, and \\y a place between two of these.

- **`Formats`**\
  `@text`, `@json`, `@csv`, `@tsv`, `@html`, `@uri`, `@sh`, `@base64`, `@base64d`, and format(name).

- **`Dates`**\
  now, todate, fromdate, todateiso8601, fromdateiso8601, strptime(format), strftime(format), strflocaltime(format), mktime, gmtime, and localtime. A time is a number of seconds since 1970. Broken down, it is an array of the year, the month from 0, the day, the hour, the minute, the second, the day of the week, and the day of the year.

- **`Numbers`**\
  floor, ceil, round, trunc, rint, nearbyint, abs, fabs, sqrt, cbrt, pow(x; y), exp, exp2, exp10, pow10, expm1, log, log2, log10, log1p, logb, significand, frexp, modf, ldexp(x; e), scalb(x; e), scalbln(x; e), sin, cos, tan, asin, acos, atan, atan2(y; x), sinh, cosh, tanh, asinh, acosh, atanh, hypot(x; y), fmin(x; y), fmax(x; y), fma(x; y; z), fmod(x; y), fdim(x; y), drem(x; y), remainder(x; y), copysign(x; y), nextafter(x; y), nexttoward(x; y), erf, erfc, gamma, lgamma, `lgamma_r` (the logarithm and the sign), tgamma, j0, j1, jn(n; x), y0, y1, yn(n; x), infinite, nan, isinfinite, isnan, isfinite, and isnormal.

- **`Input and output`**\
  input, inputs, debug, debug(f), stderr, `input_filename`, `input_line_number`, env, builtins, modulemeta, `get_search_list`, `get_prog_origin`, and `get_jq_origin`. debug and stderr write their input to standard error and give it on. What debug writes has the colors, the order of names, and the escapes of the results, but is always one line.

A number keeps all its digits as long as the program only passes it on: 100000000000000000001 and 1.50 stay as they are. Arithmetic makes a double of it, with about 17 digits.

## Modules

import "PATH" as NAME; makes the functions of a file usable as NAME::function, include "PATH"; adds them without a prefix, and import "PATH" as `$NAME`; reads the JSON values of a file into `$NAME`. These lines come first in a program. PATH has no ending: a/b is a/b.jq, a/b/b.jq, or a/b.json for values. It is looked for in the directories of `-L`, or else in `~/.jq`, ../lib/jq, and ../lib beside the program jq. {search: "DIRECTORY"} after the name looks there first, counted from the file with the import. A module can begin with module {...};, which modulemeta shows.

If `~/.jq` is a file, its functions are there in every program.

## Colors

`JQ_COLORS` holds up to eight fields with colons between them, each the numbers of an SGR sequence, such as 0;31: null, false, true, numbers, strings, arrays, objects, and the names in objects. Fields that are left out keep their color.

## Environment

- **`JQ_COLORS`**\
  The colors. See above.

- **`NO_COLOR`**\
  If it is set and not empty, there are no colors without `-C`.

- **`HOME`**\
  Where `.jq` is.

- **`TZ`**\
  The time zone of localtime and strflocaltime.

## Exit status

0 if all went well, 2 for a wrong option or a file that cannot be read, 3 for a filter that is not valid, and 5 after an error of the filter or in the JSON text. An error of the filter ends the work on one input, and the next one follows; the status is that of the last input. Broken JSON ends the program. With `-e`, 1 if the last result was false or null, and 4 if there was none. `halt_error` ends with 5 or its own number.

## Notes

These differ from the reference on purpose:

- index, rindex, and indices count the characters of a string, as length and .\[FROM:TO] do. The reference counts bytes, so that what is cut there is wrong after a letter outside ASCII.
- With `--seq`, a broken text is reported, and the ones after it are read. The reference leaves some of them out without a word. A file that is cut off is also reported after one that cannot be read.
- A letter after a character that is cut off stays there, as in a file in Latin-1. The reference takes it away at the end of a text. In `-R`, a newline after such a character ends the line.
- Values can be nested to any depth once they are made, written, and compared. The reference stops or writes something else beyond 10,000 levels.
- Times before 1970 with a fraction round down, strflocaltime names the zone and its offset from UTC as they are, and todate makes a valid date of a 14th month. So does strptime for a week or a day beyond the ends of its year. A format that is no string is an error that can be caught.
- A pattern that can match nothing does so once at each place, also after characters of several bytes.
- path(reduce ...) and path(foreach ...) give the path, however many steps there are.
- sort, unique, `group_by`, and what else puts values in order have one order for all numbers. A calculated number has the place there of what jq prints for it, and is not the same as a written one that only rounds to it, as one of 17 digits or more can. So the results do not depend on where each one was. The operators, such as == and \<, take a calculated number for each written one that rounds to it, as in the reference: for 1234567890123456789, . == floor is true. The infinite number is greater than 1e1000.
- A name of a group that is no plain word, as in (?\<a-b>x), can also be used in \\k\<a-b>.
- A program may have carriage returns at the ends of its lines, and jq says so when all it was given is a directory.

## Limits

In a regular expression, (?\~|...) and the blocks of Unicode, as in \\p{InCyrillic}, are errors. With the flag i, ss in a pattern matches the German sharp s, but not where a parenthesis stands between the two, as in (?:s)s.

JSON text can have 256 levels, as in the reference. A number whose exponent is below `-999999999` is read as 0. The last digit of the results of sin, exp, and their kind can differ from one system to another. The gamma, error, and Bessel functions give the nearest number on all systems, so the last digits can differ from the reference's. All values of the files behind one that cannot be opened or read are still taken, and the name of each such file is reported. With `--stream`, the last event of a file that does not end in a newline counts with `--slurp` too, and an error there names the file. Letters behind a cut character of UTF-8 at the end of a text stay. After a mistake in a filter, the original can report more mistakes that follow from it.

## Hosts

On all systems, memory and the size of the stack bound how deep a function can call itself where the call is not its last step.

## Related

[gawk(1)](gawk.md), [sed(1)](sed.md), [grep(1)](grep.md), [curl(1)](curl.md), [xargs(1)](xargs.md)

[Manual page](../../userland/man/pages/man1/jq.1) · [All commands](README.md)
