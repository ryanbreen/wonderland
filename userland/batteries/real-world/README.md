# Real-world scripts

These are scripts that other people wrote and use, run once with the original programs and
once with ours. The two runs must make the same output, the same files, and the same
requests, and ours may take at most 1.20 times as long.

`results.tsv` is the result, failures included. `python3 run.py compare` makes it again.

## The latest result

On 2026-12-24, with our programs built from `0b6639d7`, all 100 scripts gave the same result as with
the originals, down to each request. None of the 69 that were long enough to time took more than 1.20
times as long.

| Scripts | Count | Same in every way | Same, and within 1.20 | Same, but slower | Same, but too short to time |
|---|---|---|---|---|---|
| about curl | 35 | 35 | 20 | 0 | 15 |
| about wget | 25 | 25 | 20 | 0 | 5 |
| shared | 40 | 40 | 29 | 0 | 11 |

The time is about half the original's in the middle script about curl, and a seventh in the middle script
about wget, where the original spends much of its time waiting. Processor time is a quarter and a third.
Two rows stand out, both of scripts that limit the rate:

- `pious-squid-update-eop-sw` takes 1.64 times the original's processor time, in 20 seconds that are
  mostly waiting.
- `cfgov-crawl` is too short to time, but ours took longer in all 20 pairs, 8.3 ms against 5.8 in the
  last 10.

The machine was not idle. A script whose spread crossed 1.20 was timed again, and its row is the last
timing, not the best.

In the first run, on 2026-12-23, built from `76054170`, none of the 100 passed. In the second, built from
`fd99ddbc`, 98 did, and 51 were slow, all because of TLS.

## Where a script lives

| Folder | Scripts | Replaced by ours |
|---|---|---|
| [`userland/curl/real-world`](../../curl/real-world/) | about curl | curl |
| [`userland/wget/real-world`](../../wget/real-world/) | about wget | wget |
| `userland/batteries/real-world` | about several programs working together | every command the script lists |

A script is about curl or wget when at most one other program works on what was downloaded.
Helpers that only print, name, place, or count files, such as echo, cat, mkdir, mktemp, head, and
wc, do not count, and tar counts once with the gzip it starts. A script goes to the shared folder
when two or more other programs do that work, or when it uses both curl and wget. That gives 35
scripts about curl, 25 about wget, and 40 shared ones, from 100 projects.

Each script has a folder of its own, which holds the script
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
  holds the script at its `path` and the files of `input/`. When the script needs a folder, or
  uses the date, this line makes the folder, or fixes the date with [`at.sh`](at.sh), and the
  script is not touched.

## How scripts are chosen

- The license is MIT, BSD, ISC, Apache-2.0, 0BSD, Unlicense, or CC0, and comes with the script.
- The script works as written: the original programs ran it once against the live servers.
- It does not pipe a download into a shell, need root or a password, scan, scrape in bulk,
  change anything on someone's server, fetch personal data, or get past a login or a limit.
- Whether our programs can run it is not asked. The list is committed before they first run
  any of it, and `run.py` refuses a script that is not committed.
- No script is edited, and none is dropped because ours fails.

The candidates came from GitHub's code search on 2026-12-23, by queries for options, hosts, and
kinds of task, so the choice leans toward variety and says nothing about how often an option is
used. For curl, 3,977 files with a suitable license were found. A filter over their text dropped
2,936 unread: those that pipe a download into a shell, install packages, name a credential, talk
to a private server, or start a tool that is not ordinary, among other things. Another 631 were
never opened. [`exclusions.tsv`](exclusions.tsv) has the 1,018 other candidates that were turned
down, 382 for curl and 636 for wget, each with the reason. Its `stage` says how far each one came:

| Stage | Meaning |
|---|---|
| `checked`, `passed` | it ran once against the live servers; some passed, and were left out for the reason given |
| `suitable` | it was read, and nothing spoke against it, but it was close to a script already chosen |
| `read` | it was turned down on reading |
| `listing`, `unpicked` | it was seen in a shortened or a long listing and passed over; for 318 of these no reason was written down, and the row says so |

What the scripts do not cover, because none that fits the rules was found: curl's `--continue-at`,
`--time-cond`, `--netrc`, `--config`, `--resolve`, `--parallel`, and `--range`, curl over FTP, and wget
with a posted form or saved cookies. Two of the wget scripts, `cfgov-crawl` and `flink-check-links`,
turn off robots.txt themselves; they were pointed at info.cern.ch, one
level deep, and at example.com, which is one page.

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

A script in [`jq/real-world`](../../jq/real-world/) has no recording. Its `fixture/` folder holds answers that we wrote,
in the shape that the service documents. Each line of `fixture.tsv` has a method, an address, a status, a type, the
file with the body, and any headers, with tabs between them, and `-` for no type or body. When lines have the same method
and address, their answers come in that order, and the last one stays. A Breenix gets the same answers: `whole` puts the
names into its `/etc/hosts`, and makes it trust the throwaway authority and nothing else.

Some servers send back the caller's address. The recorder replaces ours with 192.0.2.1, an address
[set aside for documentation](https://www.rfc-editor.org/rfc/rfc5737), before it saves an answer
or hands it to the script. A name that does not resolve in the recording does not resolve in the
replay. For FTP the recorder fetches the file, and a small stand-in in `proxy.py` holds the
conversation, both times.

The scripts run in a throwaway container without privileges, mounts, credentials, or a way
to the Internet, with limits on memory, processes, and time. Every host name in it
leads to mitmproxy, whose throwaway certificate authority is in the system's store, so
a script needs no change. All runs of a comparison share one container, and each run gets a
private space and an empty work folder in it. The two sides are alike except for what the
first folder in PATH links to: Debian's program, or ours.

## What is compared

- standard output, standard error, and the exit status;
- each file made or changed in the work folder, the home folder, or `/tmp`: its path, bytes,
  mode, and, when the program set one, its modification time;
- each request that reached the server: method, address, HTTP version, headers in order, and body.

`masks.tsv` lists what two runs cannot share, such as the time of day and a random multipart
boundary, with the reason for each. Each mask is applied to both sides. The masks and the lists
of commands were settled with `run.py check`, which runs the original alone, twice. In a comparison
the original also runs twice, and a script whose original differs from itself says so in the `note`.

Not compared: how a program resolves names, its TLS handshake and HTTP/2 frames, and how it
behaves on a slow or broken network. HTTP/3, and ports other than 80, 443, and 21, are not recorded.

## Speed

`run.py compare` times 10 pairs of runs, and the two sides take turns at going first. The
time is that in which at least one replaced program was running, so the rest of the
script does not count. The bar is the median of ours over the median of the original's.
It includes the time the replay server takes to answer, which is the same for both and draws
the ratio toward 1. `cpu ratio` compares processor time alone and has no such help. A script
on which both take less than 20 ms is marked `too short`: starting a process is most of that,
and a ratio would say little. A script passes only when `output` is `same`: `ok` beside output
that differs may mean that ours did less. A timed run whose exit status or standard output is
not that of the first run ends the comparison.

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
    python3 run.py check                          # the original against itself
    python3 run.py compare                        # every script
    python3 run.py compare curl/real-world        # one folder, or one script
    python3 run.py compare --pairs 0 SCRIPT       # without the timing
    python3 run.py whole jq/real-world            # whole machines, shells included
    python3 run.py whole batteries/large-scripts  # the same, for forty large scripts
    python3 run.py --set FOLDER whole FOLDER      # scripts from outside this repository

A diff for each script that differs goes to `~/Library/Caches/breenix-wonderland/real-scripts/diffs`.

The recordings hold other people's pages and files, so they are not in the repository, except
where one is small and may be passed on: then it is `recording.flows` in the script's folder.
`recordings.tsv` gives the date, the number of requests, and the SHA-256 of each. To make your
own, delete the script's row there and run `python3 run.py record SCRIPT` with your own public address
in `PUBLIC_ADDRESS`, so that the recording does not hold it. Please do it once,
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
| Script | Project | Author | License | What it does | Options | Commands |
|---|---|---|---|---|---|---|
| [25e-programming-bootcamp-aa-count](25e-programming-bootcamp-aa-count/aa_count.sh) | [jbkinney/25e_programming_bootcamp](https://github.com/jbkinney/25e_programming_bootcamp/blob/95cc2119ff3efabe06b80b0e7592205d1e70aac2/bash/aa_count.sh) | Justin B. Kinney | [MIT](25e-programming-bootcamp-aa-count/LICENSE) | Downloads a protein structure and counts its amino acids | `-o` | awk cat curl cut grep rm sort uniq |
| [65532-sources](65532-sources/sources.sh) | [dgl/65532](https://github.com/dgl/65532/blob/5c0ea652272ae552264429a4e403274ebf618b0a/sources.sh) | David Leadbeater | [0BSD](65532-sources/LICENSE) | Builds a list of supported Debian and Ubuntu container images from endoflife.date | `-s` | curl cut date echo tr xargs |
| [admin-scripts-wikipedia](admin-scripts-wikipedia/wikipedia.sh) | [rwbaumg/admin-scripts](https://github.com/rwbaumg/admin-scripts/blob/1f97e6d6387889fb91f9200b067508bd5d90c8ea/wikipedia.sh) | Robert W. Baumgartner | [MIT](admin-scripts-wikipedia/LICENSE) | Prints the introduction of a Wikipedia article | `-s` | curl sed |
| [ads-get-fructose](ads-get-fructose/10_get_fructose.sh) | [Beckhoff/ADS](https://github.com/Beckhoff/ADS/blob/86429369ae9ab01c51ab12c551fb72a7a7caa398/tools/10_get_fructose.sh) | Beckhoff Automation GmbH & Co. KG | [MIT](ads-get-fructose/LICENSE) | Downloads an archive only when its SHA-512 check fails, then installs its headers | `-` | dirname gzip mv rm sha512sum tar wget |
| [alpine-minirootfs](alpine-minirootfs/alpine_minirootfs) | [openzipkin/docker-alpine](https://github.com/openzipkin/docker-alpine/blob/9caa6a78656e46a76c7e470f276cbd4cedc9b091/alpine_minirootfs) | The OpenZipkin Authors | [Apache-2.0](alpine-minirootfs/LICENSE) | Builds a URL from a version and the machine type, and unpacks the archive from a pipe | `-q -O` | cut gzip sed tar uname wget |
| [asn1js-update-oid](asn1js-update-oid/updateOID.sh) | [lapo-luchini/asn1js](https://github.com/lapo-luchini/asn1js/blob/f634cc8cdfc5e666faeb2095ec84ceabddce3949/updateOID.sh) | Lapo Luchini | [ISC](asn1js-update-oid/LICENSE) | Downloads an object identifier table only when it is newer, and converts it to JavaScript | `-N --no-check-certificate` | awk cat tr wget |
| [banshee-update-tlds](banshee-update-tlds/update-tlds.sh) | [dRafaleD/Banshee](https://github.com/dRafaleD/Banshee/blob/25db95e8afdedc2aa232bd53da5340dd648cae1f/scripts/update-tlds.sh) | Eren Erdoğan | [MIT](banshee-update-tlds/LICENSE) | Refreshes a lowercased list of top-level domains from IANA, over TLS 1.2 or later only | `--fail -o --proto --show-error --silent --tlsv1.2` | curl grep head mktemp rm tail tr |
| [certviewer-check-update](certviewer-check-update/check-update.sh) | [dEajL3kA/certviewer](https://github.com/dEajL3kA/certviewer/blob/f3f43a9440defd7102c293794ec7ce7ecae0fffb/etc/utilities/uchecker/check-update.sh) | dEajL3kA | [MIT](certviewer-check-update/LICENSE) | Checks that three mirrors serve the same version file | `-q --no-check-certificate -O` | dos2unix head sha1sum wget |
| [coquitts-list-all](coquitts-list-all/list-all) | [thadeu/asdf-coquitts](https://github.com/thadeu/asdf-coquitts/blob/66632a698061c260860acc75e3ee560741a5dcda/bin/list-all) | Thadeu Esteves Jr | [MIT](coquitts-list-all/LICENSE) | Lists the stable releases of a package from the PyPI JSON API | `-q -O` | grep sort wget |
| [daily-crypto-fetch-prices](daily-crypto-fetch-prices/fetch_prices.sh) | [madjin/daily-crypto](https://github.com/madjin/daily-crypto/blob/e28ddc4708ea6d40deb7d63a453cdf4c89591029/fetch_prices.sh) | jin | [MIT](daily-crypto-fetch-prices/LICENSE) | Downloads the top 100 cryptocurrency prices and prints one line for each | `-o -s` | base64 cat curl |
| [dnstop-known-tlds](dnstop-known-tlds/mk-known-tlds.sh) | [measurement-factory/dnstop](https://github.com/measurement-factory/dnstop/blob/39da73e3719925887f17a2d0bd3609f8aa62bc09/mk-known-tlds.sh) | The Measurement Factory, Inc. | [BSD-3-Clause](dnstop-known-tlds/LICENSE) | Downloads the IANA list of top-level domains and turns it into a C array | `-O` | cat grep tr wget |
| [docker-parse-server-docker-tags](docker-parse-server-docker-tags/docker-tags) | [yongjhih/docker-parse-server](https://github.com/yongjhih/docker-parse-server/blob/6d546f0ff00780d795587bb8c3d6fdfdaca4c55b/docker-tags) | yongjhih | [Apache-2.0](docker-parse-server-docker-tags/LICENSE) | Follows a paged Docker Hub listing to its end and prints the sorted tags | `-S -s` | curl sort |
| [dockerfiles-get-versions](dockerfiles-get-versions/get_versions) | [HariSekhon/Dockerfiles](https://github.com/HariSekhon/Dockerfiles/blob/b38ac95de8be22e481385ae220ea2949fe24ba51/presto-dev/get_versions) | Hari Sekhon | [MIT](dockerfiles-get-versions/LICENSE) | Lists the Presto server versions from a Maven repository's directory page | `-S -s` | curl egrep grep sed |
| [dongtai-latest-image](dongtai-latest-image/latest_image.sh) | [HXSecurity/DongTai](https://github.com/HXSecurity/DongTai/blob/e3edbdb4b210f7a342b688cc3775f8e98a6ed981/deploy/latest_image.sh) | HXSecurity | [Apache-2.0](dongtai-latest-image/LICENSE) | Prints the newest release tags of six Docker images | `-S -s` | awk curl grep sed |
| [dot-xkcd](dot-xkcd/xkcd) | [oniani/dot](https://github.com/oniani/dot/blob/8df12f7900b29ef6fdfc6fa99c9c52d0f4fec04c/.local/bin/xkcd) | David Oniani | [MIT](dot-xkcd/LICENSE) | Finds the latest xkcd comic on its page and downloads the picture | `-o -s` | curl cut grep |
| [dotfiles-cite](dotfiles-cite/cite) | [benknoble/Dotfiles](https://github.com/benknoble/Dotfiles/blob/9e56b020462f59f20a687d0459d069bc875da782/links/bin/cite) | David Ben Knoble | [MIT](dotfiles-cite/LICENSE) | Prints a paper's BibTeX record with month names turned into numbers | `-L -S -s -w` | awk cat curl tr |
| [dotfriedrice-dtags](dotfriedrice-dtags/dtags) | [nickjj/dotfriedrice](https://github.com/nickjj/dotfriedrice/blob/444a5238ec6cb657cf801ad828d3d291c8afd84f/.local/bin/dtags) | Nick Janetakis | [MIT](dotfriedrice-dtags/LICENSE) | Lists a Docker image's tags in version order | `--silent` | curl sort |
| [electrum-freeze-distro](electrum-freeze-distro/freeze_containers_distro.sh) | [spesmilo/electrum](https://github.com/spesmilo/electrum/blob/397b390ddacdd891c4f7a284ee15598bde53299e/contrib/freeze_containers_distro.sh) | The Electrum developers and Thomas Voegtlin | [MIT](electrum-freeze-distro/LICENSE) | Finds the latest Debian snapshot in a listing, checks its URL, and writes pinned source lists | `-O` | date dirname grep sed tail wget |
| [epo-retrieve](epo-retrieve/eporetrieve) | [gtjoseph/mt3339-utils](https://github.com/gtjoseph/mt3339-utils/blob/5b2a3eb954ac1aeb243f22a170e4426ec6acb8df/eporetrieve) | Fairview 5 Engineering, LLC | [MIT](epo-retrieve/LICENSE) | Downloads a satellite orbit file and its MD5 file, and checks one against the other | `-q -O` | cut md5sum wget |
| [ethicalhive-term-sample-titles](ethicalhive-term-sample-titles/term-sample-titles.sh) | [danlex/ethicalhive](https://github.com/danlex/ethicalhive/blob/91273a02e88333aa9e8c41999c0e36e4f9289ad4/experiments/term-sample-titles.sh) | Alexandru Dan | [MIT](ethicalhive-term-sample-titles/LICENSE) | Prints the newest arXiv titles that match a query | `--data-urlencode -G -L --max-time -S -s` | curl grep sed tail tr |
| [fpicker-update-frida-version](fpicker-update-frida-version/update_frida_version.sh) | [ttdennis/fpicker](https://github.com/ttdennis/fpicker/blob/98a8eac3d4ed6022e6a587b71fbaaf029381e61f/update_frida_version.sh) | Dennis Heinze (ttdennis) | [MIT](fpicker-update-frida-version/LICENSE) | Reads the newest Frida version from a redirect address and compares it with a makefile | `-o -s -w` | awk curl grep sed tr |
| [freefirewall-update-public-suffix-list](freefirewall-update-public-suffix-list/update_public_suffix_list.sh) | [isaaclins/freefirewall](https://github.com/isaaclins/freefirewall/blob/de7cd068b436d932945bdfce894d1568705dd2d7/Scripts/update_public_suffix_list.sh) | Moamen Basel | [MIT](freefirewall-update-public-suffix-list/LICENSE) | Refreshes the Public Suffix List after checking its license header, sections, and size | `-f -L --max-time -o -S -s` | cmp curl dirname grep mktemp mv rm sed |
| [gh-download-latest](gh-download-latest/gh-download-latest) | [mnewt/dotfiles](https://github.com/mnewt/dotfiles/blob/aa3287cb06557be214fd4ed15af70460f5206f79/bin/gh-download-latest) | mnewt | [Unlicense](gh-download-latest/LICENSE) | Asks the GitHub API for the latest release, picks an asset with awk, and downloads it through xargs | `-q -O` | awk wget xargs |
| [hn-jobs-gpt-etl-get-comments](hn-jobs-gpt-etl-get-comments/get_comments.sh) | [m3at/hn_jobs_gpt_etl](https://github.com/m3at/hn_jobs_gpt_etl/blob/90574efd0b8a672b89a5dab16a770cb4852c1ed1/get_comments.sh) | Paul Willot | [MIT](hn-jobs-gpt-etl-get-comments/LICENSE) | Fetches every top-level comment of a Hacker News item and joins them into one JSON file | `-s` | curl xargs |
| [kubevirt-bump-centos-version](kubevirt-bump-centos-version/bump-centos-version.sh) | [kubevirt/kubevirt](https://github.com/kubevirt/kubevirt/blob/10f5a071a641a73847eeb5c9c79af3f3b13a2a5d/kubevirtci/hack/bump-centos-version.sh) | The KubeVirt Authors | [Apache-2.0](kubevirt-bump-centos-version/LICENSE) | Finds the newest CentOS Stream image version on a directory page | `-L --no-progress-meter` | curl grep head sort uniq |
| [nlp-service-get-dependencies](nlp-service-get-dependencies/get-dependencies.sh) | [liquidinvestigations/nlp-service](https://github.com/liquidinvestigations/nlp-service/blob/e71e18ca87a29acda9c79d5ee757a7056816fab0/get-dependencies.sh) | Liquid Investigations | [MIT](nlp-service-get-dependencies/LICENSE) | Extracts a list of language dependencies from a spaCy release's metadata | `-s` | cat curl cut grep sort tee tr |
| [nornicdb-generate-cypher-zoneinfo](nornicdb-generate-cypher-zoneinfo/generate-cypher-zoneinfo.sh) | [orneryd/NornicDB](https://github.com/orneryd/NornicDB/blob/d6ff8296c48accf38407a7d4435673f09e9d8cf3/scripts/generate-cypher-zoneinfo.sh) | NornicDB Contributors | [MIT](nornicdb-generate-cypher-zoneinfo/LICENSE) | Downloads the IANA time zone data, checks its SHA-256, compiles it, and builds a reproducible zip archive | `-f -L -o -S -s` | awk curl dirname find gzip mkdir mktemp mv rm sha256sum sort tar touch zic zip |
| [ourea-docs-etag](ourea-docs-etag/etag.sh) | [Ourea-Technologies/ourea-docs](https://github.com/Ourea-Technologies/ourea-docs/blob/5ba3a42702b22a890a02f47448de201f834bfdbe/examples/curl/etag.sh) | Ourea Technologies | [BSD-2-Clause](ourea-docs-etag/LICENSE) | Reads a weather API reply's ETag, sends it back, and prints the status of the conditional request | `--compressed -D --fail-with-body -H -o -S -s -w` | awk curl tr |
| [pg-emoji-fetch-chars](pg-emoji-fetch-chars/fetch-chars.sh) | [truthly/pg-emoji](https://github.com/truthly/pg-emoji/blob/aa891c6f30c1e75ccc5a135959b692cdcbc24c79/fetch-chars.sh) | truthly | [MIT](pg-emoji-fetch-chars/LICENSE) | Turns the Unicode emoji test file into SQL insert statements | `-s` | awk curl grep head |
| [podbag-fetch-rootfs](podbag-fetch-rootfs/fetch-rootfs.sh) | [SteelCrab/podbag](https://github.com/SteelCrab/podbag/blob/7a0d4f0d3ca825529d910fcc3b8ea36c122c8ea0/dev/fetch-rootfs.sh) | SteelCrab | [Apache-2.0](podbag-fetch-rootfs/LICENSE) | Finds the latest Alpine Linux root file system for this machine, checks its SHA-256, and unpacks it | `-f -L -o -S -s` | awk curl gzip mkdir mktemp rm sha256sum tar uname |
| [release-check-gke-lifecycle](release-check-gke-lifecycle/check-gke-lifecycle.sh) | [openshift/release](https://github.com/openshift/release/blob/39efa125d6e15a6b124679a4249d27d5c843b86c/ci-operator/config/redhat-developer/rhdh/.claude/skills/rhdh-gke-lifecycle/scripts/check-gke-lifecycle.sh) | Red Hat, Inc. | [Apache-2.0](release-check-gke-lifecycle/LICENSE) | Prints a table of supported Google Kubernetes Engine versions | `--fail -s` | curl date sort |
| [schizochytrium-hs6-genomics-fetch-new-lysis-enzyme-sequences](schizochytrium-hs6-genomics-fetch-new-lysis-enzyme-sequences/fetch_new_lysis_enzyme_sequences.sh) | [jinho1987/schizochytrium-hs6-genomics](https://github.com/jinho1987/schizochytrium-hs6-genomics/blob/40fff8cd89c500970d4bb8557961b45624170aad/scripts/fetch_new_lysis_enzyme_sequences.sh) | The HS6 study authors | [MIT](schizochytrium-hs6-genomics-fetch-new-lysis-enzyme-sequences/LICENSE) | Downloads five protein sequences from UniProt and records their lengths in a CSV file | `-o -S -s` | curl grep head mkdir sleep tail tr |
| [skip-redirect-pslrules](skip-redirect-pslrules/generate-pslrules) | [sblask-webextensions/webextension-skip-redirect](https://github.com/sblask-webextensions/webextension-skip-redirect/blob/8820aaa1690a07767641c167e8b2323e1ce771d7/bin/generate-pslrules) | Sebastian Blask | [MIT](skip-redirect-pslrules/LICENSE) | Downloads the Public Suffix List and turns it into a JavaScript module | `--directory-prefix` | awk cat dirname grep realpath sed wget |
| [smartsqlite-update](smartsqlite-update/update_sqlite.sh) | [kullo/smartsqlite](https://github.com/kullo/smartsqlite/blob/58ebc28212faf527a2f260a29fad9dbd15aa9a74/tools/update_sqlite.sh) | Kullo GmbH | [BSD-3-Clause](smartsqlite-update/LICENSE) | Downloads a chosen SQLite release, prints its SHA-1, and installs three source files | `--output-document` | cp date sha1sum unzip wget |
| [timezoned-update-tzdata](timezoned-update-tzdata/update_tzdata.sh) | [wuspy/timezoned_rs](https://github.com/wuspy/timezoned_rs/blob/754c7ae9c98f555256671a9b48f1335215b0f962/update_tzdata.sh) | Jacob Jordan | [MIT](timezoned-update-tzdata/LICENSE) | Downloads the time zone database over FTP, compiles it, and extracts each POSIX rule | `-nv` | find grep gzip mkdir mv rm tail tar wget zic |
| [tmbasic-depscheck](tmbasic-depscheck/depsCheck.sh) | [tmbasic/tmbasic](https://github.com/tmbasic/tmbasic/blob/262ce2f2c74d34ac7b92c2c21b136a1c67c0db4f/build/scripts/depsCheck.sh) | Brian Luft | [MIT](tmbasic-depscheck/LICENSE) | Reports the current version of 18 dependencies from release feeds and download pages | `--silent` | awk curl grep head sed sort tail |
| [toddog-download](toddog-download/download.sh) | [kikitux/oracle-toddog-function](https://github.com/kikitux/oracle-toddog-function/blob/1e5ce1748c5dc45cc55b095cc336967430881d6b/download.sh) | Alvaro Miranda Aguilera | [MIT](toddog-download/LICENSE) | Finds release assets through the GitHub API and feeds their URLs to wget on standard input | `-i` | curl cut grep tr wget |
| [turboocr-models](turboocr-models/download_models.sh) | [aiptimizer/TurboOCR](https://github.com/aiptimizer/TurboOCR/blob/2f0732d14fb97e68ae5c440ed79a025f464a56d4/scripts/download_models.sh) | Turbo OCR Contributors | [MIT](turboocr-models/LICENSE) | Downloads model files with retries and time limits, and checks each against the published SHA-256 list | `--tries --timeout --retry-connrefused -nv -O` | awk ls mkdir mv sha256sum wget |
| [wget-download-directory](wget-download-directory/wget-download-directory.sh) | [tcler/kiss-vm-ns](https://github.com/tcler/kiss-vm-ns/blob/89fe6fe2669fd44d2048fcee8b345a1f63571a2b/utils/wget-download-directory.sh) | tcler.yin | [BSD-2-Clause](wget-download-directory/LICENSE) | Resolves a URL with curl, counts its path depth with awk, and downloads matching files from the directory | `--recursive --no-parent -nH --cut-dirs -R -A` | awk curl wget |
| [whitetransport-public-fetch-wintun](whitetransport-public-fetch-wintun/fetch-wintun.sh) | [meanwebuser/whitetransport-public](https://github.com/meanwebuser/whitetransport-public/blob/f104a0f21102b7109f6f220bb87d90e6c7704698/apps/native-gui/scripts/fetch-wintun.sh) | meanwebuser (its license names nobody) | [MIT](whitetransport-public-fetch-wintun/LICENSE) | Downloads the Wintun archive over IPv4, checks its SHA-256, and extracts one library | `--connect-timeout --fail --ipv4 --location --max-time --output --show-error --silent` | awk curl dirname mkdir mktemp mv rm sha256sum unzip |
<!-- scripts: end -->
