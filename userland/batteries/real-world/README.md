# Real-world scripts

These are scripts that other people wrote and use, run once with the original programs and
once with ours. The two runs must make the same output, the same files, and the same
requests, and ours may take at most 1.20 times as long.

`results.tsv` is the result, failures included. `python3 run.py compare` makes it again.

## Where a script lives

| Folder | Scripts | Replaced by ours |
|---|---|---|
| [`userland/curl/real-world`](../../curl/real-world/) | about curl | curl |
| [`userland/wget/real-world`](../../wget/real-world/) | about wget | wget |
| `userland/batteries/real-world` | about several programs working together | every command the script lists |

Small helpers around a program, such as echo, cat, mkdir, and one grep or cut, do not move
a script to the shared folder. Each script has a folder of its own, which holds the script
as its author wrote it, its `LICENSE`, and in `input/` any other file of its project it needs.

`scripts.tsv` in each of the three folders has a row for each script:

- `path`, its place in its project, and `url`, a link to it at the exact commit;
- `project`, `author`, `license`, `what` it does, and the `options` it uses;
- `commands`, each Wonderland command it runs. `run.py compare` fails the inventory when a run
  shows a different set, and `../selector.py` reads it to name the scripts a change touches.
  A program called by its full path, as `/usr/bin/sort`, is not replaced and not listed;
- `absent`, commands the machine is to lack, for a script that uses wget only where there
  is no curl, or `-`;
- `run`, the line that starts it, with its arguments. It runs in bash, in a work folder that
  holds the script at its `path` and the files of `input/`. When the script needs a folder or
  a fixed date, this line gives it, and the script is not touched.

## How scripts are chosen

- The license is MIT, BSD, ISC, Apache-2.0, 0BSD, Unlicense, or CC0, and comes with the script.
- The script works as written: the original programs ran it once against the live servers.
- It does not pipe a download into a shell, need root or a password, scan, scrape in bulk,
  change anything on someone's server, fetch personal data, or get past a login or a limit.
- Whether our programs can run it is not asked. The list is committed before they first run
  any of it, and `run.py` refuses a script that is not committed.
- No script is edited, and none is dropped because ours fails. `exclusions.tsv` lists each
  candidate that was turned down after reading, and why.

Three short scripts in `proof/` are our own. They show that the runner works, and they are
in `results.tsv`, but they are not counted as real-world scripts.

## How a run works

`run.py record` runs a script against the real servers with the original programs, through
[mitmproxy](https://mitmproxy.org), which saves each exchange. From then on mitmproxy answers
from the recording and nobody's server is asked again. A script gets two live runs in all:
the one that checked it, and the recording. The recorder waits 2 seconds between requests to
one host, and it stops at 20 MB, at an answer of 401, 403, 429, 451, or 503, and at a request
that is not a GET, HEAD, or OPTIONS unless `--allow-post` says that this script's POST only
asks a question.

The scripts run in a throwaway container without privileges, mounts, credentials, or a way
to the Internet, with limits on memory, processes, and time. Every host name in it
leads to mitmproxy, whose throwaway certificate authority is in the system's store, so
a script needs no change. Each run gets a new container. The two sides are alike except
for what the first folder in PATH links to: Debian's program, or ours.

## What is compared

- standard output, standard error, and the exit status;
- each file made or changed in the work folder, the home folder, or `/tmp`: its path, bytes,
  mode, and, when the program set one, its modification time;
- each request that reached the server: method, address, HTTP version, headers in order, and body.

`masks.tsv` lists what two runs cannot share, such as the time of day and a random multipart
boundary, with the reason for each. Each mask is applied to both sides. The original also
runs twice, and a script whose original differs from itself says so in the `note`.

Not compared: how a program resolves names, its TLS handshake and HTTP/2 frames, and how it
behaves on a slow or broken network. HTTP/3, FTP, and other ports than 80 and 443 are not recorded.

## Speed

`run.py compare` times 10 pairs of runs, and the two sides take turns at going first. The
time is that in which at least one replaced program was running, so the rest of the
script does not count. The bar is the median of ours over the median of the original's.
It includes the time the replay server takes to answer, which is the same for both and draws
the ratio toward 1. `cpu ratio` compares processor time alone and has no such help. A script
whose original takes less than 20 ms is marked `too short`: starting a process is most of that,
and a ratio would say little. A script passes only when `output` is `same`: `ok` beside output
that differs may mean that ours did less.

| Column of `results.tsv` | Meaning |
|---|---|
| `exit` | the original's exit status |
| `output` | `same`, or what differs: stdout, stderr, status, files, or requests |
| `speed` | `ok`, `slow` (over 1.20), `too short`, or `-` when it was not timed |
| `reference ms`, `ours ms`, `ratio` | the medians, and ours over the original's |
| `spread` | the lowest and the highest ratio among the pairs |
| `cpu ratio` | the same for the median processor time |
| `note` | anything that weakens the row |

## Running it

It needs Python 3, Docker, and the Rust toolchain of this repository.

    python3 run.py build                          # our programs, and the two images
    python3 run.py compare                        # every script
    python3 run.py compare curl/real-world        # one folder, or one script
    python3 run.py compare --pairs 0 SCRIPT       # without the timing

A diff for each script that differs goes to `~/Library/Caches/breenix-wonderland/real-scripts/diffs`.

The recordings hold other people's pages and files, so they are not in the repository, except
where one is small and may be passed on: then it is `recording.flows` in the script's folder.
`recordings.tsv` gives the date, the number of requests, and the SHA-256 of each. To make your
own, delete the script's row there and run `python3 run.py record SCRIPT`. Please do it once,
since those are real servers, and run `compare` after it: a server may answer differently
today, but both programs still get the same answer.

## When a script stops working

The world changes, and a script should not fail here forever because an address went away
or a page changed its form. Everyday runs use the recordings, so a dead site cannot fail
them. The live sites are visited again only to refresh a recording, before a release. When
the original program fails on the live site too, the script is retired, and another one that
uses similar options for the same kind of task takes its place. When only ours fails, that is our
bug, and the script stays. A retired script leaves a line below that says what happened and
what replaced it.

None so far.

## The shared scripts

<!-- scripts: written by run.py readme -->
<!-- scripts: end -->
