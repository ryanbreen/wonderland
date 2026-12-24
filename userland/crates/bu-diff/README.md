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

The search follows Myers, [An O(ND) Difference Algorithm and Its
Variations](https://doi.org/10.1007/BF01840446), using two frontiers
and linear scratch space. If the frontiers do not meet within
the search budget, use the endpoint with the most matches when it
covers at least a quarter of the shorter input. Otherwise use the
nearest unique shared line if its distance from the midpoint is at most
a quarter of the combined length. Fall back to the midpoint if neither
split qualifies. This can produce a longer script. `--speed-large-files`
has the same depth limit, because the original's choice of lines seldom
changes with it: the comment at `FAST_DEPTH` in `src/lib.rs` has the
measurements. `--minimal` searches to overlap.

Compared with the original on 3,000 random pairs of up to 600 lines and on 750 pairs of
real files, the choice of lines is the same but for splits past the search budget: none
of the random pairs and 3 of the real ones by default, with `--horizon-lines`, and with
`--speed-large-files`, and none with `--minimal`. With the budget raised to 5,000, no
pair differs. The original searches much deeper than our budget, so on files that are
mostly reordered or hold large moved blocks our script is often longer: on 192 pairs of
3,000 and 20,000 lines with small edits and moved blocks, it has 11 percent more changed
lines in all.

Run `cargo test --manifest-path userland/Cargo.toml -p bu-diff --test history`
with `bcapture` on PATH or set `BCAPTURE` to its executable. The test
caches the captured pairs in `userland/target/bu-diff-history` unless
`BU_HISTORY_DIR` overrides it. It runs `check-diff` against the Cargo
binary and requires at least 594 matching unified diffs.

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
order. They are the first 600 non-merge modifications, newest first, of
the Rust sources under `userland`, `xtask/src`, `tools/bdev/src`,
`tools/bcapture/src` and `userspace/programs` in Breenix's history at
758cc80290de, so the test needs no Git history. Rule numbers, a machine's name, an
account's name, and private addresses in them were replaced, always by the same text,
so the same lines are equal as before. It computes shortest distances independently
of bu-diff. With two frontiers, the required depth is half the distance
rounded up. The raw 99th percentile is 155. After excluding absent rows
the maximum is 51. Moving the first half, third or quarter of each old
file to its end gives 634 moves longer than the default budget with a
unique anchor. The largest distance from the midpoint to the nearest
unique pair was a quarter of the combined length, reached on half swaps.
That leaves at least a quarter of the rows on either side, up to rounding.
Use this same minimum progress for frontier matches relative to the
shorter side, so inserting a large block cannot raise the threshold.
The comparison uses fixed labels so timestamps cannot
affect the byte comparison.

Seed 3830 generates 3,990 two-hunk patches in batches of 30 files.
Each target has competing copies of a block, shifted by deletions and
perturbed with non-UTF-8 bytes. A distinct replacement per hunk reveals
its position or rejection even when the original lines are identical.
