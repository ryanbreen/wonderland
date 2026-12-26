# Decisions

Agents wrote every line of [Wonderland](README.md), and every line of
[Breenix](https://github.com/ryanbreen/breenix) since May 2025. My part was judgment. These
are 16 decisions that shaped the result, all from 2026, including some that I got wrong.
"Decision" links to a page that states it. "Result" links to what followed.

**October 7 and November 27: Nobody may read the source of a program like the one we're
writing.** The rule began with C libraries, and then took in operating systems and every
command in Wonderland. A few permissively licensed references stayed allowed. It came late
for Breenix's kernel: for a year, our instructions had pointed agents to Linux's source.
Decision: [C
libraries](https://github.com/ryanbreen/breenix/commit/bcd51faa9f3baa590edfe5eb73189dcaa277493a),
[operating systems](https://github.com/ryanbreen/breenix/pull/3246), and [the rule
today](CLEAN-ROOM.md#the-rule).

**November 22: Breenix's tools are written in Rust, too.** Agents had built an assembler and
a linker in C overnight. "Everything needs to be rust," I wrote that morning, and by the
afternoon both had been replaced. Result: [the Rust
tools](https://github.com/ryanbreen/breenix/pull/3113).

**November 26: Write our own commands, and use nobody else's code.** The first one, `yes`,
merged the next morning, with a check that refuses outside crates. I also said that the
commands only had to run on Breenix. I reversed that on December 17, and now they are
written for Linux, macOS, and FreeBSD too. Decision: [the rules for the
code](CLEAN-ROOM.md#rules-for-the-code). Result:
[`yes`](https://github.com/ryanbreen/breenix/pull/3221) and [the first runs on macOS and
Linux](https://github.com/ryanbreen/breenix/pull/3967).

**December 15: The original program decides what is right.** We run it, record what it does,
and hold ours to that. Of some 14,500 test cases, more than 13,300 now have an answer
recorded this way. Decision: [how the recordings work](CLEAN-ROOM.md#black-box-references).
Result: [the first recorder](https://github.com/ryanbreen/breenix/pull/3770).

**December 20: BusyBox leaves Breenix.** It had been a stand-in, and on November 26 my first
idea was to rewrite all of it. Then I decided that was boring. The GNU commands are the ones
I know, so they became the target. The change removed 8,580 lines and added 3,495. Decision
and result: [the removal](https://github.com/ryanbreen/breenix/pull/4288).

**December 22: Agents may add features where programs enter the kernel.** Until then, they
could only make repairs there. "I trust our kernel enough that touching syscall isn't scary
anymore," I wrote. Filters for system calls merged the next morning. Decision: [the new
rule](https://github.com/ryanbreen/breenix/commit/2f267ca91bab21ecd6890dc094d8d8a9f2f3ef96).
Result: [the filters](https://github.com/ryanbreen/breenix/pull/4498).

**December 23: Test with scripts that strangers wrote.** None of the first 100 passed. By
the next morning all of them did, after fixes. So on December 25 I asked for ten that nobody
had prepared for, and eight matched. Result:
[none](https://github.com/ryanbreen/wonderland/pull/91), [all
100](https://github.com/ryanbreen/wonderland/pull/166), and [eight of
ten](https://github.com/ryanbreen/wonderland/pull/435).

**December 23: Match the versions in Debian stable, by name.** Most commands were already
held to them. Most of the others followed that night, with 260 new test cases, and `gawk`
went back from 5.4.2 to 5.2.1. Decision: [the
goal](https://github.com/ryanbreen/wonderland/pull/106). Result: [the move to Debian
13](https://github.com/ryanbreen/wonderland/pull/145).

**December 23: A missing feature is a "not yet".** A report on `curl` listed features we
don't have. "That means we don't have YET," I wrote. That evening, our `curl` listed [4
protocols](https://github.com/ryanbreen/wonderland/blob/fa56403276755b51ef4d61d0a97a207fd2497efa/userland/curl/src/lib.rs#L552).
Two days later, it lists
[30](https://github.com/ryanbreen/wonderland/blob/999e7b0dd1e665abe7fcb9232b0065369a9db82d/userland/curl/src/help.rs#L95).

**December 24: A step in how we work is waste until it proves its worth.** It has to show a
measured benefit or a real bug it caught. Only the clean room is exempt. Recording the 39
cases of `xargs` went from 19.6 seconds of processor time to 1.5. Decision: [an early
case](https://github.com/ryanbreen/breenix/pull/2742), from November 5. Result: [one
container instead of 39](https://github.com/ryanbreen/wonderland/pull/221).

**December 24: The date doesn't matter.** I'm mostly doing this on a dare, from me to me, to
see how far we can chase this rabbit. What matters is the quality, and how fast it keeps
getting better. So nothing gets started, dropped, or cut short to make a date.

**December 24: Code written after a look at another project's source is thrown out.** An
agent that has seen neither that source nor our first version writes it again. It has
happened to `gawk`'s editing in place and to how `cp` keeps a file's attributes. Our first
account of `gawk` was wrong, and [the
correction](https://github.com/ryanbreen/wonderland/pull/94) says so. Decision: [where the
rule was broken](CLEAN-ROOM.md#where-the-rule-was-broken). Result:
[`gawk`](https://github.com/ryanbreen/wonderland/pull/246) and
[`cp`](https://github.com/ryanbreen/wonderland/pull/252), written again.

**December 25: Our own programs don't run on my Mac.** It builds them, and they run in a
virtual machine or a container. That day, we found that a test of `fuser` could kill
Docker's own virtual machine. Result: [the test,
fixed](https://github.com/ryanbreen/wonderland/pull/426), and [tests that can start in a
virtual machine](https://github.com/ryanbreen/wonderland/pull/446).

**December 25: Breenix is under the GPL.** A day earlier, I had chosen MIT or Apache-2.0, to
match Wonderland. That lasted six hours after it merged. Plenty in Breenix was inspired by
Linux, and some of it rose to the level of ports, so it makes sense to stay with Linux's
license. Wonderland stays under MIT or Apache-2.0. Decision: [the first
choice](https://github.com/ryanbreen/breenix/pull/4537), [the
GPL](https://github.com/ryanbreen/breenix/pull/4572), and
[why](https://github.com/ryanbreen/breenix#why-the-gpl).

**December 25: Bug reports, not code contributions.** It's easier for us to write the code
than to find a stopping point to review and merge someone else's. At first, the README said
that a good report could go straight into the engine that built Wonderland. Five minutes
later, I changed that: nothing picks up an issue by itself, and I decide what goes in.
Decision: [bug reports](https://github.com/ryanbreen/wonderland/pull/437) and [who
decides](https://github.com/ryanbreen/wonderland/pull/439).

**December 25: Nine of Wonderland's oldest pieces were [written
again](https://github.com/ryanbreen/wonderland/pull/460).**
[`PROVENANCE.md`](PROVENANCE.md#pieces-older-than-the-clean-room-rule) lists the 21 pieces
that are older than the clean-room rule, and what the record says of each.
