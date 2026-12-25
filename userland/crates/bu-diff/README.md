# bu-diff

Use `compare` on two byte slices, then `different` for the status and
`render` for the output. Supply the two complete labels and resolve color
against the output terminal before rendering. Pass a line predicate for
compiled `-I` expressions. The predicate sees original bytes without LF,
after any requested CR stripping.

Before the search, `candidates` leaves out the lines that the other file lacks, and sets
aside lines that occur too often there. A line is too frequent when the other file holds
it more than 5 times. The limit is 10 when its own file has 256 lines or more between the
common ends, and doubles each time that this length grows fourfold. A frequent line is
set aside only in a run of lines that are all frequent or absent from the other file, and
it stays

- near either end of the run, when between it and that end there are no 3 absent lines in
  a row, and no absent line with 8 or more lines of the run before it, not counting the
  frequent lines that the run starts with;
- when more than a quarter of the run is frequent;
- when it is in a block of neighboring frequent lines that is longer than 1 line, 2 in a
  run of 16 lines, and twice as many each time that the run grows fourfold.

`--minimal` sets nothing aside. It leaves out the absent lines only when the two files
have more than 10,000 of them, to bound our time: the script is as short then, but among
equally short ones it can be another than the original's. All these numbers but the last
were measured on Debian 13's diff 3.10 as a black box: the 3 and the 8 by trying each
place in a run, and the others by bisection. The comments in `src/lib.rs` give each
experiment and its result.

The search splits both sides in the middle of a shortest script, and then each part. For
small searches it follows Myers, [An O(ND) Difference Algorithm and Its
Variations](https://doi.org/10.1007/BF01840446), using two frontiers and linear scratch
space. Their time grows with the square of the changed lines, so at depth 155, or the square
root of the number of lines if that is more, `src/pairs.rs` takes over. It gives each pair
of equal lines its rank, which is the length of the longest common subsequence that ends
with it, and finds from the ranks the same split that deeper frontiers would find. It ranks

- pairs one by one, when there are up to 2 for each line, or up to 8 and that takes less
  time than the second way, after Hunt and Szymanski, [A Fast Algorithm for
  Computing Longest Common Subsequences](https://doi.org/10.1145/359581.359603);
- 64 lines at a time, when there are many, after Crochemore, Iliopoulos, Pinzon, and Reid,
  [A fast and practical bit-vector algorithm for the Longest Common Subsequence
  problem](https://doi.org/10.1016/S0020-0190(01)00182-X), in a band of diagonals after
  Ukkonen, [Algorithms for Approximate String
  Matching](https://doi.org/10.1016/S0019-9958(85)80046-2).

A whole comparison has a limit for both, but not for up to 2 pairs for each line: 96 steps
for each line and 2^21 besides. In the second way, 64 lines in a row or one pair are a step,
and in the first way a pair is 2. Past it, the split is at one of the lines that make few
pairs, the one nearest to the middle, and `pairs.rs` gets no part of the two sides again that
has more than three quarters of their lines. If those lines are too few to say how the files
belong together, the split is at the end of the frontier path with the most matches, and that
part is half of the lines. In all, `pairs.rs` goes over no more than 32 times the lines, and
the frontiers alone take linear time. So the time cannot grow with the square of the lines,
but the script can be longer than the shortest. `--minimal` has no limit. `--speed-large-files`
changes nothing, because the search is as fast without it.

Compared with Debian 13's diff 3.10 on 3,000 random pairs of up to 600 lines and on the 600
pairs of real files [below](#reproducing-the-search-budgets-and-placements), the choice of
lines is the same in all of them, by default and with `--minimal`, with
`--speed-large-files`, and, for the random pairs, with `--horizon-lines`.
The files in this table are longer, and most of their pairs have large blocks in another order. The
columns are the changed lines in all, the pairs with another choice than the original's, and
the processor time in milliseconds, on Linux on an Apple M-series processor. The depth is
that of a search with frontiers of depth 155 alone.

| Files | Pairs | Original | Depth 155 | Ours |
| --- | ---: | ---: | ---: | ---: |
| 3,000 lines, moved blocks | 96 | 163,518, 0, 248 | 187,840, 55, 394 | 163,518, 0, 218 |
| 20,000 lines, moved blocks | 96 | 1,134,606, 0, 5,219 | 1,257,196, 73, 2,669 | 1,041,644, 46, 1,126 |
| 600 to 6,000 lines, reordered, some of few kinds | 36 | 171,802, 0, 640 | 174,748, 36, 381 | 171,704, 11, 235 |
| 900 to 45,000 lines, two halves swapped | 8 | 152,986, 0, 719 | 107,600, 2, 46 | 107,600, 2, 42 |
| 5,000 and 20,000 lines, little in common | 3 | 79,234, 0, 59 | 79,594, 2, 42 | 79,586, 1, 58 |

In 5 of these 239 pairs our script is longer than the original's, by at most 2.9 percent,
and in 53 it is shorter. The slowest against depth 155 took about twice as long. With
`--minimal`, 159 of them were compared, and the lines are the same but in one pair with more
than 10,000 absent lines, where the script is as short.

Lines that all occur often are harder, as in columns of numbers. In 150 random pairs of 3,000
to 200,000 lines, of 2 to 200,000 kinds, the scripts have 11,474,974 lines in all, those of
the original 11,983,816, and those of depth 155 11,959,746. Ours is longer than the original's
in 59 pairs, up to 2.4 times, and shorter in 29. Half of the pairs take less than 0.78 times
as long as with depth 155, and 5 take more than twice as long, at most 2.8 times (19 ms in
place of 7). Two files of 1,000,000 random numbers below 300 take 2.8 s, and 4.1 s with depth
155.

To look for the longest time, 80 pairs of 900,000 lines a side were made hard for one part of
the search or another: lines of 2 to 300,000 kinds in random order, a little out of place, in
swapped, reversed, or repeated blocks, and with a few rare lines among them. The slowest took
3.6 s on macOS on the same processor. In one of them, each of 100,000 numbers comes 9 times
on both sides, but one line too early the last time. It takes 1.1 s, as long as the `diff` of
macOS, and changes 200,245 lines, where the original changes 200,007.

Run `cargo test --manifest-path userland/Cargo.toml -p bu-diff --test history`
with `bcapture` on PATH or set `BCAPTURE` to its executable. The test
caches the captured pairs in `userland/target/bu-diff-history` unless
`BU_HISTORY_DIR` overrides it. Remove that folder after a change of the archive. It runs `check-diff` against the Cargo
binary and requires that all 600 unified diffs match.

`apply` takes one file and its uncolored normal, context or unified patch.
It returns the complete output and each hunk's placement, or an error.
Use `apply_ed` for scripts from `diff -e`. An ed script contains no
deleted text for reverse application. File selection and reject files
belong to the caller. See [Comparing and Merging Files](https://www.gnu.org/software/diffutils/manual/)
and [patch(1)](https://man7.org/linux/man-pages/man1/patch.1.html).

## Suite

The binary under `src/bin` is a suite adapter. To recapture, split copies
of the manifest by the tool in `suite/golden/ORACLE`, retaining the original
fixtures and arguments. Set program and binary to `diff` or `patch` in each
copy. Point bcapture's HOMEBREW_PREFIX at a temporary tree with the GNU
binaries at `opt/diffutils/bin/gdiff` and `opt/coreutils/bin/gpatch`.
Run bcapture once per copy, combine the ORACLE rows and copy the corresponding
streams and statuses. The manual cases check Myers' example and short
sequences against an independent recurrence, patch round trips and
rejections, and time bounds for sparse, disjoint and shuffled inputs.
Set `BU_DIFF_TIMINGS=1` outside the suite to print comparison times
for the dense cases.

## Reproducing the search budgets and placements

From the checkout root with the Debian bcapture images available, build
the release binaries for bcapture, diff and patch.
Use a new scratch directory. Capture once and reuse it for comparisons.

```sh
test_file=userland/crates/bu-diff/tests/history.py
oracle=tools/bcapture/target/release/bcapture
nice -n 15 python3 "$test_file" target/history - calibrate
nice -n 15 python3 "$test_file" target/history "$oracle" diff
nice -n 15 python3 "$test_file" target/history "$oracle" patch
nice -n 15 python3 "$test_file" target/history - check-diff
nice -n 15 python3 "$test_file" target/history - check-patch
```

The test takes 600 modified Rust file pairs from
`tests/data/history.tar.xz`, members `NNN/before` and `NNN/after` in
order, so it needs no Git history. `python3 userland/crates/bu-diff/tests/make_history.py`
made them, and makes the same bytes again with xz 5.8 in a clone with the whole history.
They are changes that Wonderland's own commits made to Rust files, from the first commit
on December 21, 2026, to the one that the script names, at equal distances among 3,200. All
are of files that began in this repository. A file that came from Breenix, or that
shares more than a tenth of its long lines with those, is left out, and so is one with
a private address or a home directory in it.

It computes shortest distances independently
of bu-diff. With two frontiers, the required depth is half the distance
rounded up. The raw 99th percentile is 158, and it was 155 for the pairs that the depth
in `src/lib.rs` was first chosen with. After excluding absent rows the maximum is 114.
The comparison uses fixed labels so timestamps cannot
affect the byte comparison.

Seed 3830 generates 3,990 two-hunk patches in batches of 30 files.
Each target has competing copies of a block, shifted by deletions and
perturbed with non-UTF-8 bytes. A distinct replacement per hunk reveals
its position or rejection even when the original lines are identical.
