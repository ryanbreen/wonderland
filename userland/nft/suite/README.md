# nft cases

The reference is nft 1.1.3 of Debian 13. Its output was captured by `tools/bcapture` in networks of their own, and the
cases that change something also hold the rules that the kernel had afterwards, as the reference lists them. The messages
have the words and the marks of the reference, because scripts read them. Every process number in the output is replaced
by `{time}`, because it is another one each time.

| Fixtures | What is in them |
| --- | --- |
| `rulesets`, `rulesets-listed` | Whole rulesets for real uses, such as a web server, a home router, port knocking, and load balancing, written for this suite. The first is read from those files, and the second from what the reference lists for them |
| `rules`, `rules-listed` | One rule for every match and statement in each family. Rules that our list writes out in full are only in `rules` and in `own-listed` |
| `random-1` to `random-3`, and `-check` | 60 rulesets from a generator |
| `objects` | Sets, maps, counters, quotas, limits, and the other things with a name, in every way of listing them |
| `wrong`, `wrong-rules` | Mistakes, with their line, their column, and the marks below it |
| `lines` | Mistakes over several lines, and those that are told only where there is no other |
| `mistakes` | Comparisons that can't be |
| `words` | `describe` |
| `join` | Rules that `-o` joins into sets, maps of verdicts, and maps of addresses |
| `change-*` | Commands that change what is there, one transaction each, some of which the kernel refuses in the middle |
| `own`, `own-*`, `change-reset-*` | Sets, ranges, shifts, writes, and names in quotes, the lists of them after they were read again, rules that `-o` joins in part or not at all, and `reset`. These cases have the output of our program: what a match says for sure decides which checks a rule gets, a list has every check that its rule needs to be read back as the same, `-c` changes nothing, one mistake sends nothing, and a reset comes after a plain list and beside nothing but lists |

A replay asks no kernel. It answers nft with the messages that the kernel sent in the capture, which are in the file
`kernel` of a fixture, and compares what nft sends with what it sent there.

The kernel of the capture has no quotas, no synproxy, no helpers of connections, no sockets, no IPsec, and no flowtables, so
no case holds rules with them. They were compared by hand on Debian 13's own kernel. The published examples of the
reference and of its documentation were compared by hand too, and aren't here, because their licenses don't allow
it.

`src/damage.rs` damages the kernel's messages, texts, and JSON by the thousand, and nothing may panic. `src/trips.rs` makes rules by
the thousand from parts that say something about each other, with a fixed seed. Each is compiled, listed, and compiled again from the
list, as text and as JSON, and must be the same steps. `src/join.rs` lets packets with every value meet
rules and what `-o` makes of them, and the same must be done to each.
