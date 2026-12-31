# bu-pcre

Compile once with `Regex::new` and call `find` per UTF-8 record. The result
is a half-open byte range, including the possibility of an empty match.
For repeated searches use `find_at` with a byte offset in the original
record to preserve lookbehind and anchors. Advance past a scalar after
an empty match. A caller must report `Error::Limit` as a matching error.

The grammar follows [pcre2pattern](https://www.pcre.org/current/doc/html/pcre2pattern.html)
and [pcre2syntax](https://www.pcre.org/current/doc/html/pcre2syntax.html)
for the grep subset. See [GNU grep programs](https://www.gnu.org/software/grep/manual/html_node/grep-Programs.html)
for digit handling. `\d`, `\w`, `\s`, `\b`, and the POSIX classes know ASCII
alone unless the pattern starts with `(*UCP)`, as in Debian stable's grep. Case
folding and the properties of `\p` use the repository's Unicode data. The
[page of grep](../../../docs/commands/grep.md) lists what the parser refuses:
script runs, scans of a group, the classes of `(?[...])`, and a few settings at the
start of a pattern. Regenerate both tables with `python3 generate.py` from this directory.

A lookbehind can go back 255 characters. With `Regex::with_any_lookbehind` it can have no
limit. Then a look from its end back to its start finds the nearest place where its text can
start, and ends where nothing of the pattern fits. A place from which that led nowhere is kept,
so that the next look ends there too. Pattern
nesting is limited to 250 groups. The matcher counts work across candidate
starts, including failed paths and assertions. `search` accepts an explicit
step limit. There is also a ceiling on saved frames, choices, and capture
history. Both limits return the same error, and so does a call that runs
into itself at the same place. Nothing in the matcher recurses: the end of an
atomic group, of an assertion, and of a call is a task on its stack, which drops
the choices since its start or keeps them. A verb is a choice that stops
the way back when it is reached.

When all alternatives select the same mandatory literal with the same
case folding, the search rejects records missing it. For ordinary
backtracking, it skips starts too far from the first occurrence to
reach it, using the longest possible prefix across alternatives.
An unknown or unbounded prefix disables this skip. A pattern that cannot
match empty text has a table of the bytes that a match can start with, and
the search skips the others.
A repeated character is taken in one step, and given back one by one, down
to a place where the literal or class after it fits.
A leading `.*` needs one attempt per line, or one per search in dotall
mode. Without backreferences, calls, conditions, and verbs, the matcher keeps a
bit for each outer unbounded repeat and byte offset once the minimum
is met, in up to 32 MiB. This includes loops inside ordinary groups that run exactly
once.

For a single alternative starting with a bounded character repeat
with a positive minimum and maximum above one, the search slides a
window over each matching run. It tries the first window's exits in
greedy or lazy order. Each subsequent window adds only one possible
suffix position. The prefix leaves captures untouched, so a failed
suffix at the same position stays failed even with backreferences.
Other bounded repeats and loops inside repeated groups retain ordinary
backtracking.

The binary adapts suite input to this API. To refresh the GNU fixtures,
use bcapture on a suite copy with the manifest binary set to `grep`,
then copy back the golden directory including ORACLE.
