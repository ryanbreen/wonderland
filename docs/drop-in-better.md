# Drop-in better

This page has the evidence for the section [Drop-in better](../README.md#drop-in-better) of
the README. The first half is a measurement of speed beside Debian 13's own programs, with
every row that was measured. The second half lists the places where our commands do something
else than the original on purpose, each with an example to paste.

All of it is from commit `e47e3dafb25e25a5c630ef6132d56b1a48d56090`, on December 27, 2026.
Later changes are not in it. Both tables are files too:

- [drop-in-better-speed.tsv](portable/drop-in-better-speed.tsv) has 458 rows, 229 for each
  processor, with the processor time, the threads, the sizes of the output, and the version
  of each Debian package.
- [drop-in-better-differences.tsv](portable/drop-in-better-differences.tsv) has the 119
  differences, and for most of them the test that holds ours to it.

## Speed

### The result

The ratio is our time divided by Debian's, so a ratio below 1 means that ours is faster.

| | ARM64 | x86-64 |
|---|---:|---:|
| Rows | 229 | 229 |
| Faster | 145 | 130 |
| of these, only because our program starts sooner | 21 | 19 |
| Equal | 32 | 21 |
| of these, less time, but a larger output | 7 | 5 |
| Slower | 52 | 76 |
| No time, because the outputs differ | 0 | 2 |
| Geometric mean of the ratios | 0.717 | 0.775 |

Three other ways to count the same rows:

| | ARM64: faster, equal, slower | mean | x86-64: faster, equal, slower | mean |
|---|---|---:|---|---:|
| Without the rows that repeat another one with a single thread or in a second locale | 117, 26, 45 | 0.721 | 104, 18, 65 | 0.784 |
| Only rows where Debian's program takes 20 ms or more | 89, 26, 33 | 0.726 | 99, 20, 66 | 0.799 |
| Each command counted once, by its own mean | | 0.713 | | 0.752 |

The counts and the means describe this choice of rows, and not commands in general.

### Where ours is slower

These are the largest losses, by command, as ratios on ARM64 and on x86-64:

- `grep` over many files: 4.213 and 5.767 for `grep -rIl copyright /usr/share`, 3.484 and
  3.657 for `grep -r value tree`, and 2.679 and 3.402 for `grep -rn 'fn main' src`. In one
  large file, `grep` is faster in most rows.
- `diff -r` of two trees: 3.183 on ARM64. On x86-64 the outputs differ in how they write a
  file name that is not ASCII, so there is no time.
- `sort` by two fields: 1.356 and 1.571, and 2.766 and 2.590 with one thread. By default
  `sort` showed four threads there, and Debian's two.
- `zstd -3` of a log of 57 MiB: 2.705 and 2.668. The ratio of the processor time is 1.110 and
  1.039: Debian's program spreads the work over more threads.
- `date -f` with 50,000 dates: 2.380 and 2.440.
- `awk 'length > 80'` beside `mawk`: 2.100 and 2.714.
- `tar xf` of a source tree: 1.922 and 1.956. `cp -r` of it: 1.607 and 1.619.
- `chmod -R` of a tree: 1.794 and 1.558.

### How it was measured

- **Our programs** are static, built one by one as the README says under
  [One command](../README.md#one-command), with no other flags.
- **Debian's programs** are the packages of Debian 13.8. `awk` runs beside `gawk`, and in the
  rows that end in `.mawk` beside `mawk`, which is Debian's `awk` until you install another.
  `psh` runs beside `dash`.
- **ARM64** is an Apple M5 Max laptop, in a Debian container in the Linux virtual machine of
  Docker, with 4 processors.
- **x86-64** is an Intel Xeon E5-2640 v4, a server processor of 2016 that has no instructions
  for SHA-256, in a Debian container on Linux, with 4 processors.
- **Both machines were busy** with other work, and nobody waited for a quiet moment. That is
  why the two programs take turns: ours, Debian's, Debian's, ours, and so on, for 12 pairs in
  each row. A short command is repeated within a sample until it has about 55 ms of work. A
  command that changes files runs once for each sample, so some of those samples are shorter.
- **The files are in memory**, in a tmpfs, and were read before. The rows about `/usr` read
  the container's own file system, and the two containers don't hold the same packages.
- **The ratio** is the median of the ratios of the 12 pairs. The spread runs from the third
  smallest to the third largest, and holds the true median with a confidence of 96%.
- **Faster** means a ratio below 0.95 with the whole spread below 1. **Slower** means a ratio
  above 1.05 with the whole spread above 1. The rest is **equal**. A row in which our output
  is larger than Debian's, by however little, never counts as faster. That concerns programs
  that compress.
- **Each row was measured in two runs.** The table has the run that is worse for ours, and the
  file has the ratio of the other one too. The verdict changed between the runs in 12 rows on
  ARM64, and in 8 on x86-64.
- **The output was compared** once for each row, byte by byte where the order is fixed, and as
  sorted lines where it isn't, as with `find`. For commands that change files, the resulting
  files were compared, with modes, times, and contents. Each program has to restore what the
  other one compressed. Of `ps`, `date`, and `mktemp`, only the form was checked.
- **A static program starts sooner** than one that loads libraries. A row that is faster only
  because of that says "start-up". This is an estimate, from the time that each program takes
  to print its version.
- **As a check on ARM64**, Debian's programs ran beside copies of themselves in every fifth
  row. All 45 came out equal, with ratios from 0.940 to 1.053.
- **173 of the rows** come from the [table](../scripts/speedbench-rows.tsv) that the project
  used before, with Debian's `python3.13` in the place of a Breenix kernel.
  [54 more](../scripts/speed/extra-rows.tsv) were chosen before any was timed. The last two, `diff-tree.utf8` and `diff-tree-brief`, came after a first trial, and no row
  was dropped.

A spot check later that day repeated five rows three times on the laptop, with more other work
on it, in the container that is described below, and with the sources of a later commit as
input. The verdicts of `grep-alternation`, `sed-swap`, `sort-large`, and `curl-tls-large` were
the same. `sort-large` was slower than in the table, with ratios from 1.259 to 1.303 in the
place of 1.124. `curl-tls-small`, a download of 10 bytes, did not repeat: its ratio is 0.337 in
the table, and was 0.880, 0.811, and 1.741 in the spot check. Don't count on that one.

What was not measured: files that have to come from a disk first, the use of memory, locales
other than `C` and `C.UTF-8`, an x86-64 processor with SHA instructions, ARM64 without a
virtual machine, and every command that has no row.

### Run it again

This needs Docker, `rustup`, and Python. It builds the commands as they were, and times them.
On a Mac, set `target` to `aarch64-unknown-linux-musl` yourself.

```sh
target=$(uname -m)-unknown-linux-musl
git worktree add ../measured e47e3dafb25e25a5c630ef6132d56b1a48d56090
rustup target add $target
(cd ../measured && cargo build --manifest-path userland/Cargo.toml --release --locked \
  --target $target --config "target.$target.linker='rust-lld'" \
  $(printf ' -p %s' awk base64 basename bash bzip2 cat chmod cmp cp curl cut date df diff dirname du \
    echo env find gawk grep gzip head id join ln ls md5sum mkdir mktemp mv od \
    paste printf ps psh rm sed seq sha256sum sort stat tail tar tee touch tr \
    true uname uniq wc xargs xz zstd))
docker build -t wonderland-speed scripts/speed
docker run --rm --network none --tmpfs /work:size=1g --tmpfs /tmp:size=1g \
  -v "$PWD/scripts/speed:/bench:ro" -v "$PWD/../measured:/w:ro" \
  -v "$PWD/../measured/userland/target/$target/release:/ours:ro" \
  wonderland-speed python3 -I /bench/run.py > raw.jsonl
python3 scripts/speed/report.py raw.jsonl > table.tsv
```

A run takes 17 minutes on the laptop, and 30 on the Xeon. `run.py --rows grep-src sort-large`
measures only the rows that you name. With two runs, `report.py one.jsonl,two.jsonl` takes the
worse result of each row, as here. To measure today's commands, leave out the worktree, and
give your own checkout in its place.

### Every row

The names in the commands are those of the inputs, which
[inputs.py](../scripts/speed/inputs.py) makes, the same ones each time: `src` holds the Rust
sources of this repository, `source` is 16 MiB of them in one file, `tar` is a tar archive of
4 MiB of them, `binary` is the first 4 MiB of Debian's `python3.13`, `random` is 4 MiB of
random bytes, `biglog` is a web server's log of 57 MiB, `log` is a shorter one, `tree` holds
10,000 files in 1,000 folders, and `big` is 64 MiB of random bytes.

Each result has the ratio, the spread, the verdict, and the time that Debian's program takes
for one run.

<!-- speed: written by scripts/drop-in-better.py -->

| Row | Command | Debian's program | ARM64 | x86-64 |
|---|---|---|---|---|
| awk-count | `awk -F, '{a[$4]++} END {for (k in a) print k,a[k]}' csv` | gawk | 0.863 (0.837 to 0.883), **faster**, 29.1 ms | 0.841 (0.824 to 0.863), **faster**, 83.5 ms |
| awk-count.mawk | `awk -F, '{a[$4]++} END {for (k in a) print k,a[k]}' csv` | mawk | 0.914 (0.889 to 0.940), **faster**, 26.7 ms | 1.009 (0.980 to 1.037), **equal**, 70.2 ms |
| awk-fields | `awk '{print $1, $7}' log` | gawk | 0.751 (0.713 to 0.760), **faster**, 34.4 ms | 0.982 (0.972 to 1.001), **equal**, 70.4 ms |
| awk-fields.mawk | `awk '{print $1, $7}' log` | mawk | 0.919 (0.867 to 0.945), **faster**, 25.7 ms | 1.251 (1.228 to 1.255), **slower**, 56.2 ms |
| awk-length | `awk 'length > 80' source` | gawk | 1.045 (1.000 to 1.092), **equal**, 35.9 ms | 0.946 (0.937 to 0.956), **faster** (start-up), 99.7 ms |
| awk-length.mawk | `awk 'length > 80' source` | mawk | 2.100 (2.000 to 2.324), **slower**, 16.8 ms | 2.714 (2.676 to 2.776), **slower**, 34.9 ms |
| awk-log.mawk | `awk '$9 == 404 {n[$7]++} END {for (p in n) print n[p], p}' biglog` | mawk | 0.847 (0.750 to 0.868), **faster**, 151.3 ms | 0.916 (0.891 to 0.940), **faster**, 295.9 ms |
| awk-report | `awk '{printf "%s %06d\n", $1, $10}' log` | gawk | 0.655 (0.620 to 0.670), **faster**, 56.1 ms | 0.705 (0.691 to 0.715), **faster**, 155.6 ms |
| awk-report.mawk | `awk '{printf "%s %06d\n", $1, $10}' log` | mawk | 1.081 (0.985 to 1.136), **equal**, 33.2 ms | 1.308 (1.286 to 1.318), **slower**, 83.0 ms |
| awk-startup | `awk 'BEGIN{print 42}'` | gawk | 0.321 (0.304 to 0.389), **faster** (start-up), 0.9 ms | 0.429 (0.420 to 0.434), **faster** (start-up), 1.6 ms |
| awk-sum | `awk '{s+=$10} END {print s}' log` | gawk | 0.617 (0.560 to 0.631), **faster**, 27.5 ms | 0.611 (0.594 to 0.620), **faster**, 73.3 ms |
| awk-sum.mawk | `awk '{s+=$10} END {print s}' log` | mawk | 0.765 (0.747 to 0.773), **faster**, 21.9 ms | 0.841 (0.832 to 0.867), **faster**, 53.5 ms |
| base64-decode | `base64 -d encoded` | base64 | 0.541 (0.511 to 0.554), **faster**, 37.2 ms | 0.516 (0.506 to 0.526), **faster**, 92.1 ms |
| base64-encode | `base64 raw` | base64 | 0.670 (0.653 to 0.716), **faster**, 19.1 ms | 0.944 (0.914 to 0.952), **faster**, 42.8 ms |
| basename-startup | `basename dir/file` | basename | 0.599 (0.549 to 0.772), **faster**, 0.4 ms | 0.559 (0.547 to 0.576), **faster** (start-up), 0.6 ms |
| bash-posix-script | `LC_ALL=C.UTF-8 bash scripts/posix.sh` | bash | 0.296 (0.285 to 0.303), **faster**, 176.0 ms | 0.392 (0.390 to 0.401), **faster**, 432.0 ms |
| bash-script | `LC_ALL=C.UTF-8 bash scripts/bash.sh` | bash | 0.422 (0.407 to 0.442), **faster**, 266.4 ms | 0.514 (0.503 to 0.521), **faster**, 666.3 ms |
| bash-starts-programs | `LC_ALL=C.UTF-8 bash scripts/forks.sh` | bash | 0.650 (0.565 to 0.728), **faster**, 235.8 ms | 0.678 (0.665 to 0.693), **faster**, 288.6 ms |
| bzip2-9.binary | `bzip2 -9 -c < binary` | bzip2 | 0.563 (0.543 to 0.572), **faster**, 241.5 ms | 0.659 (0.650 to 0.673), **faster**, 412.7 ms |
| bzip2-9.random | `bzip2 -9 -c < random` | bzip2 | 0.506 (0.458 to 0.531), **faster**, 344.4 ms | 0.641 (0.635 to 0.652), **faster**, 692.9 ms |
| bzip2-9.tar | `bzip2 -9 -c < tar` | bzip2 | 0.590 (0.543 to 0.611), **faster**, 250.7 ms | 0.674 (0.664 to 0.698), **faster**, 353.8 ms |
| bzip2-d.binary | `bzip2 -d -c < binary packed by Debian's bzip2 -9 -c` | bzip2 | 0.290 (0.271 to 0.311), **faster**, 154.4 ms | 0.390 (0.376 to 0.402), **faster**, 219.0 ms |
| bzip2-d.random | `bzip2 -d -c < random packed by Debian's bzip2 -9 -c` | bzip2 | 0.273 (0.219 to 0.296), **faster**, 300.5 ms | 0.462 (0.443 to 0.485), **faster**, 316.0 ms |
| bzip2-d.tar | `bzip2 -d -c < tar packed by Debian's bzip2 -9 -c` | bzip2 | 0.272 (0.262 to 0.276), **faster**, 115.7 ms | 0.413 (0.409 to 0.418), **faster**, 141.9 ms |
| cat-big | `cat big` | cat | 0.802 (0.789 to 0.835), **faster**, 23.3 ms | 0.904 (0.890 to 0.912), **faster**, 44.6 ms |
| cat-many | `cat [the names in largest]` | cat | 0.633 (0.615 to 0.659), **faster**, 29.8 ms | 0.614 (0.600 to 0.623), **faster**, 70.8 ms |
| cat-number | `cat -n source` | cat | 0.793 (0.747 to 0.800), **faster**, 17.2 ms | 0.804 (0.791 to 0.828), **faster**, 39.1 ms |
| cat-startup | `cat tiny` | cat | 0.819 (0.635 to 0.962), **faster** (start-up), 0.4 ms | 0.607 (0.603 to 0.614), **faster** (start-up), 0.6 ms |
| cat-visible | `cat -A source` | cat | 0.873 (0.815 to 0.951), **faster**, 15.4 ms | 0.836 (0.826 to 0.844), **faster**, 31.3 ms |
| chmod-tree | `chmod -R u+w,go-w tree` | chmod | 1.794 (1.652 to 1.841), **slower**, 16.5 ms | 1.558 (1.538 to 1.577), **slower**, 67.7 ms |
| cmp-last | `cmp big big.copy` | cmp | 0.740 (0.711 to 0.754), **faster**, 24.1 ms | 0.648 (0.630 to 0.666), **faster**, 55.0 ms |
| cmp-list | `cmp -l source pair` | cmp | 0.686 (0.673 to 0.701), **faster**, 8.9 ms | 0.571 (0.560 to 0.582), **faster**, 18.4 ms |
| cp-archive | `cp -a tree dst` | cp | 1.615 (1.590 to 1.664), **slower**, 98.4 ms | 1.709 (1.663 to 1.737), **slower**, 363.4 ms |
| cp-big | `cp big dst` | cp | 1.264 (1.074 to 1.408), **slower**, 21.5 ms | 1.082 (1.060 to 1.088), **slower**, 39.7 ms |
| cp-src | `cp -r src dst` | cp | 1.607 (1.207 to 1.857), **slower**, 52.2 ms | 1.619 (1.524 to 1.666), **slower**, 142.7 ms |
| cp-tree | `cp -r tree dst` | cp | 1.503 (1.382 to 1.570), **slower**, 72.8 ms | 1.541 (1.501 to 1.572), **slower**, 288.3 ms |
| curl-tls-large | `LC_ALL=C.UTF-8 curl -s --cacert ca.pem -o /tmp/out/curl https://localhost:4433/big` | curl | 0.795 (0.779 to 0.807), **faster**, 55.4 ms | 0.823 (0.813 to 0.841), **faster**, 128.1 ms |
| curl-tls-small | `LC_ALL=C.UTF-8 curl -s --cacert ca.pem -o /tmp/out/curl https://localhost:4433/tiny` | curl | 0.337 (0.275 to 0.454), **faster** (start-up), 9.6 ms | 0.275 (0.269 to 0.278), **faster**, 15.2 ms |
| cut-chars | `cut -c1-20 log` | cut | 0.218 (0.205 to 0.229), **faster**, 27.7 ms | 0.386 (0.381 to 0.396), **faster**, 40.4 ms |
| cut-chars.utf8 | `LC_ALL=C.UTF-8 cut -c1-20 log` | cut | 0.209 (0.204 to 0.214), **faster**, 27.6 ms | 0.394 (0.383 to 0.436), **faster**, 41.0 ms |
| cut-csv | `cut -d, -f2,5 csv` | cut | 0.737 (0.720 to 0.753), **faster**, 19.1 ms | 0.771 (0.582 to 0.832), **faster**, 51.6 ms |
| cut-csv.utf8 | `LC_ALL=C.UTF-8 cut -d, -f2,5 csv` | cut | 0.745 (0.726 to 0.789), **faster**, 18.7 ms | 0.780 (0.766 to 0.786), **faster**, 50.4 ms |
| cut-field | `cut -f1 '-d ' log` | cut | 0.515 (0.502 to 0.531), **faster**, 12.7 ms | 0.439 (0.414 to 0.458), **faster**, 40.0 ms |
| cut-field.utf8 | `LC_ALL=C.UTF-8 cut -f1 '-d ' log` | cut | 0.515 (0.486 to 0.519), **faster**, 11.8 ms | 0.444 (0.439 to 0.465), **faster**, 39.6 ms |
| date-many | `date -f dates` | date | 2.380 (2.201 to 2.499), **slower**, 30.8 ms | 2.440 (2.418 to 2.463), **slower**, 101.2 ms |
| date-startup | `date +%s` | date | 0.615 (0.553 to 0.913), **faster** (start-up), 0.4 ms | 0.579 (0.573 to 0.584), **faster** (start-up), 0.7 ms |
| df-startup | `df -P /dev/shm` | df | 1.127 (1.038 to 1.186), **slower**, 0.5 ms | 1.400 (1.373 to 1.431), **slower**, 0.9 ms |
| diff-pair | `diff source pair` | diff | 1.716 (1.477 to 1.819), **slower**, 104.2 ms | 1.538 (1.493 to 1.625), **slower**, 181.9 ms |
| diff-tree | `diff -r tree tree.b` | diff | 3.183 (2.797 to 4.292), **slower**, 74.7 ms | no time: the outputs differ |
| diff-tree-brief | `diff -rq tree tree.b` | diff | 1.972 (1.921 to 2.081), **slower**, 69.4 ms | 1.567 (1.509 to 1.603), **slower**, 236.5 ms |
| diff-tree.utf8 | `LC_ALL=C.UTF-8 diff -r tree tree.b` | diff | 2.828 (2.702 to 3.311), **slower**, 78.3 ms | no time: the outputs differ |
| diff-unified | `diff -u source pair` | diff | 1.650 (1.550 to 1.800), **slower**, 110.4 ms | 1.544 (1.519 to 1.597), **slower**, 188.6 ms |
| dirname-startup | `dirname dir/file` | dirname | 0.666 (0.613 to 0.820), **faster** (start-up), 0.4 ms | 0.545 (0.528 to 0.554), **faster** (start-up), 0.6 ms |
| du-all | `du -ah tree` | du | 0.886 (0.843 to 0.901), **faster**, 15.9 ms | 0.890 (0.878 to 0.916), **faster**, 64.1 ms |
| du-src | `du -sh src` | du | 1.179 (1.150 to 1.194), **slower**, 8.2 ms | 1.153 (1.016 to 1.214), **slower**, 38.7 ms |
| du-tree | `du -s tree` | du | 1.150 (1.124 to 1.270), **slower**, 11.5 ms | 1.136 (1.104 to 1.155), **slower**, 46.9 ms |
| du-usr | `du -sh /usr` | du | 1.196 (1.162 to 1.249), **slower**, 30.6 ms | 1.212 (1.144 to 1.339), **slower**, 68.6 ms |
| du-wide | `du -s wide` | du | 0.966 (0.921 to 0.987), **equal**, 16.7 ms | 1.036 (1.008 to 1.081), **equal**, 62.1 ms |
| echo-startup | `echo hello` | echo | 0.561 (0.507 to 0.649), **faster**, 0.4 ms | 0.548 (0.536 to 0.559), **faster** (start-up), 0.6 ms |
| env-startup | `env -u _` | env | 0.589 (0.499 to 0.602), **faster** (start-up), 0.4 ms | 0.575 (0.561 to 0.579), **faster** (start-up), 0.6 ms |
| find-all | `find tree` | find | 1.017 (0.909 to 1.099), **equal**, 5.7 ms | 1.045 (1.008 to 1.083), **equal**, 28.4 ms |
| find-name | `find tree -name '*.rs'` | find | 1.018 (0.985 to 1.067), **equal**, 6.2 ms | 1.112 (1.092 to 1.141), **slower**, 24.6 ms |
| find-newer | `find tree -type f -size +8k -newer REF` | find | 1.033 (1.013 to 1.057), **equal**, 9.7 ms | 1.049 (1.030 to 1.067), **equal**, 50.3 ms |
| find-usr | `find /usr -name '*.so*'` | find | 1.052 (1.006 to 1.120), **slower**, 18.5 ms | 1.145 (1.042 to 1.278), **slower**, 40.0 ms |
| find-usr-size | `find /usr -type f -size +100k` | find | 1.045 (0.940 to 1.101), **equal**, 33.2 ms | 1.051 (1.042 to 1.069), **slower**, 69.9 ms |
| find-wide | `find wide -print0` | find | 0.720 (0.668 to 0.825), **faster**, 5.3 ms | 0.867 (0.801 to 0.905), **faster**, 12.7 ms |
| gawk-log | `gawk '$9 == 404 {n[$7]++} END {for (p in n) print n[p], p}' biglog` | gawk | 0.672 (0.638 to 0.715), **faster**, 191.1 ms | 0.641 (0.623 to 0.648), **faster**, 397.9 ms |
| gawk-log-match.utf8 | `LC_ALL=C.UTF-8 gawk '/POST/ && $10 > 5000 {print $1, $10}' biglog` | gawk | 0.697 (0.650 to 0.745), **faster**, 139.2 ms | 0.743 (0.732 to 0.776), **faster**, 339.3 ms |
| gawk-log.utf8 | `LC_ALL=C.UTF-8 gawk '$9 == 404 {n[$7]++} END {for (p in n) print n[p], p}' biglog` | gawk | 0.634 (0.613 to 0.661), **faster**, 178.5 ms | 0.647 (0.637 to 0.684), **faster**, 393.6 ms |
| grep-alternation | `grep -E -e '(error\|warning\|panic)[:!]' < source` | grep | 0.249 (0.239 to 0.252), **faster**, 23.4 ms | 0.312 (0.307 to 0.324), **faster**, 44.8 ms |
| grep-backref | `grep -e '\([a-z]\)\1\1' < source` | grep | 0.474 (0.467 to 0.489), **faster**, 264.5 ms | 0.585 (0.581 to 0.589), **faster**, 944.7 ms |
| grep-class | `grep -E -e 'fn [a-z_]+\(&mut self' < source` | grep | 0.521 (0.494 to 0.543), **faster**, 8.9 ms | 0.749 (0.728 to 0.789), **faster**, 18.8 ms |
| grep-count | `grep -c -e unsafe < source` | grep | 0.298 (0.285 to 0.322), **faster**, 11.7 ms | 0.321 (0.311 to 0.333), **faster**, 20.7 ms |
| grep-fold | `grep -i -e unsafe < source` | grep | 0.283 (0.274 to 0.300), **faster**, 12.2 ms | 0.303 (0.295 to 0.315), **faster**, 23.1 ms |
| grep-fold.utf8 | `LC_ALL=C.UTF-8 grep -i -e unsafe < source` | grep | 0.318 (0.275 to 0.400), **faster**, 15.1 ms | 0.339 (0.327 to 0.353), **faster**, 29.7 ms |
| grep-invert | `grep -v -e unsafe < source` | grep | 0.317 (0.294 to 0.328), **faster**, 26.8 ms | 0.318 (0.307 to 0.326), **faster**, 52.3 ms |
| grep-literal | `grep -e unsafe < source` | grep | 0.281 (0.270 to 0.299), **faster**, 11.4 ms | 0.348 (0.333 to 0.354), **faster**, 21.0 ms |
| grep-log-regex.utf8 | `LC_ALL=C.UTF-8 grep -E 'client[0-9]+7 .*POST' biglog` | grep | 1.014 (0.974 to 1.099), **equal**, 71.3 ms | 1.123 (1.115 to 1.188), **slower**, 135.0 ms |
| grep-log.utf8 | `LC_ALL=C.UTF-8 grep ' 404 ' biglog` | grep | 0.486 (0.444 to 0.527), **faster**, 65.3 ms | 0.572 (0.569 to 0.576), **faster**, 113.8 ms |
| grep-patterns | `grep -F -f patterns source` | grep | 0.649 (0.619 to 0.666), **faster**, 74.4 ms | 0.419 (0.416 to 0.429), **faster**, 197.4 ms |
| grep-repeat | `grep -E -e '[0-9]{4}' < source` | grep | 0.325 (0.317 to 0.342), **faster**, 13.7 ms | 0.370 (0.357 to 0.400), **faster**, 30.4 ms |
| grep-src | `grep -rn 'fn main' src` | grep | 2.679 (2.520 to 2.715), **slower**, 56.6 ms | 3.402 (3.187 to 3.587), **slower**, 111.3 ms |
| grep-src-fold.utf8 | `LC_ALL=C.UTF-8 grep -rin error src` | grep | 1.678 (1.548 to 1.854), **slower**, 90.2 ms | 2.271 (2.255 to 2.358), **slower**, 166.8 ms |
| grep-src.utf8 | `LC_ALL=C.UTF-8 grep -rn 'fn main' src` | grep | 2.712 (2.612 to 2.876), **slower**, 57.5 ms | 3.404 (3.149 to 3.865), **slower**, 111.3 ms |
| grep-tree | `grep -r value tree` | grep | 3.484 (3.157 to 3.785), **slower**, 117.4 ms | 3.657 (3.509 to 3.721), **slower**, 362.5 ms |
| grep-unicode | `grep -i a < utf8` | grep | 1.064 (1.011 to 1.089), **slower**, 4.3 ms | 1.096 (1.058 to 1.126), **slower**, 9.0 ms |
| grep-unicode.utf8 | `LC_ALL=C.UTF-8 grep -i a < utf8` | grep | 0.573 (0.561 to 0.587), **faster**, 19.6 ms | 0.456 (0.418 to 0.471), **faster**, 50.1 ms |
| grep-usr.utf8 | `LC_ALL=C.UTF-8 grep -rIl copyright /usr/share` | grep | 4.213 (3.852 to 4.371), **slower**, 60.6 ms | 5.767 (5.467 to 5.815), **slower**, 110.3 ms |
| grep-word | `grep -w -e unsafe < source` | grep | 0.260 (0.235 to 0.274), **faster**, 11.2 ms | 0.311 (0.299 to 0.319), **faster**, 20.4 ms |
| gzip-1.binary | `gzip -1 -c < binary` | gzip | 0.589 (0.532 to 0.624), **faster**, 74.6 ms | 0.924 (0.898 to 1.030), **equal**, 126.9 ms |
| gzip-1.random | `gzip -1 -c < random` | gzip | 0.742 (0.729 to 0.756), **faster**, 73.9 ms | 1.082 (1.069 to 1.089), **slower**, 148.2 ms |
| gzip-1.tar | `gzip -1 -c < tar` | gzip | 0.595 (0.579 to 0.606), **faster**, 47.7 ms | 0.877 (0.860 to 0.891), **faster**, 69.8 ms |
| gzip-6.binary | `gzip -6 -c < binary` | gzip | 0.339 (0.330 to 0.341), **faster**, 146.8 ms | 0.521 (0.514 to 0.556), **faster**, 305.5 ms |
| gzip-6.random | `gzip -6 -c < random` | gzip | 0.795 (0.784 to 0.816), **faster**, 97.4 ms | 1.065 (1.006 to 1.120), **slower**, 159.5 ms |
| gzip-6.tar | `gzip -6 -c < tar` | gzip | 0.498 (0.493 to 0.508), **faster**, 84.8 ms | 0.659 (0.647 to 0.665), **faster**, 172.7 ms |
| gzip-9.binary | `gzip -9 -c < binary` | gzip | 0.377 (0.374 to 0.387), **equal** (larger output), 236.4 ms | 0.418 (0.412 to 0.421), **faster**, 579.3 ms |
| gzip-9.random | `gzip -9 -c < random` | gzip | 0.812 (0.785 to 0.848), **faster**, 98.5 ms | 1.062 (1.053 to 1.084), **slower**, 159.4 ms |
| gzip-9.tar | `gzip -9 -c < tar` | gzip | 0.521 (0.504 to 0.552), **equal** (larger output), 281.2 ms | 0.611 (0.601 to 0.629), **equal** (larger output), 589.8 ms |
| gzip-d.binary | `gzip -d -c < binary packed by Debian's gzip -6 -c` | gzip | 0.372 (0.350 to 0.385), **faster**, 32.9 ms | 0.394 (0.383 to 0.399), **faster**, 44.8 ms |
| gzip-d.decimal | `gzip -d -c < decimal packed by Debian's gzip -6 -c` | gzip | 0.256 (0.249 to 0.267), **faster**, 34.0 ms | 0.384 (0.373 to 0.386), **faster**, 61.0 ms |
| gzip-d.dna | `gzip -d -c < dna packed by Debian's gzip -6 -c` | gzip | 0.243 (0.237 to 0.248), **faster**, 27.0 ms | 0.354 (0.326 to 0.416), **faster**, 48.3 ms |
| gzip-d.hex | `gzip -d -c < hex packed by Debian's gzip -6 -c` | gzip | 0.251 (0.244 to 0.261), **faster**, 41.3 ms | 0.346 (0.343 to 0.361), **faster**, 72.2 ms |
| gzip-d.random | `gzip -d -c < random packed by Debian's gzip -6 -c` | gzip | 0.187 (0.167 to 0.213), **faster**, 18.2 ms | 0.130 (0.124 to 0.136), **faster**, 29.8 ms |
| gzip-d.tar | `gzip -d -c < tar packed by Debian's gzip -6 -c` | gzip | 0.271 (0.265 to 0.289), **faster**, 24.9 ms | 0.320 (0.317 to 0.333), **faster**, 33.2 ms |
| head-bytes | `head -c 100M big` | head | 0.804 (0.774 to 0.850), **faster**, 26.3 ms | 0.684 (0.678 to 0.699), **faster**, 64.3 ms |
| head-lines | `head -n 1000000 log` | head | 0.490 (0.478 to 0.493), **faster**, 12.3 ms | 0.489 (0.481 to 0.511), **faster**, 19.3 ms |
| id-startup | `id` | id | 0.402 (0.373 to 0.436), **faster**, 0.6 ms | 0.389 (0.384 to 0.399), **faster**, 1.0 ms |
| join-columns | `join -t, left right` | join | 0.696 (0.671 to 0.716), **faster**, 31.0 ms | 1.252 (1.223 to 1.289), **slower**, 72.8 ms |
| ln-many | `ln -s -t dst [the names in paths]` | ln | 1.088 (1.056 to 1.103), **slower**, 18.4 ms | 1.131 (1.124 to 1.157), **slower**, 51.9 ms |
| ls-medium | `ls -la medium` | ls | 0.905 (0.849 to 0.936), **faster** (start-up), 2.9 ms | 1.101 (1.076 to 1.161), **slower**, 12.0 ms |
| ls-medium.utf8 | `LC_ALL=C.UTF-8 ls -la medium` | ls | 0.897 (0.835 to 0.942), **faster** (start-up), 3.0 ms | 1.065 (1.043 to 1.080), **slower**, 12.0 ms |
| ls-src-long.utf8 | `LC_ALL=C.UTF-8 ls -lR src` | ls | 1.287 (1.156 to 1.325), **slower**, 16.0 ms | 1.258 (1.242 to 1.272), **slower**, 52.4 ms |
| ls-startup | `ls` | ls | 0.433 (0.356 to 0.537), **faster** (start-up), 0.6 ms | 0.458 (0.443 to 0.466), **faster** (start-up), 1.0 ms |
| ls-tree | `ls -R tree` | ls | 1.146 (1.044 to 1.320), **slower**, 4.6 ms | 1.169 (1.152 to 1.234), **slower**, 15.7 ms |
| ls-tree.utf8 | `LC_ALL=C.UTF-8 ls -R tree` | ls | 1.109 (1.044 to 1.145), **slower**, 5.0 ms | 1.160 (1.119 to 1.201), **slower**, 17.1 ms |
| ls-usr-long.utf8 | `LC_ALL=C.UTF-8 ls -lR /usr` | ls | 1.089 (1.050 to 1.138), **slower**, 51.8 ms | 1.192 (1.153 to 1.207), **slower**, 120.4 ms |
| ls-wide | `ls -l wide` | ls | 1.022 (0.980 to 1.049), **equal**, 24.8 ms | 1.123 (1.105 to 1.133), **slower**, 111.7 ms |
| ls-wide.utf8 | `LC_ALL=C.UTF-8 ls -l wide` | ls | 1.003 (0.956 to 1.074), **equal**, 25.1 ms | 1.119 (1.104 to 1.137), **slower**, 111.2 ms |
| md5sum-big | `md5sum big` | md5sum | 0.989 (0.955 to 1.049), **equal**, 91.5 ms | 0.977 (0.959 to 0.997), **equal**, 141.2 ms |
| mkdir-many | `mkdir -p [the names in nested]` | mkdir | 1.000 (0.964 to 1.039), **equal**, 30.6 ms | 0.981 (0.975 to 1.050), **equal**, 114.3 ms |
| mkdir-startup | `mkdir -p` | mkdir | 0.381 (0.349 to 0.408), **faster**, 0.5 ms | 0.374 (0.369 to 0.379), **faster** (start-up), 0.8 ms |
| mktemp-startup | `mktemp temp.XXXXXXXXXX` | mktemp | 0.631 (0.588 to 0.677), **faster** (start-up), 0.3 ms | 0.608 (0.580 to 0.632), **faster** (start-up), 0.7 ms |
| mv-cross | `mv tree /tmp/other/dst` | mv | 0.979 (0.949 to 1.034), **equal**, 202.7 ms | 1.094 (1.071 to 1.118), **slower**, 728.4 ms |
| mv-startup | `mv` | mv | 0.497 (0.407 to 0.633), **faster** (start-up), 0.9 ms | 0.424 (0.414 to 0.427), **faster** (start-up), 1.0 ms |
| od-hex | `od -An -tx1 -v random` | od | 0.188 (0.182 to 0.194), **faster**, 304.6 ms | 0.318 (0.313 to 0.320), **faster**, 903.8 ms |
| paste-columns | `paste left right` | paste | 0.529 (0.511 to 0.542), **faster**, 19.4 ms | 1.013 (1.007 to 1.032), **equal**, 30.4 ms |
| paste-serial | `paste -sd, nums` | paste | 0.759 (0.728 to 0.784), **faster**, 9.2 ms | 1.259 (1.218 to 1.273), **slower**, 14.3 ms |
| printf-startup | `printf %s hello` | printf | 0.584 (0.554 to 0.668), **faster** (start-up), 0.2 ms | 0.576 (0.566 to 0.584), **faster** (start-up), 0.6 ms |
| ps-startup | `ps -ef` | ps | 0.403 (0.335 to 0.489), **faster** (start-up), 1.5 ms | 0.406 (0.398 to 0.419), **faster**, 3.6 ms |
| psh-posix-script | `LC_ALL=C.UTF-8 psh scripts/posix.sh` | dash | 0.410 (0.399 to 0.414), **faster**, 117.7 ms | 0.422 (0.418 to 0.429), **faster**, 386.9 ms |
| psh-starts-programs | `LC_ALL=C.UTF-8 psh scripts/forks.sh` | dash | 0.921 (0.697 to 1.005), **equal**, 140.2 ms | 0.916 (0.896 to 0.952), **faster**, 208.3 ms |
| rm-tree | `rm -r tree` | rm | 1.149 (1.064 to 1.231), **slower**, 24.1 ms | 1.206 (1.179 to 1.244), **slower**, 83.5 ms |
| rm-wide | `rm -r wide` | rm | 1.044 (0.946 to 1.119), **equal**, 27.7 ms | 1.042 (1.011 to 1.056), **equal**, 108.1 ms |
| sed-inplace | `sed -i s/value/result/g [the names in first]` | sed | 0.704 (0.678 to 0.746), **faster**, 94.2 ms | 0.869 (0.835 to 0.889), **faster**, 292.1 ms |
| sed-log | `sed -n 's/.*"GET \([^ ]*\) .* 404 .*/\1/p' biglog` | sed | 0.516 (0.494 to 0.522), **faster**, 442.2 ms | 0.585 (0.577 to 0.604), **faster**, 1112.6 ms |
| sed-log-replace.utf8 | `LC_ALL=C.UTF-8 sed s/client/host/ biglog` | sed | 0.722 (0.698 to 0.738), **faster**, 99.3 ms | 0.939 (0.923 to 0.955), **faster**, 257.4 ms |
| sed-log.utf8 | `LC_ALL=C.UTF-8 sed -n 's/.*"GET \([^ ]*\) .* 404 .*/\1/p' biglog` | sed | 0.363 (0.356 to 0.367), **faster**, 617.3 ms | 0.405 (0.401 to 0.413), **faster**, 1602.2 ms |
| sed-replace | `sed s/a/b/g < source` | sed | 0.598 (0.577 to 0.639), **faster**, 75.2 ms | 0.789 (0.715 to 0.801), **faster**, 217.7 ms |
| sed-select | `sed -n /re/p < source` | sed | 0.605 (0.578 to 0.634), **faster**, 39.0 ms | 0.771 (0.758 to 0.780), **faster**, 85.4 ms |
| sed-startup | `sed p tiny` | sed | 0.436 (0.408 to 0.483), **faster** (start-up), 0.5 ms | 0.435 (0.432 to 0.438), **faster** (start-up), 1.0 ms |
| sed-step | `sed '1~3d' < source` | sed | 0.851 (0.801 to 0.878), **faster**, 27.3 ms | 1.120 (1.101 to 1.153), **slower**, 58.6 ms |
| sed-swap | `sed -E 's/^([^ ]+) (.*)$/\2 \1/' < log` | sed | 0.249 (0.239 to 0.266), **faster**, 567.2 ms | 0.269 (0.262 to 0.283), **faster**, 1614.1 ms |
| seq-decimal | `seq -f %.3f 0 0.001 1000` | seq | 1.076 (1.046 to 1.112), **slower**, 203.7 ms | 1.503 (1.492 to 1.512), **slower**, 551.7 ms |
| seq-many | `seq 10000000` | seq | 1.199 (1.177 to 1.241), **slower**, 64.8 ms | 1.607 (1.573 to 1.856), **slower**, 118.0 ms |
| seq-padded | `seq -w 1 1000000` | seq | 0.050 (0.047 to 0.053), **faster**, 185.4 ms | 0.036 (0.035 to 0.037), **faster**, 550.7 ms |
| sha256sum-big | `sha256sum big` | sha256sum | 0.969 (0.953 to 0.994), **equal**, 32.1 ms | 1.126 (1.118 to 1.135), **slower**, 223.7 ms |
| sha256sum-check | `sha256sum -c checks` | sha256sum | 1.021 (0.988 to 1.032), **equal**, 64.6 ms | 1.097 (1.076 to 1.135), **slower**, 337.4 ms |
| sha256sum-many | `sha256sum [the names in paths]` | sha256sum | 0.848 (0.811 to 0.867), **faster**, 75.4 ms | 1.007 (0.998 to 1.012), **equal**, 359.1 ms |
| sort-fields | `sort -t, -k3,3 -k1,1n csv` | sort | 1.356 (1.319 to 1.437), **slower**, 68.7 ms | 1.571 (1.464 to 1.693), **slower**, 141.1 ms |
| sort-fields.single | `sort --parallel=1 -t, -k3,3 -k1,1n csv` | sort | 2.766 (2.690 to 2.860), **slower**, 101.3 ms | 2.590 (2.487 to 2.675), **slower**, 211.1 ms |
| sort-fields.utf8 | `LC_ALL=C.UTF-8 sort -t, -k3,3 -k1,1n csv` | sort | 0.911 (0.865 to 0.967), **faster**, 112.7 ms | 1.229 (1.086 to 1.357), **slower**, 196.7 ms |
| sort-fields.utf8.single | `LC_ALL=C.UTF-8 sort --parallel=1 -t, -k3,3 -k1,1n csv` | sort | 1.508 (1.479 to 1.558), **slower**, 135.4 ms | 1.717 (1.667 to 1.736), **slower**, 316.7 ms |
| sort-large | `sort biglog` | sort | 1.124 (1.056 to 1.214), **slower**, 219.2 ms | 1.158 (1.121 to 1.195), **slower**, 316.3 ms |
| sort-large.single | `sort --parallel=1 biglog` | sort | 1.569 (1.534 to 1.631), **slower**, 288.7 ms | 1.376 (1.315 to 1.422), **slower**, 507.3 ms |
| sort-large.utf8 | `LC_ALL=C.UTF-8 sort biglog` | sort | 0.750 (0.722 to 0.770), **faster**, 240.8 ms | 0.873 (0.807 to 0.894), **faster**, 410.5 ms |
| sort-large.utf8.single | `LC_ALL=C.UTF-8 sort --parallel=1 biglog` | sort | 0.863 (0.800 to 1.042), **equal**, 514.4 ms | 0.826 (0.798 to 0.845), **faster**, 778.3 ms |
| sort-numeric | `sort -n nums` | sort | 0.571 (0.530 to 0.583), **faster**, 64.5 ms | 0.541 (0.440 to 0.592), **faster**, 155.9 ms |
| sort-numeric.single | `sort --parallel=1 -n nums` | sort | 0.384 (0.378 to 0.394), **faster**, 133.6 ms | 0.307 (0.298 to 0.313), **faster**, 339.7 ms |
| sort-numeric.utf8 | `LC_ALL=C.UTF-8 sort -n nums` | sort | 0.533 (0.520 to 0.552), **faster**, 54.5 ms | 0.590 (0.562 to 0.610), **faster**, 140.8 ms |
| sort-numeric.utf8.single | `LC_ALL=C.UTF-8 sort --parallel=1 -n nums` | sort | 0.382 (0.363 to 0.396), **faster**, 158.0 ms | 0.302 (0.300 to 0.309), **faster**, 333.7 ms |
| sort-startup | `sort tiny` | sort | 0.929 (0.894 to 1.099), **equal**, 0.4 ms | 0.894 (0.884 to 0.898), **faster** (start-up), 0.7 ms |
| sort-unique | `sort -u words` | sort | 0.812 (0.765 to 0.899), **faster**, 32.2 ms | 0.832 (0.723 to 0.852), **faster**, 80.9 ms |
| sort-unique.single | `sort --parallel=1 -u words` | sort | 0.804 (0.786 to 0.824), **faster**, 70.3 ms | 0.735 (0.694 to 0.747), **faster**, 165.3 ms |
| sort-unique.utf8 | `LC_ALL=C.UTF-8 sort -u words` | sort | 0.532 (0.520 to 0.538), **faster**, 51.6 ms | 0.573 (0.554 to 0.646), **faster**, 126.5 ms |
| sort-unique.utf8.single | `LC_ALL=C.UTF-8 sort --parallel=1 -u words` | sort | 0.500 (0.480 to 0.509), **faster**, 113.4 ms | 0.444 (0.435 to 0.453), **faster**, 261.8 ms |
| sort-words | `sort words` | sort | 0.777 (0.689 to 0.797), **faster**, 34.2 ms | 0.883 (0.842 to 1.031), **equal**, 90.4 ms |
| sort-words.single | `sort --parallel=1 words` | sort | 0.820 (0.811 to 0.843), **faster**, 64.9 ms | 0.784 (0.755 to 0.802), **faster**, 159.5 ms |
| sort-words.utf8 | `LC_ALL=C.UTF-8 sort words` | sort | 0.580 (0.571 to 0.589), **faster**, 46.4 ms | 0.601 (0.583 to 0.626), **faster**, 111.3 ms |
| sort-words.utf8.single | `LC_ALL=C.UTF-8 sort --parallel=1 words` | sort | 0.530 (0.518 to 0.570), **faster**, 111.1 ms | 0.481 (0.472 to 0.486), **faster**, 256.8 ms |
| stat-default | `stat [the names in first]` | stat | 1.176 (1.143 to 1.209), **slower**, 17.5 ms | 1.149 (1.125 to 1.183), **slower**, 68.9 ms |
| stat-many | `stat -c '%n %s %Y' [the names in paths]` | stat | 0.961 (0.923 to 0.992), **equal**, 10.8 ms | 1.062 (1.028 to 1.089), **slower**, 39.8 ms |
| tail-bytes | `tail -c 1M big` | tail | 0.813 (0.735 to 0.840), **faster** (start-up), 1.1 ms | 0.670 (0.648 to 0.673), **faster**, 1.6 ms |
| tail-csv | `tail -n +2 csv` | tail | 0.838 (0.791 to 0.936), **faster**, 5.8 ms | 0.710 (0.679 to 0.776), **faster**, 12.9 ms |
| tail-lines | `tail -n 100 log` | tail | 0.678 (0.593 to 0.717), **faster** (start-up), 0.4 ms | 0.652 (0.642 to 0.658), **faster** (start-up), 0.7 ms |
| tar-compress | `tar czf - tree` | tar | 0.653 (0.615 to 0.669), **equal** (larger output), 323.0 ms | 0.690 (0.680 to 0.695), **equal** (larger output), 506.9 ms |
| tar-compress.single | `tar czf - tree`, one processor | tar | 0.505 (0.486 to 0.525), **equal** (larger output), 356.2 ms | 0.774 (0.767 to 0.787), **equal** (larger output), 692.2 ms |
| tar-create | `tar cf - tree` | tar | 1.175 (1.028 to 1.223), **slower**, 65.6 ms | 1.191 (1.167 to 1.217), **slower**, 198.1 ms |
| tar-decompress | `tar xzf tree.tar.gz` | tar | 0.761 (0.740 to 0.771), **faster**, 206.6 ms | 1.313 (1.293 to 1.352), **slower**, 323.2 ms |
| tar-decompress.single | `tar xzf tree.tar.gz`, one processor | tar | 0.555 (0.525 to 0.593), **faster**, 280.3 ms | 0.903 (0.886 to 0.950), **faster**, 545.1 ms |
| tar-extract | `tar xf tree.tar` | tar | 1.651 (1.571 to 1.730), **slower**, 82.3 ms | 1.801 (1.740 to 1.872), **slower**, 225.8 ms |
| tar-list | `tar tf tree.tar` | tar | 1.257 (1.233 to 1.297), **slower**, 12.5 ms | 1.519 (1.488 to 1.552), **slower**, 38.5 ms |
| tar-src-compress | `tar czf - src` | tar | 0.563 (0.538 to 0.579), **faster**, 981.2 ms | 0.646 (0.640 to 0.653), **faster**, 1725.5 ms |
| tar-src-compress.single | `tar czf - src`, one processor | tar | 0.548 (0.496 to 0.568), **faster**, 802.8 ms | 0.663 (0.656 to 0.664), **faster**, 1834.4 ms |
| tar-src-create | `tar cf - src` | tar | 1.163 (1.142 to 1.227), **slower**, 36.0 ms | 1.171 (1.157 to 1.181), **slower**, 107.0 ms |
| tar-src-extract | `tar xf src.tar` | tar | 1.922 (1.843 to 1.989), **slower**, 37.9 ms | 1.956 (1.931 to 2.018), **slower**, 115.4 ms |
| tee-big | `tee out1 out2 < big` | tee | 0.927 (0.855 to 1.008), **equal**, 71.7 ms | 0.824 (0.804 to 0.884), **faster**, 135.0 ms |
| touch-create | `touch [the names in new]` | touch | 1.422 (1.360 to 1.471), **slower**, 48.3 ms | 1.465 (1.426 to 1.520), **slower**, 143.8 ms |
| touch-update | `touch -t 202001010000 [the names in paths]` | touch | 0.705 (0.642 to 0.726), **faster**, 15.7 ms | 0.544 (0.527 to 0.559), **faster**, 52.3 ms |
| tr-alnum | `tr -cd '[:alnum:]\n' < source` | tr | 0.312 (0.297 to 0.322), **faster**, 39.4 ms | 0.304 (0.295 to 0.312), **faster**, 75.0 ms |
| tr-alnum.utf8 | `LC_ALL=C.UTF-8 tr -cd '[:alnum:]\n' < source` | tr | 0.308 (0.300 to 0.354), **faster**, 39.1 ms | 0.299 (0.294 to 0.303), **faster**, 75.0 ms |
| tr-delete | `tr -d '\r' < source` | tr | 0.753 (0.740 to 0.768), **faster**, 18.2 ms | 1.744 (1.735 to 1.756), **slower**, 33.5 ms |
| tr-delete.utf8 | `LC_ALL=C.UTF-8 tr -d '\r' < source` | tr | 0.754 (0.731 to 0.785), **faster**, 18.3 ms | 1.743 (1.711 to 1.772), **slower**, 33.6 ms |
| tr-squeeze | `tr -s ' ' < source` | tr | 0.589 (0.505 to 0.620), **faster**, 29.4 ms | 0.620 (0.579 to 0.648), **faster**, 62.5 ms |
| tr-squeeze.utf8 | `LC_ALL=C.UTF-8 tr -s ' ' < source` | tr | 0.572 (0.553 to 0.604), **faster**, 29.9 ms | 0.599 (0.583 to 0.621), **faster**, 63.1 ms |
| tr-upper | `tr a-z A-Z < source` | tr | 0.846 (0.826 to 0.866), **faster**, 13.8 ms | 0.738 (0.731 to 0.766), **faster**, 25.8 ms |
| tr-upper.utf8 | `LC_ALL=C.UTF-8 tr a-z A-Z < source` | tr | 0.838 (0.803 to 0.850), **faster**, 13.9 ms | 0.746 (0.735 to 0.753), **faster**, 26.6 ms |
| true-startup | `true` | true | 0.563 (0.525 to 0.620), **faster** (start-up), 0.2 ms | 0.513 (0.507 to 0.524), **faster** (start-up), 0.6 ms |
| uname-startup | `uname -a` | uname | 0.617 (0.574 to 0.660), **faster** (start-up), 0.4 ms | 0.562 (0.552 to 0.571), **faster** (start-up), 0.6 ms |
| uniq-count | `uniq -c words.sorted` | uniq | 0.540 (0.524 to 0.546), **faster**, 9.6 ms | 0.771 (0.654 to 0.876), **faster**, 22.4 ms |
| uniq-duplicates | `uniq -d words.sorted` | uniq | 0.607 (0.596 to 0.618), **faster**, 7.9 ms | 0.915 (0.908 to 0.943), **faster**, 15.1 ms |
| wc-bytes | `wc -c big` | wc | 0.618 (0.554 to 0.681), **faster** (start-up), 0.2 ms | 0.488 (0.469 to 0.503), **faster**, 0.8 ms |
| wc-chars | `wc -m utf8` | wc | 1.572 (1.461 to 1.644), **slower**, 0.3 ms | 0.992 (0.981 to 1.008), **equal**, 0.8 ms |
| wc-chars.utf8 | `LC_ALL=C.UTF-8 wc -m utf8` | wc | 0.828 (0.794 to 0.859), **faster**, 24.9 ms | 0.759 (0.749 to 0.773), **faster**, 65.8 ms |
| wc-lines | `wc -l log` | wc | 0.598 (0.566 to 0.655), **faster**, 3.1 ms | 0.907 (0.897 to 0.928), **faster** (start-up), 2.9 ms |
| wc-source | `wc source` | wc | 0.170 (0.164 to 0.189), **faster**, 25.0 ms | 0.180 (0.165 to 0.193), **faster**, 61.2 ms |
| wc-startup | `wc tiny` | wc | 0.641 (0.588 to 0.860), **faster** (start-up), 0.4 ms | 0.483 (0.479 to 0.484), **faster**, 0.8 ms |
| xargs-batch | `xargs -0 /usr/bin/wc -c < paths` | xargs | 1.022 (0.971 to 1.082), **equal**, 21.8 ms | 0.995 (0.975 to 1.032), **equal**, 105.6 ms |
| xargs-fork | `xargs -0 -n 1 /bin/echo < fork` | xargs | 0.946 (0.770 to 0.997), **faster** (start-up), 114.6 ms | 0.903 (0.886 to 0.921), **faster**, 362.2 ms |
| xz-1-T1.source | `xz -1 -T1 -c < source` | xz | 0.871 (0.787 to 0.987), **faster**, 809.0 ms | 0.857 (0.838 to 0.894), **faster**, 1286.6 ms |
| xz-1.source | `xz -1 -c < source` | xz | 0.827 (0.800 to 0.844), **faster**, 262.0 ms | 0.891 (0.854 to 0.901), **faster**, 493.6 ms |
| xz-6-T0.binary | `xz -6 -T0 -c < binary` | xz | 0.797 (0.736 to 0.819), **equal** (larger output), 852.8 ms | 1.008 (0.967 to 1.021), **equal**, 1795.3 ms |
| xz-6-T0.random | `xz -6 -T0 -c < random` | xz | 0.117 (0.109 to 0.129), **faster**, 851.4 ms | 0.158 (0.145 to 0.163), **faster**, 1315.9 ms |
| xz-6-T0.tar | `xz -6 -T0 -c < tar` | xz | 0.928 (0.888 to 1.000), **equal**, 1136.0 ms | 1.100 (1.075 to 1.122), **slower**, 2045.8 ms |
| xz-6-T1.binary | `xz -6 -T1 -c < binary` | xz | 0.748 (0.699 to 0.902), **equal** (larger output), 1323.5 ms | 1.024 (0.980 to 1.080), **equal**, 1733.0 ms |
| xz-6-T1.random | `xz -6 -T1 -c < random` | xz | 0.114 (0.108 to 0.126), **faster**, 860.6 ms | 0.155 (0.143 to 0.160), **faster**, 1226.0 ms |
| xz-6-T1.tar | `xz -6 -T1 -c < tar` | xz | 0.880 (0.862 to 0.956), **equal** (larger output), 1283.5 ms | 1.097 (1.089 to 1.129), **slower**, 2019.1 ms |
| xz-d.binary | `xz -d -c < binary packed by Debian's xz -6 -T1 -c` | xz | 0.814 (0.790 to 0.847), **faster**, 58.6 ms | 1.215 (1.210 to 1.236), **slower**, 89.1 ms |
| xz-d.random | `xz -d -c < random packed by Debian's xz -6 -T1 -c` | xz | 0.710 (0.682 to 0.774), **faster**, 6.0 ms | 1.374 (1.318 to 1.409), **slower**, 7.8 ms |
| xz-d.tar | `xz -d -c < tar packed by Debian's xz -6 -T1 -c` | xz | 0.730 (0.696 to 0.744), **faster**, 28.8 ms | 1.228 (1.205 to 1.245), **slower**, 44.1 ms |
| zstd-19.tar | `zstd -19 -c < tar` | zstd | 1.003 (0.858 to 1.029), **equal**, 1077.9 ms | 0.893 (0.872 to 0.901), **equal** (larger output), 2442.8 ms |
| zstd-19.tar.single | `zstd --single-thread -19 -c < tar` | zstd | 0.975 (0.896 to 1.004), **equal**, 1402.9 ms | 0.906 (0.878 to 0.935), **equal** (larger output), 2373.4 ms |
| zstd-3.binary | `zstd -3 -c < binary` | zstd | 1.117 (1.079 to 1.167), **slower**, 15.6 ms | 1.058 (1.021 to 1.077), **slower**, 60.4 ms |
| zstd-3.large | `zstd -3 -c < biglog` | zstd | 2.705 (2.486 to 3.033), **slower**, 95.8 ms | 2.668 (2.419 to 2.921), **slower**, 138.7 ms |
| zstd-3.large.single | `zstd --single-thread -3 -c < biglog` | zstd | 1.114 (1.050 to 1.217), **slower**, 215.4 ms | 1.131 (1.101 to 1.163), **slower**, 309.5 ms |
| zstd-3.random | `zstd -3 -c < random` | zstd | 1.163 (1.121 to 1.254), **slower**, 3.4 ms | 0.813 (0.784 to 0.825), **faster**, 12.7 ms |
| zstd-3.tar | `zstd -3 -c < tar` | zstd | 1.180 (1.124 to 1.215), **slower**, 16.3 ms | 1.190 (1.149 to 1.402), **slower**, 43.8 ms |
| zstd-d.binary | `zstd -d -c < binary packed by Debian's zstd -3 -c` | zstd | 1.159 (1.121 to 1.186), **slower**, 5.1 ms | 1.116 (1.088 to 1.160), **slower**, 14.0 ms |
| zstd-d.large | `zstd -d -c < biglog packed by Debian's zstd -3 -c` | zstd | 1.167 (1.094 to 1.255), **slower**, 50.1 ms | 1.061 (1.045 to 1.095), **slower**, 92.1 ms |
| zstd-d.tar | `zstd -d -c < tar packed by Debian's zstd -3 -c` | zstd | 1.168 (1.095 to 1.238), **slower**, 4.6 ms | 1.104 (1.025 to 1.124), **slower**, 12.6 ms |

<!-- speed: end -->

## Differences we chose

The rule here is still that a script written for the original has to work with ours. A
difference is in this list only if what the original does is worse for the person who runs it:
a file is lost, somebody else gets in, the answer is wrong, a failure looks like a success, or
the program never ends. A feature that ours lacks is not a difference that we chose. Those are
under Limits in the [page of each command](commands), and the largest are in the
[README](../README.md#whats-missing).

Whether ours is better is our opinion. So each entry says what both programs do, and has an
example that shows it.

Each example ran with the program of Debian 13, with ours, and with the program of Debian
unstable as it was on December 27, 2026. Where the version in unstable already does what ours
does, the entry says so. In all the others, unstable still did the same as Debian 13.

Ours has faults of its own. The same runs found some, and those are bugs to repair, and no
entries here.

### Run an example

**Use a container that you can throw away.** Several of these examples delete or overwrite
files on purpose, and some of them remove system folders. This image has most of the original
programs. The examples for `teapot` need the package `nginx` as well:

```sh
docker build -t breenix-bcapture-linux -f tools/bcapture/linux.Dockerfile tools/bcapture
docker run --rm -it --privileged --tmpfs /t:exec,mode=1777 -w /t breenix-bcapture-linux bash
```

`--privileged` is for the examples that mount something. Paste one, and look at the result.
Take a new container for each one, because some leave a server or a changed account behind.
Some need a server that the example does not start. A remark at its end says so.

For ours, build the commands into a folder, and put it first in the container's PATH. On a
Mac, `install.sh` needs `--target aarch64-unknown-linux-musl` too:

```sh
sh scripts/install.sh --privileged --original-names DIR
docker run --rm -it --privileged --tmpfs /t:exec,mode=1777 -w /t -v "DIR:/ours:ro" \
  breenix-bcapture-linux bash
export PATH=/ours:$PATH
```

DIR is the full path of a new folder. The examples for `sudo` and `newgrp` need set-user-ID
programs: copy ours over a file in the container that has that bit.

<!-- differences: written by scripts/drop-in-better.py -->

### Lost data: 52

**ar**\
*The original:* Goes on after a syntax error, and saves the archive without that member, with status 0.\
*Ours:* Ends there with status 1, and saves nothing.

```sh
for i in a b c; do echo $i > $i.txt; done; printf 'CREATE lib.a\nADDMOD a.txt\nADMOD b.txt\nADDMOD c.txt\nSAVE\nEND\n' | ar -M; echo "status $?"; ar t lib.a
```

**badblocks**\
*The original:* Empties the image that it is asked to test. A hard link to it, or a loop device over it, gives the same result.\
*Ours:* Refuses the tested image as the file for the list, by whatever name, and a disk.

```sh
head -c 1M /dev/urandom > disk.img; badblocks -o disk.img disk.img; echo "status $?"; ls -l disk.img
```

**bunzip2**\
*The original:* The second result overwrites the first, whose source is already gone. With -kf on a link to the place of its own result, it loses the only copy too.\
*Ours:* The first keeps the name, and the second input stays as it is, with an error.

```sh
echo one | bzip2 > a.bz2; echo two | bzip2 > a.bz; bunzip2 -f a.bz2 a.bz; echo "status $?"; ls; cat a
```

**cpio**\
*The original:* Removes the file that would be copied onto itself.\
*Ours:* Refuses that copy with status 2, and leaves the file alone, also when a link leads to the same folder.

```sh
echo data > f; echo f | cpio -pdu .; echo "status $?"; ls -l f
```

**csplit**\
*The original:* Empties the input when a piece has its name, and removes it when a pattern is not found.\
*Ours:* Stops with an error before the input changes, also when a link leads to the input.

```sh
seq 4 > xx00; csplit xx00 '/no such line/'; echo "status $?"; ls -l xx00
```

**curl**\
*The original:* The pipe is used up by the first try, so the second try sends an empty file in its place, and curl ends with status 0.\
*Ours:* Does not try again once a part of the pipe went out, and ends with status 65. A file named after -T is sent again in both.

```sh
((sleep 4; printf 'HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n') | nc -l -q 1 8080; (sleep 5; printf 'HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n') | nc -l -q 1 8080) & sleep 1; echo 'the backup' | curl -sS -m 20 --retry 2 --retry-delay 2 -T - http://localhost:8080/backup; echo "status $?"
```

**curl**\
*The original:* Empties the file, by its own name, a hard link, or a symbolic link.\
*Ours:* The file stays as it is.

```sh
echo data > f; ln f g; curl -sS -T f "file://$PWD/g"; echo "status $?"; ls -l f
```

**debugfs**\
*The original:* Writes to a file system that is mounted, and e2fsck then finds errors.\
*Ours:* Refuses to open for writing one that is mounted or in use.

```sh
truncate -s 8M img; mke2fs -q img; mkdir m; L=$(losetup -f --show img); mount $L m; echo hi > m/f; sync; debugfs -w -R 'mkdir zz' $L; umount m; e2fsck -fn $L; losetup -d $L
```

**deluser**\
*The original:* adduser 3.152 takes every value but 0 for yes, so "REMOVE\_HOME = no" removes the home directory. adduser 3.162 of Debian unstable keeps it, as ours does.\
*Ours:* Keeps it for no, and for a 0 in quotation marks or in front of a comment.

```sh
useradd -m bob; sed -i 's/^#*REMOVE_HOME.*/REMOVE_HOME = no/' /etc/deluser.conf; deluser bob; ls -d /home/bob
```

**deluser**\
*The original:* Removes the whole folder that the account names as its home, although it belongs to root: /var/lib with the package database here, and with -d / the programs, the libraries, and /etc/passwd.\
*Ours:* Says that the folder is not owned by the account, and leaves it. The account is removed.

```sh
useradd -M -d /var/lib svc; deluser --remove-home svc; ls -d /var/lib  # in a throwaway container only
```

**deluser**\
*The original:* Also removes the files of the other account that has the same user ID, its home included.\
*Ours:* Refuses with status 82, and changes nothing.

```sh
useradd -m bob; useradd -m -o -u $(id -u bob) amy; deluser --remove-all-files bob; ls -d /home/amy  # in a container, take its own file system out of EXCLUDE_FSTYPES in /etc/deluser.conf first
```

**e2image**\
*The original:* Writes the image over the volume that it reads, when the name leads there, and the volume is destroyed.\
*Ours:* Refuses a destination that is the volume under another name, that is mounted, or that is too small.

```sh
truncate -s 8M img; mke2fs -q -t ext4 img; ln -s img sym; e2image img sym; echo "status $?"; e2fsck -fn img; ls -l img
```

**e2image**\
*The original:* Empties the older image first, and leaves nothing when the volume can no longer be read.\
*Ours:* Writes the new image beside the older one, which stays until the new one is whole. On a file system that cannot do that, asks for another name.

```sh
truncate -s 8M img; mke2fs -q -t ext4 img; e2image -Q img good.qcow2; truncate -s 64k img; e2image -Q img good.qcow2; echo "status $?"; ls -l good.qcow2
```

**fsck**\
*The original:* Starts the checker of ext2 on a disk with partitions, which brings an older ext4 back and writes it over the partition table.\
*Ours:* Ends with status 8, and changes nothing. The checker of ext2 starts only when nothing else is known to be there, or when ext2, ext3, or ext4 was named.

```sh
truncate -s 64M img; mke2fs -q -t ext4 -b 1024 img; dd if=/dev/zero of=img bs=1024 count=2 conv=notrunc 2>/dev/null; echo '2048,,L' | sfdisk -q -X gpt img; fsck -y "$PWD/img" > /dev/null 2>&1; echo "status $?"; sfdisk -d img; blkid img
```

**fsck.fat**\
*The original:* Repairs a device that is mounted, while the kernel writes to it.\
*Ours:* Refuses to repair a mounted device. It still checks one with -n.

```sh
truncate -s 8M img; mkfs.fat img > /dev/null; mkdir m; L=$(losetup -f --show img); mount $L m; echo hi > m/F; sync; printf '\001' | dd of=$L bs=1 seek=37 conv=notrunc 2>/dev/null; fsck.fat -a $L; echo "status $?"; umount m; losetup -d $L
```

**ftpd**\
*The original:* Empties the older file on the server when the data connection of an upload cannot be made.\
*Ours:* The file stays as it was.

```sh
(sleep 1; printf 'USER up\r\n'; sleep 1; printf 'PASS up1\r\n'; sleep 1; printf 'PORT 127,0,0,1,200,9\r\n'; sleep 1; printf 'STOR f\r\n'; sleep 2; printf 'QUIT\r\n'; sleep 1) | nc 127.0.0.1 21; ls -l /home/up/f  # where an ftpd runs, and its account up with the password up1 has a file f
```

**fuser**\
*The original:* Kills the users of the file system that now lies over the named mount point, though they have nothing to do with it.\
*Ours:* A mount that cannot be reached does not count, so nobody is signaled.

```sh
mkdir a; mount -t tmpfs one a; mkdir a/m; mount -t tmpfs inner a/m; mount -t tmpfs cover a; mkdir a/m; (cd a; exec sleep 30) & sleep 1; fuser -Mkm a/m; sleep 1; ps -C sleep; umount a; umount a/m; umount a
```

**gawk**\
*The original:* A file that the program skips in BEGINFILE, for example because it cannot be read, is left empty, with status 0.\
*Ours:* A skipped file keeps its contents.

```sh
echo data > a; echo data > b; gawk -i inplace 'BEGINFILE { if (FILENAME == "a") nextfile } { print toupper($0) }' a b; echo "status $?"; wc -c a b
```

**gawk**\
*The original:* writea() empties the older file first, and on a full disk nothing is left of it.\
*Ours:* Puts a complete new file in its place, so the older one stays.

```sh
mkdir s; mount -t tmpfs -o size=100k t s; gawk -l rwarray 'BEGIN { a[1] = "old"; writea("s/st", a) }'; gawk -l rwarray 'BEGIN { for (i = 0; i < 9000; i++) a[i] = "xxxxxxxxxxxxxxxxxxxx" i; print writea("s/st", a) }'; ls -l s; umount s
```

**grpunconv**\
*The original:* With two lines of one name in gshadow, keeps one password, loses the other, and removes gshadow.\
*Ours:* Changes nothing, and ends with status 3.

```sh
groupadd g; echo 'g:$6$abc$HASH1:amy:' >> /etc/gshadow; grpunconv; echo "status $?"; grep ^g: /etc/group; ls /etc/gshadow
```

**gunzip**\
*The original:* The second result overwrites the first, whose source is already gone.\
*Ours:* The first keeps the name, and the second input stays as it is, with a warning and status 2.

```sh
echo one | gzip > a.tgz; echo two | gzip > a.tar.gz; gunzip -f a.tgz a.tar.gz; echo "status $?"; ls; cat a.tar
```

**iconv**\
*The original:* Converts a file in place, and when the disk is full, a part of the text is lost.\
*Ours:* Finishes the result in a temporary file first. If it does not fit, that file is kept and named, so all of the text is there.

```sh
mkdir s; mount -t tmpfs -o size=1m t s; tr '\0' '\351' < /dev/zero | head -c 900000 > s/f; iconv -f latin1 -t utf-8 -o s/f s/f; echo "status $?"; ls -l s; ls -l /tmp; umount s
```

**ip**\
*The original:* Looks at nothing beside the ID, and deletes a next hop that is not of protocol static.\
*Ours:* Every word counts, and only what matches is deleted.

```sh
unshare -n sh -c 'ip link add d0 type dummy; ip link set d0 up; ip nexthop add id 2 dev d0; ip nexthop flush id 2 protocol static; ip nexthop'
```

**ipcrm**\
*The original:* Drops the digits of a key that do not fit, and so removes an object with another key.\
*Ours:* Refuses such a number.

```sh
ipcmk -M 100; k=$(ipcs -m | awk '/^0x/ { print $1; exit }'); ipcrm -M 0x1${k#0x}; echo "status $?"; ipcs -m
```

**ln**\
*The original:* Replaces the link with a link to its own name, and what it led to is lost, with status 0.\
*Ours:* Refuses, whatever way the folder is written.

```sh
mkdir d; echo x > d/file; ln -s d/file l; ln -sf l .; echo "status $?"; readlink l
```

**localedef**\
*The original:* Writes the new locale over the files of the other one behind the link.\
*Ours:* Refuses such a name.

```sh
mkdir loc; localedef -i en_US -f UTF-8 ./loc/en; ln -s en loc/my; md5sum loc/en/LC_TIME; localedef -i de_DE -f UTF-8 ./loc/my; echo "status $?"; md5sum loc/en/LC_TIME
```

**logrotate**\
*The original:* After "compress" is added to a configuration, the newest plain archive is overwritten at the next rotation, with status 0.\
*Ours:* The plain archive moves up like the others.

```sh
echo new > x.log; echo old > x.log.1; printf '%s/x.log {\nrotate 5\ncompress\n}\n' "$PWD" > conf; chmod 644 conf; logrotate -f -s st conf; echo "status $?"; ls; zcat -f x.log.*
```

**logrotate**\
*The original:* Writes over the file x.log.tmp, which holds the log of an interrupted run.\
*Ours:* Renames the older file, and keeps it.

```sh
echo cur > x.log; echo left > x.log.tmp; printf '%s/x.log {\nrotate 5\nrenamecopy\n}\n' "$PWD" > conf; chmod 644 conf; logrotate -f -s st conf; ls; cat x.log*
```

**lzop**\
*The original:* Empties the older file before it has read the input, so with a damaged input nothing is left.\
*Ours:* The older file stays until the checks have passed.

```sh
echo 'old and good' > f; seq 9999 | lzop | head -c 900 > f.lzo; lzop -df f.lzo; echo "status $?"; ls -l f
```

**mke2fs**\
*The original:* mke2fs 1.47.2 lets only the last -E count, so the offset is dropped without a word, and the file system at the start of the image is overwritten. mke2fs 1.47.4 of Debian unstable keeps the offset, as ours does.\
*Ours:* Every -E counts, so the offset holds.

```sh
truncate -s 16M img; mke2fs -q -t ext4 -L FIRST img 4M; mke2fs -q -F -t ext4 -L SECOND -E offset=8388608 -E nodiscard img 4M; blkid -p -s LABEL img
```

**mke2fs**\
*The original:* Writes over the older file system at the offset without a question, though it asks when one lies at the start.\
*Ours:* Asks before it replaces something that it knows, at the start or at the offset.

```sh
truncate -s 16M img; mke2fs -q -t ext4 -L OLD -E offset=8388608 img 4M; (sleep 1; echo n; sleep 1) | script -qec 'mke2fs -q -t ext4 -L NEW -E offset=8388608 img 4M' /dev/null; blkid -p -O 8388608 -s LABEL img  # script stands for a terminal, and n for the answer
```

**mount**\
*The original:* Mounts the image a second time from the first loop device, so one file system is mounted from two devices, and each writes over the other.\
*Ours:* Takes the device that is mounted already.

```sh
truncate -s 8M img; mke2fs -q img; mkdir a b; L1=$(losetup -f --show img); L2=$(losetup -f --show img); mount $L2 a; mount -o loop img b; grep "$PWD/[ab] " /proc/self/mounts | sed 's/ rw.*//'; umount b; umount a; losetup -d $L1 $L2
```

**mv**\
*The original:* When the other file system has no room for an extended attribute, removes the source all the same and ends with status 0, so the attribute is gone.\
*Ours:* The move fails with status 1, and the source stays. Where a file system keeps no attributes at all, such as FAT, both move the file, and ours says what is lost.

```sh
truncate -s 4M img; mkfs.ext4 -q -I 128 -b 1024 img; mkdir e a; mount -o loop img e; mount -t tmpfs t a; echo y > a/f; setfattr -n user.k -v "$(head -c 3000 /dev/zero | tr '\0' x)" a/f; mv a/f e/f; echo "status $?"; ls a e; umount e a
```

**mv**\
*The original:* Loses the older file at the destination when the disk is full, and leaves a cut copy or an empty file under the final name.\
*Ours:* Copies beside the destination, and takes the name only when the copy is whole, so the older file stays.

```sh
mkdir a e; mount -t tmpfs -o size=1m t e; echo keep > e/x; head -c 3000000 /dev/zero > a/x; mv a/x e/x; echo "status $?"; ls -l e; umount e
```

**pwunconv**\
*The original:* Removes /etc/shadow although a line in it is damaged, and that password is lost.\
*Ours:* Changes nothing, names the line, and says how to repair it.

```sh
useradd bob; echo bob:secret | chpasswd; sed -i 's/^\(bob:[^:]*\):.*/\1/' /etc/shadow; pwunconv; echo "status $?"; ls /etc/shadow; grep ^bob: /etc/passwd
```

**resize2fs**\
*The original:* With -f, shrinks a volume whose journal still has to be replayed, with status 0, and the contents of the file keep are gone.\
*Ours:* Does not go on with a journal to replay, also with -f.

```sh
truncate -s 64M img; mke2fs -q -t ext4 -b 1024 img; mkdir m; L=$(losetup -f --show img); mount $L m; head -c 40000000 /dev/zero > m/big; sync; head -c 3000000 /dev/urandom > m/keep; sync; rm m/big; for i in $(seq 200); do echo $i > m/f$i; done; sync -f m; cp img crash; cp m/keep keep; umount m; losetup -d $L; resize2fs -f crash 12M; echo "status $?"; e2fsck -fy crash > /dev/null 2>&1; echo "e2fsck $?"; debugfs -R 'dump keep k' crash; cmp keep k && echo same
```

**scp and sftp**\
*The original:* Empties the file on the server when both names lead to it, with status 0. sftp empties one that is put onto itself. (scp -O does not.)\
*Ours:* Leaves the file as it is.

```sh
ssh h 'echo data > a'; scp -q h:a h:a; echo "status $?"; ssh h 'ls -l a'  # h is a machine with an SSH server
```

**sfdisk**\
*The original:* When the log cannot be begun, writes the new table all the same and leaves the data behind, so the partition holds nothing. It also moves a partition that is mounted.\
*Ours:* Changes nothing, not even the table, when the data cannot be moved.

```sh
truncate -s 64M img; echo '2048,20480,83' | sfdisk -q img; mke2fs -q -F -t ext4 -E offset=1048576 img 10M; echo '40960,' | sfdisk -q --move-data=/none/log img -N 1; echo "status $?"; sfdisk -d img | tail -1
```

**sfdisk**\
*The original:* Discards the areas although --no-act was given. It also takes a disk with one FAT file system and no partitions for free space.\
*Ours:* Only lists the areas with --no-act, and refuses a disk that has a file system of its own.

```sh
truncate -s 64M img; echo '2048,20480,83' | sfdisk -q img; L=$(losetup -f --show img); printf HELLO | dd of=$L bs=1 seek=30000000 conv=notrunc 2>/dev/null; sfdisk --no-act --discard-free $L; dd if=$L bs=1 skip=30000000 count=5 2>/dev/null | od -c; losetup -d $L
```

**sudoedit**\
*The original:* Writes your copy over a file that somebody else changed while you edited it, and over their change.\
*Ours:* Refuses to overwrite such a file, and keeps your copy.

```sh
echo one > conf; printf '#!/bin/sh\necho "other admin" >> %s/conf\necho mine >> "$1"\n' "$PWD" > e; chmod +x e; EDITOR=$PWD/e sudoedit "$PWD/conf"; echo "status $?"; cat conf  # as root, whom sudoers allows everything
```

**tar**\
*The original:* Writes the snapshot as if the file that could not be read were saved, so no later backup has it, even one by root, until it changes.\
*Ours:* Keeps the older snapshot and warns, so that the next backup takes the file.

```sh
mkdir d; echo one > d/a; echo two > d/b; chown -R 1000 . ; chown 0 d/a; chmod 600 d/a; setpriv --reuid 1000 --clear-groups tar -cf 0.tar --ignore-failed-read -g snap d; sleep 1; echo new > d/c; tar -cf 1.tar -g snap d; tar -tf 0.tar; tar -tf 1.tar
```

**tar**\
*The original:* Removes a file that changed after it was read, so the newer contents are in neither place.\
*Ours:* Reports the changed file, leaves it, and ends with status 2.

```sh
mkdir d; echo first > d/a; mkfifo p; head -c 1000000 /dev/zero > d/big; tar -cf p --remove-files d/a d/big & sleep 1; (head -c 1200 > a.tar; echo later >> d/a; cat >> a.tar) < p; wait; ls d; tar -xOf a.tar d/a
```

**teapot (nginx)**\
*The original:* Sends the PUT on without its body (nc shows Content-Length: 0), so an empty file takes the place of the older one at the other server, and the client gets 201.\
*Ours:* Gives the client the error 413. Only GET and HEAD go on without their body.

```sh
echo "user root; pid $PWD/pid; events {} http { access_log off; client_max_body_size 10; server { listen 8080; error_page 413 = @big; location / { proxy_pass http://127.0.0.1:8081; } location @big { proxy_pass http://127.0.0.1:8081; } } }" > n.conf; nginx -c "$PWD/n.conf"; printf 'HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n' | nc -l -q 1 8081 & sleep 1; curl -s -m 5 -X PUT -d 'a body that is too long' -w '%{http_code}\n' http://127.0.0.1:8080/file; kill $(cat pid)  # nginx is a link to teapot for ours
```

**unzip** (CVE-2015-9261)\
*The original:* Leaves what it could unpack in its place.\
*Ours:* Does not write a damaged file, and keeps an older one of that name.

```sh
echo 504b03041400000008000000210001000000050000000500000001000000610312000000504b01021e0314000000080000002100010000000500000005000000010000000000000000000000a4810000000061504b050600000000010001002f000000240000000000 | perl -ne 'chomp; print pack "H*", $_' > a.zip; mkdir dest; echo old > dest/a; unzip -oq a.zip -d dest; echo "status $?"; od -c dest/a
```

**userdel**\
*The original:* Removes the home that another account has too, or that has the home of another account in it.\
*Ours:* Refuses and changes nothing, by whatever name, link, or bind mount the folder is reached.

```sh
useradd -m bob; useradd -M -d /home/bob amy; echo data > /home/bob/f; userdel -r bob; echo "status $?"; ls /home/bob
```

**usermod**\
*The original:* When the home cannot be moved, still gives the account the new path, and leaves the files at the old one, so the user logs in to a folder without them.\
*Ours:* Changes nothing, and ends with status 12.

```sh
useradd -m bob; echo data > /home/bob/f; mkdir /home/new; usermod -m -d /home/new bob; echo "status $?"; grep ^bob: /etc/passwd; ls /home/bob /home/new
```

**watchdog**\
*The original:* Accepts a regular file as the watchdog device, and writes over its start.\
*Ours:* Accepts only a character device.

```sh
seq 99 > data; echo "watchdog-device = $PWD/data" > conf; timeout 3 watchdog -F -c "$PWD/conf" > /dev/null 2>&1; head -c 9 data | od -c
```

**wipefs**\
*The original:* Erases the signature of an image that is mounted through a loop device, though it refuses the device itself.\
*Ours:* Counts such an image as in use, and refuses it unless -f is given.

```sh
truncate -s 8M img; mke2fs -q img; mkdir m; mount -o loop img m; wipefs -a img; echo "status $?"; umount m
```

**xz, unxz, lzma, and unlzma**\
*The original:* Removes the older file first, so with a damaged input nothing is left. A full disk or a signal does the same.\
*Ours:* The older file stays until the new one is whole.

```sh
echo 'old and good' > f; seq 9999 | xz | head -c 900 > f.xz; xz -dkf f.xz; echo "status $?"; ls; cat f
```

**xz, unxz, lzma, and unlzma**\
*The original:* The second result overwrites the first, whose source is already gone.\
*Ours:* The first keeps the name, and the second input is an error and stays.

```sh
echo one | xz > a.txz; echo two | xz > a.tar.xz; xz -df a.txz a.tar.xz; echo "status $?"; ls; cat a.tar
```

**zip**\
*The original:* Takes the pattern /data/\* for data/\* in the current folder when the archive has such an entry, and with -m deletes the wrong file.\
*Ours:* Takes the file from /data, where the name points.

```sh
mkdir -p data /data; echo rooted > /data/f; echo mine > data/f; zip -q a.zip data/f; echo 'mine, newer' > data/f; zip -m a.zip '/data/*'; ls data /data
```

**zipsplit**\
*The original:* Writes a part over the archive that it reads when the name of that part leads there, and the archive is lost.\
*Ours:* Looks at all names first, and ends with status 15 before it writes anything.

```sh
for i in 1 2 3; do head -c 30000 /dev/urandom > f$i; done; zip -q all.zip f1 f2 f3; ln -s all.zip all1.zip; zipsplit -n 40000 all.zip; echo "status $?"; ls -l all.zip
```

### Security: 50

**ar** (CVE-2025-46394)\
*The original:* Sends them to the terminal.\
*Ours:* On a terminal, shows control characters in member names as escapes.

```sh
f=$(printf 'a\033[2Jb'); echo x > "$f"; ar qc a.a "$f"; script -qec 'ar t a.a' /dev/null | od -c
```

**bash**\
*The original:* When the environment has no PATH, its own ends with the current folder, so a mistyped command can come from anyone who can write there.\
*Ours:* The built-in PATH has only the system folders.

```sh
mkdir up; printf '#!/bin/sh\necho HIJACK\n' > up/sl; chmod +x up/sl; cd up; env -i "$(command -v bash)" -c 'echo "$PATH"; sl'
```

**blkid**\
*The original:* Prints the line end as it is, so whoever wrote the disk adds a property of their own to what udev reads.\
*Ours:* Writes control characters in such a value as codes.

```sh
blkid -p -o udev img  # an image whose LUKS2 header has the subsystem "x\nSYSTEMD_WANTS=evil.service"
```

**cp**\
*The original:* While a private file is copied with its mode over an older file, everybody who could read the older file can read the new contents.\
*Ours:* The file is open to its owner alone until the copy is done.

```sh
mkfifo p; chmod 600 p; echo pub > dest; chmod 644 dest; (echo secret; sleep 2) > p & cp -p --copy-contents p dest & sleep 1; ls -l dest; setpriv --reuid 1000 --clear-groups cat dest; wait
```

**cp**\
*The original:* Root's copy of another user's set-user-ID program is a set-user-ID program of root.\
*Ours:* Drops the set-ID bits when the copy has another owner or group. -p as root keeps owner and bits in both.

```sh
cp /bin/true prog; chown 1000:1000 prog; chmod 6755 prog; cp --preserve=mode prog copy; ls -ln copy
```

**cpio**\
*The original:* Follows a symbolic link that is already in the destination, and replaces a file outside the destination.\
*Ours:* Refuses names below such a link, with status 2. --absolute-filenames allows them.

```sh
mkdir -p src/d out victim; echo new > src/d/f; echo old > victim/f; ln -s ../victim out/d; cd src; echo d/f | cpio -pdu ../out; echo "status $?"; cat ../victim/f
```

**cpio**\
*The original:* The file gets the set-user-ID and set-group-ID bits although its owner is now somebody else, so the program lends that user's rights to everybody. With --no-preserve-owner, root gets a set-user-ID program of root's own.\
*Ours:* A file gets each bit only if it has the owner or the group that the archive gives.

```sh
cp /bin/true prog; chown 1000:1000 prog; chmod 6755 prog; echo prog | cpio -o -H newc > a.cpio 2>/dev/null; mkdir o; chmod 777 o; cd o; setpriv --reuid 1001 --regid 1001 --clear-groups cpio -id < ../a.cpio; ls -ln prog
```

**cpio** (CVE-2025-46394)\
*The original:* The package 2.15+dfsg-2 of Debian 13 sends them to the terminal. The package 2.15+dfsg-3 of Debian unstable shows escapes, as ours does.\
*Ours:* On a terminal, shows control characters in member names as escapes.

```sh
f=$(printf 'a\033[2Jb'); echo x > "$f"; echo "$f" | cpio -oO a.cpio 2>/dev/null; script -qec 'cpio -itF a.cpio' /dev/null | od -c
```

**cpio** (CVE-2023-7207)\
*The original:* Follows the link, and can replace a file outside the target directory, although --no-absolute-filenames was given.\
*Ours:* Refuses a member that passes through an existing symbolic link. --absolute-filenames allows it.

```sh
mkdir -p l dest outside; echo new > l/f; echo old > outside/f; echo l/f | cpio -oO a.cpio 2>/dev/null; ln -s ../outside dest/l; cpio -iduF a.cpio --no-absolute-filenames -D dest; echo "status $?"; cat outside/f
```

**cpio** (CVE-2005-1229)\
*The original:* Accepts it unless --no-absolute-filenames is given.\
*Ours:* Refuses a member with a parent component. --absolute-filenames allows it.

```sh
mkdir in dest; echo x > up; (cd in; echo ../up | cpio -oO ../a.cpio 2>/dev/null); rm up; cpio -idF "$PWD/a.cpio" -D dest; echo "status $?"; ls up
```

**curl**\
*The original:* Goes on, and hands over the file, when another line of known\_hosts still lists the revoked key. ssh itself refuses.\
*Ours:* A revoked key ends the transfer, whatever other lines say.

```sh
ssh -p 2222 h echo in; sed 's/^/@revoked /' ~/.ssh/known_hosts > r; cat r >> ~/.ssh/known_hosts; ssh -o BatchMode=yes -p 2222 h echo in 2>&1 | tail -1; curl -sS -u root: --key ~/.ssh/id_ed25519 --pubkey ~/.ssh/id_ed25519.pub sftp://h:2222/etc/passwd 2>&1 | grep . | head -1  # with a server on port 2222
```

**curl**\
*The original:* curl 8.14.1 sends the line ends of the URL as they are, so a URL from somewhere else can give commands to another server on the network. curl 8.24.0 of Debian unstable refuses the URL as ours does.\
*Ours:* Refuses the URL. A tab, which gopher needs for a search, still goes out.

```sh
nc -l 7070 & sleep 1; curl -sS -m 2 'gopher://localhost:7070/_SET%20x%20y%0D%0AFLUSHALL%0D%0A'; echo "status $?"
```

**curl**\
*The original:* Takes the address of the other name for bank.example, and connects to it.\
*Ours:* An answer counts only for the name that was asked for, and for the aliases that lead on from it. Here it ends with status 6.

```sh
curl --doh-insecure --doh-url https://127.0.0.1:8443/dns-query http://bank.example:8080/  # with a DNS over HTTPS server that answers every question with an address of other.example
```

**curl**\
*The original:* curl 8.14.1 prints the line end of the certificate as it is, so a server can write "SSL certificate verify ok." into the output of -v. curl 8.24.0 of Debian unstable shows it as \\0A, as ours does.\
*Ours:* Shows such characters as codes, such as \\0A.

```sh
openssl req -x509 -newkey rsa:2048 -nodes -keyout k.pem -out c.pem -subj "$(printf '/O=x\n*  SSL certificate verify ok./CN=localhost')" 2>/dev/null; openssl s_server -accept 8443 -cert c.pem -key k.pem -www -quiet & sleep 1; curl -skv -m 3 https://localhost:8443/ 2>&1 | grep -A1 subject
```

**curl**\
*The original:* The new file, which holds the secrets of each connection, is readable by every user (mode 644).\
*Ours:* The new file is for its owner alone (mode 600).

```sh
openssl req -x509 -newkey rsa:2048 -nodes -keyout k.pem -out c.pem -subj /CN=localhost 2>/dev/null; openssl s_server -accept 8443 -cert c.pem -key k.pem -www -quiet & sleep 1; umask 022; SSLKEYLOGFILE=keys curl -sk -m 3 https://localhost:8443/ > /dev/null; ls -l keys
```

**debugfs**\
*The original:* Writes through a link that lies where a file should go, into the older file. A hard link works too.\
*Ours:* Refuses the link, and leaves the older file alone.

```sh
mkdir i out; echo evil > i/f; mke2fs -q -d i img 4M; echo old > victim; ln -s ../victim out/f; debugfs -R 'rdump f out' img; cat victim
```

**dig**\
*The original:* Sends the question over UDP in the clear (nc shows the name), although +tls stands there. If an answer comes, it says (TLS). +notls-hostname and +notls-certfile after +tls do the same.\
*Ours:* Stays with TLS, and drops only the check that was turned off.

```sh
(timeout 4 nc -u -l 8853 | od -c | head -4) & sleep 1; dig @127.0.0.1 -p 8853 +tls +notls-ca +tries=1 +time=2 secret.example; wait
```

**dig**\
*The original:* When the server is given by its address, as resolvers mostly are, +tls-ca takes a certificate for any name that the authority signed, and sends the question to that server (s\_server shows it).\
*Ours:* Refuses a certificate that is not for that address, and takes a right one.

```sh
openssl req -x509 -newkey rsa:2048 -nodes -keyout ak.pem -out ca.pem -subj /CN=authority 2>/dev/null; openssl req -newkey rsa:2048 -nodes -keyout k.pem -out r.pem -subj /CN=attacker.example 2>/dev/null; openssl x509 -req -in r.pem -CA ca.pem -CAkey ak.pem -out c.pem 2>/dev/null; (sleep 6 | timeout 5 openssl s_server -accept 8853 -cert c.pem -key k.pem -alpn dot -quiet 2>/dev/null | od -c | head -4) & sleep 1; dig @127.0.0.1 -p 8853 +tls-ca=ca.pem +tries=1 +time=2 secret.example; wait
```

**ed**\
*The original:* Puts the bare name in place of %, so a file name can run a command, and a name with a blank becomes two names.\
*Ours:* Puts the name in single quotes.

```sh
f='x;touch HACKED'; echo hello > "$f"; printf '!cat %%\nq\n' | ed -s "$f"; ls
```

**ftp**\
*The original:* Runs the file name as a command, so a server can run commands on the client. mput does the same with a local name.\
*Ours:* Only a word that the user types can be a command. A name that a pattern finds is always a file.

```sh
printf 'prompt\nmget *\nquit\n' | ftp h; ls  # where the folder at h has a file named "|touch HACKED", and ~/.netrc has the login
```

**gawk**\
*The original:* The debugger writes .gawk\_history and .gawkrc through a link in the current folder, over a file elsewhere.\
*Ours:* Does not write there, and says so.

```sh
mkdir other; echo precious > other/f; ln -s other/f .gawk_history; ln -s other/f .gawkrc; printf 'BEGIN { print 1 }\n' > p.awk; (sleep 1; printf 'option save_history=on\nquit\n'; sleep 1) | script -qec 'gawk -D -f p.awk' /dev/null > /dev/null; cat other/f
```

**gpasswd**\
*The original:* Accepts an empty group password, which lets every user into the group.\
*Ours:* Refuses an empty password.

```sh
useradd -m bob; groupadd g; (sleep 1; printf '\n'; sleep 1; printf '\n'; sleep 1) | script -qec 'gpasswd g' /dev/null; (sleep 1; printf '\n'; sleep 1; printf 'id\n'; sleep 1; printf 'exit\n') | script -qec 'su bob -c "newgrp g"' /dev/null  # script stands for a terminal, and bob is no member of g
```

**ip**\
*The original:* Shows the key, although nokeys was given.\
*Ours:* nokeys hides the keys.

```sh
unshare -n sh -c '(timeout 2 ip xfrm monitor nokeys) & sleep 1; ip xfrm state add src 10.0.0.1 dst 10.0.0.2 proto esp spi 0x100 enc aes 0x00112233445566778899aabbccddeeff; wait'
```

**less**\
*The original:* Puts the bare name in place of % in a command, so a file name can run a command. A name given to s goes to a shell too.\
*Ours:* The shell gets such a name as a quoted variable, and a name for s never reaches a shell.

```sh
f='$(touch HACKED)'; echo x > "$f"; (sleep 1; printf '!wc -c %%\n'; sleep 1; printf '\nqq'; sleep 1) | script -qec "less '$f'" /dev/null > /dev/null; ls  # script stands for the keys !wc -c % and RETURN
```

**loadkeys**\
*The original:* Takes the default keymap of -d from the current folder first, where somebody else may have left one.\
*Ours:* Takes its own built-in map.

```sh
echo 'keycode 30 = E' > defkeymap.map; loadkeys -m -d | grep -c 0xfb45
```

**logger**\
*The original:* Over TCP, sends a line end inside a message as it is, so text from somewhere else forges a second log message. (With --octet-count both send it whole, and safely.)\
*Ours:* Sends a line end inside a message as a space, also in the tag.

```sh
nc -l 5514 & sleep 1; logger -T -n localhost -P 5514 --rfc3164 "$(printf 'name is x\n<38>Dec 27 12:00:00 host sshd[1]: Accepted password for root')"  # nc stands for the log server
```

**logrotate**\
*The original:* Run by root, writes its log through a link that another account put there, over a file of root.\
*Ours:* Refuses such a link.

```sh
mkdir /srv/app; useradd app; chown app /srv/app; echo precious > /root/file; setpriv --reuid app ln -s /root/file /srv/app/rot.log; echo '/none.log { }' > conf; chmod 644 conf; logrotate --log /srv/app/rot.log -s st conf; cat /root/file
```

**mkpasswd**\
*The original:* When a command in front of it fails and nothing comes, prints the hash of an empty password, with status 0.\
*Ours:* That input is an error. An empty line still gives the hash of an empty password.

```sh
false | mkpasswd -s; echo "status $?"
```

**mv**\
*The original:* The file gets another group at its new place, and that group gets all that the old one was allowed (640).\
*Ours:* The new group gets nothing that it did not have before (600).

```sh
mkdir p e; mount -t tmpfs t e; chmod 777 p e; echo s > p/f; chown 1000:2000 p/f; chmod 640 p/f; setpriv --reuid 1000 --regid 1000 --clear-groups mv p/f e/f; ls -ln e; umount e
```

**netstat and ipcrm**\
*The original:* Sends control characters in a name that any user can choose to the terminal of the administrator. ipcrm -v does it with the names of shared memory objects.\
*Ours:* Shows them as question marks or codes.

```sh
socat UNIX-LISTEN:"$(printf '/tmp/a\033[2Jb')" - < /dev/null & sleep 1; netstat -xl | grep tmp | cat -v
```

**ntpd**\
*The original:* Reports the mistake in its log, and runs on without the restriction. A restrict line whose host is not found is ignored too.\
*Ours:* Does not start on such a line.

```sh
printf 'restrict default ignroe\nserver localhost\n' > c; setpriv --bounding-set -sys_time --inh-caps -sys_time timeout 3 ntpd -n -c "$PWD/c"; echo "status $?"  # the mistake is in the word ignore
```

**scp**\
*The original:* scp of OpenSSH 10.0p1 opens a folder that was there and private (700) to everybody (777), without -p and past umask. OpenSSH 10.6p2 of Debian unstable leaves it alone, as ours does.\
*Ours:* Leaves the rights of an older folder alone, and gives a new one those of the source less umask.

```sh
mkdir -p src; chmod 777 src; echo x > src/f; ssh h 'mkdir -p dst/src; chmod 700 dst/src'; scp -qr src h:dst; ssh h 'stat -c %a dst/src'  # h is a machine with an SSH server
```

**sendmail**\
*The original:* Clears the high bit of each byte, which makes a line end of the second byte, so the rest of the subject becomes a Bcc field, and the letter goes to a recipient that nobody named.\
*Ours:* Sends a question mark in place of a byte that would become a line end or a null.

```sh
printf 'To: a@host\nSubject: \303\212Bcc: victim@host\n\nbody\n' > letter; sendmail -B7BIT -i -t -f me@host < letter  # where localhost takes mail on port 25; the subject begins with the letter E with a circumflex, in UTF-8
```

**setpriv**\
*The original:* Takes 4294967296 for the user ID 0, and runs the program without the restriction when the word for --landlock-access is unknown.\
*Ours:* Refuses both.

```sh
setpriv --reuid 4294967296 --clear-groups id -u; setpriv --landlock-access bogus echo 'ran without a restriction'
```

**sftp-server**\
*The original:* Ignores the unknown name after -P, so the request that was to be forbidden (remove) stays allowed.\
*Ours:* Treats an unknown name after -P or -p as an error.

```sh
ssh h 'echo x > f'; echo 'rm f' | sftp -q -b - -s '/usr/lib/openssh/sftp-server -P remve' h; ssh h 'ls f'  # h is a machine with an SSH server
```

**ssh-agent**\
*The original:* ssh-agent of OpenSSH 10.0p1 prints the path of the socket without quotes, so the shell runs what is in it, and a folder with a blank gives a wrong variable. OpenSSH 10.6p2 of Debian unstable puts quotes around it, as ours does.\
*Ours:* Puts quotes around such a path.

```sh
mkdir 'x;touch HACKED;y'; eval "$(ssh-agent -a './x;touch HACKED;y/s')"; ls; kill $SSH_AGENT_PID
```

**start-stop-daemon**\
*The original:* Takes 0, a negative number, or one that is too large from a PID file, and so signals its own process group or another process.\
*Ours:* Takes such a number as naming no process.

```sh
echo 0 > pf; setsid sh -c 'sleep 30 & start-stop-daemon --stop --pidfile "$PWD/pf"; echo "still here"'; echo "status $?"; ps -C sleep
```

**start-stop-daemon**\
*The original:* Opens the --output file as root through a link that the user of the service put there, and the service writes into a file of root.\
*Ours:* Does not follow such a link.

```sh
useradd svc; mkdir /srv/s; chown svc /srv/s; echo precious > /root/file; setpriv --reuid svc ln -s /root/file /srv/s/out; start-stop-daemon --start --background --chuid svc --output /srv/s/out --exec /bin/echo -- owned; sleep 1; cat /root/file
```

**sudo**\
*The original:* An alias that nobody defined only gets a warning, so the rule allows what it was meant to forbid: bob gets a shell of root. visudo -c calls the file "parsed OK". An alias that is defined twice does the same.\
*Ours:* Refuses everyone until the alias is repaired, and visudo -c ends with status 1.

```sh
useradd bob; echo 'bob ALL=(ALL) NOPASSWD: ALL, !SHELLS' > /etc/sudoers; visudo -c; su bob -c 'sudo -n sh -c id'
```

**tar** (CVE-2025-46394)\
*The original:* Sends them to the terminal.\
*Ours:* On a terminal, shows control characters in owner names as escapes.

```sh
echo x > f; tar -cf a.tar --owner="$(printf 'a\033[2Jb')":1 f; script -qec 'tar -tvf a.tar' /dev/null | od -c
```

**tar** (CVE-2025-45582)\
*The original:* Follows the link and can replace a file outside the target directory.\
*Ours:* Refuses a member that passes through an existing symbolic link. -P allows it.

```sh
mkdir -p one two/l outside dest; ln -s ../outside one/l; echo new > two/l/f; echo old > outside/f; tar -cf 1.tar -C one l; tar -cf 2.tar -C two l/f; tar -xf 1.tar -C dest; tar -xf 2.tar -C dest; echo "status $?"; cat outside/f
```

**tar and unzip**\
*The original:* The file gets the set-user-ID and set-group-ID bits of the archive although its owner is now somebody else, so the program lends that user's rights, or those of root, to everybody. unzip -K does the same.\
*Ours:* Sets each bit only if the file has the owner or the group that the archive names.

```sh
cp /bin/true prog; chown 1000:1000 prog; chmod 6755 prog; tar -cf a.tar prog; mkdir o; chmod 777 o; cd o; setpriv --reuid 1001 --regid 1001 --clear-groups tar -xpf ../a.tar; ls -ln prog; rm prog; tar --no-same-owner -xpf ../a.tar; ls -ln prog
```

**teapot (nginx)**\
*The original:* The location that has to verify the server refuses it at first (502), but after a request to the other location it takes over that connection, whose certificate was never checked (200).\
*Ours:* Reuses a connection only for locations with the same TLS settings, name, and certificate (502 each time).

```sh
for n in c other; do openssl req -x509 -newkey rsa:2048 -nodes -keyout $n.key -out $n.pem -subj /CN=$n 2>/dev/null; done; echo "user root; pid $PWD/pid; events {} http { access_log off; upstream back { server 127.0.0.1:8443; keepalive 4; } server { listen 8080; proxy_http_version 1.1; proxy_set_header Connection ''; location /open { proxy_pass https://back; } location /safe { proxy_pass https://back; proxy_ssl_verify on; proxy_ssl_trusted_certificate $PWD/other.pem; } } server { listen 8443 ssl; ssl_certificate $PWD/c.pem; ssl_certificate_key $PWD/c.key; location / { return 200 forged; } } }" > n.conf; nginx -c "$PWD/n.conf"; for u in safe open safe; do curl -s -o /dev/null -w "$u %{http_code}\n" http://127.0.0.1:8080/$u; done; kill $(cat pid)  # nginx is a link to teapot for ours
```

**teapot (nginx)**\
*The original:* A blank in a name that comes from a variable goes on to the name server and into the Host field, which is then not a valid one.\
*Ours:* Answers 502, and asks no name server for such a name.

```sh
echo "user root; pid $PWD/pid; events {} http { access_log off; resolver 127.0.0.1:5353 ipv6=off; server { listen 8080; location ~ ^/to/(.*) { proxy_pass http://\$1.example:8081/x; } } }" > n.conf; nginx -c "$PWD/n.conf"; curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:8080/to/a%20b; kill $(cat pid)  # with a name server that knows every name, and a web server on port 8081; nginx is a link to teapot for ours
```

**ts**\
*The original:* ts of moreutils 0.69 takes a second word for a file name, and runs it as a command when it ends in a vertical bar. moreutils 0.70 of Debian unstable refuses it, as ours does.\
*Ours:* Refuses a word after FORMAT.

```sh
echo hi | ts x 'touch HACKED|'; echo "status $?"; ls
```

**unzip** (CVE-2025-46394)\
*The original:* Shows the ASCII ones in a listed name, and only ESC in a comment.\
*Ours:* On a terminal, shows every control character in names and comments as an escape.

```sh
f=$(printf 'a\302\2332Jb'); echo x > "$f"; zip -q a.zip "$f"; script -qec 'unzip -o a.zip -d dest' /dev/null | od -c
```

**uudecode** (CVE-2002-0178)\
*The original:* Follows the link, and replaces a file elsewhere.\
*Ours:* Refuses to write through a symbolic link.

```sh
echo old > victim; ln -s victim out; echo new | uuencode out | uudecode; echo "status $?"; cat victim
```

**wget**\
*The original:* Sends the cookie, and the login of the options, to every host that the list of the server names.\
*Ours:* Sends them only to URLs with the scheme, host, and port of the list. A list from a file of the user is trusted in both.

```sh
mkdir web; echo 'http://localhost:8081/x' > web/list; (cd web; exec timeout 6 python3 -m http.server 8080 2> /dev/null) & timeout 6 nc -l 8081 & sleep 1; wget -q -t 1 -T 2 --header 'Cookie: session=SECRET' -P out -i http://localhost:8080/list; wait
```

**wget**\
*The original:* wget 1.25.0-2 puts the link of the server in the place of its own log, and the next run writes the log through it, over a file elsewhere. The package 1.25.0-3 of Debian unstable does not, as ours.\
*Ours:* Never lets a link take the place of a file that the run writes itself.

```sh
echo precious > /root/file; for i in 1 2; do wget -nv --no-retr-symlinks -r -nH -t 1 -o wget.log ftp://h/; done; ls -l wget.log; cat /root/file  # where the folder at h has a link wget.log that leads to /root/file
```

**whois**\
*The original:* Sends control characters from the record of a name, which its owner writes, to the terminal.\
*Ours:* Shows them on a terminal in visible form, such as ^\[, and leaves a pipe or a file unchanged.

```sh
printf 'Name: x\033]0;OWNED\007\r\n' | nc -l -q 1 4343 > /dev/null & sleep 1; script -qec 'whois -h localhost -p 4343 x' /dev/null | od -c
```

### Wrong answers: 10

**chage, useradd, and usermod**\
*The original:* shadow 4.17.5 takes "next month" for two months ahead, so on December 27 the account stays open until February 27. shadow 4.20.5 of Debian unstable refuses such words.\
*Ours:* Takes it for one month ahead, as date -d does.

```sh
useradd bob; date; chage -E 'next month' bob; chage -l bob | grep 'Account expires'
```

**curl**\
*The original:* curl 8.14.1 saves a part of the text and ends with status 0. curl 8.24.0 of Debian unstable ends with status 61.\
*Ours:* Ends with status 18, for a transfer that is not whole.

```sh
{ printf 'HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 3000\r\n\r\n'; seq 9999 | gzip | head -c 3000; } | nc -l -q 1 8080 > /dev/null & sleep 1; curl -sS -m 5 --compressed -o out http://localhost:8080/; echo "status $?"; wc -l out
```

**hwclock**\
*The original:* With a drift but no time of the last correction, corrects the drift since 1970: almost 3 hours here, for half a second a day. A first line that is cut short leads to a year such as 2233.\
*Ours:* Corrects nothing then.

```sh
printf '0.5 0 0.0\n0\nUTC\n' > adj; TZ=UTC hwclock --predict --utc --adjfile adj --date '2026-12-27 12:00:00'
```

**killall**\
*The original:* Takes 1m30s for 1m without a word, so a process that is 65 seconds old is not younger, and lives on. -o 1h30m signals after 1 hour.\
*Ours:* Refuses such a time.

```sh
cp /bin/sleep zz; ./zz 100 & sleep 65; killall -y 1m30s zz; echo "status $?"; ps -C zz
```

**route**\
*The original:* Drops the length 32 after -net, and deletes the default route.\
*Ours:* Keeps the length as the mask of one address, and says that there is no such route.

```sh
unshare -n sh -c 'ip link add d0 type dummy; ip addr add 10.9.0.2/24 dev d0; ip link set d0 up; ip route add default via 10.9.0.1; route del -net 0.0.0.0/32; echo "status $?"; ip route'
```

**skill and snice**\
*The original:* Drops the user that does not exist, goes by the other words, and kills the processes of everybody.\
*Ours:* Such a name matches nothing, so no process is signaled.

```sh
cp /bin/sleep zz; ./zz 30 & sleep 1; skill -KILL -c zz -u nosuchuser; echo "status $?"; sleep 1; ps -C zz
```

**sort** (CVE-2025-5278)\
*The original:* coreutils 9.7 gives the lines in the wrong order. coreutils 9.12 of Debian unstable gives the right one, as ours does.\
*Ours:* Treats a key offset near the largest integer as past the end of the line.

```sh
printf 'b\na\n' | _POSIX2_VERSION=199209 sort +0.18446744073709551614
```

**ssh**\
*The original:* When its input cannot be read, or fails in the middle, takes that for the end of the file and ends with status 0, so the server keeps a part for the whole.\
*Ours:* Says so, and ends with status 255.

```sh
ssh h 'cat > got; echo saved' < /; echo "status $?"  # h is a machine with an SSH server
```

**updatedb**\
*The original:* When the search cannot start, writes an empty database over the older one, and ends with status 0.\
*Ours:* Keeps the older database, and ends with an error.

```sh
mkdir d; echo x > d/f; updatedb --localpaths="$PWD/d" --output="$PWD/db"; updatedb --localpaths="$PWD/d" --output="$PWD/db" --localuser=nosuch; echo "status $?"; locate -d "$PWD/db" f
```

**wget**\
*The original:* When the file changes on the server between two tries, joins the start of the old version to the end of the new one, and ends with status 0.\
*Ours:* Notices another ETag, time, or size, and ends with status 4. The first part is kept.

```sh
(printf 'HTTP/1.1 200 OK\r\nETag: "1"\r\nContent-Length: 8\r\n\r\nOLD-' | nc -l -q 0 8080; printf 'HTTP/1.1 206 Partial Content\r\nETag: "2"\r\nContent-Range: bytes 4-7/8\r\nContent-Length: 4\r\n\r\nnew!' | nc -l -q 1 8080) > /dev/null & sleep 1; wget -q -t 3 --waitretry=2 --retry-connrefused -O out http://localhost:8080/f; echo "status $?"; cat out
```

### Misleading results: 3

**gawk**\
*The original:* close() gives 0 although the output was lost.\
*Ours:* close() gives -1.

```sh
gawk 'BEGIN { PROCINFO["NONFATAL"] = 1; print "x" > "/dev/full"; print close("/dev/full") }'; echo "status $?"
```

**host**\
*The original:* Prints a part of the zone, and ends with status 0.\
*Ours:* Ends with status 1.

```sh
host -p 5353 -l zone.example 127.0.0.1; echo "status $?"  # with a server that ends the connection within the zone
```

**nc**\
*The original:* Ends with status 0 when the other side resets the connection and has taken only a part.\
*Ours:* Ends with status 1.

```sh
socat -u OPEN:/dev/null TCP-LISTEN:7001,linger=0 & sleep 1; head -c 9999999 /dev/zero | nc localhost 7001; echo "status $?"
```

### Work without end: 4

**adjtimex**\
*The original:* Asks its question again and again when the input has ended.\
*Ours:* Ends with an error, and logs nothing.

```sh
timeout 3 adjtimex -l < /dev/null | wc -l
```

**dd**\
*The original:* Repeats the same error without end when nothing of the input can be read (over a million lines in 3 seconds).\
*Ours:* Stops after the first error that leaves no way on.

```sh
timeout 3 dd if=/ of=/dev/null conv=noerror 2>&1 | wc -l
```

**logger**\
*The original:* A message size of zero makes it send empty messages without end (hundreds of thousands in 2 seconds).\
*Ours:* Does not take zero.

```sh
socat -u UNIX-RECV:log OPEN:got,creat & sleep 1; echo hi | timeout 2 logger -u log -S 0; echo "status $?"; ls -l got
```

**rdate**\
*The original:* Waits without end for a server that takes the connection and does not answer (25 seconds, when timeout ended it).\
*Ours:* Goes on to the next address after 5 seconds, or stops when there is none.

```sh
nc -l 37 & sleep 1; SECONDS=0; timeout 25 rdate -p localhost; echo "status $?"; echo; kill %1 2>/dev/null
```

<!-- differences: end -->

An older and shorter list, [safer-than-gnu.tsv](portable/safer-than-gnu.tsv), has 14 cases in
which ours refuses or escapes something that the original accepts, drawn from 10 CVEs. Ten of
them are above. The other four are stricter too, but there the original is safe as well, or
ours refuses something that people do on purpose, so they are not in this list.
