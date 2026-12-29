# Real-world scripts with jq

Ten scripts that other people wrote and use, each unchanged, with its license beside it. Each one calls jq and at
least six other commands: to load a search server, to sort pull requests, to pack an extension again, to stop what
runs in the background. They run on whole machines, shells included: Debian 13 with its own commands, the same Debian
with only ours, and a Breenix.

    python3 userland/batteries/real-world/run.py whole --breenix SSH_CONFIG:HOST jq/real-world

They are ten of thirty, from thirty projects, that were chosen by their work before anybody looked at what ours could do with
them, and that ran for the first time on December 28, 2026, at `865f641e`. Of the thirty, 27 gave the same result on Debian and
26 on Breenix, and none took longer than with Debian's programs. One of the three on Debian was the runner's own fault,
and with that repaired it was 28. No difference was a fault of a command or a shell:

- `cline-add-endpoints` packs a folder with `zip -r`. The original takes the names in the order in which the file
  system lists them, and ours sorts them. `masks.tsv` now leaves the archive's bytes out, and what `unzip -t` finds in it
  is compared, with each file that it holds.
- `prowler-megaprowler` prints `jq --version`, and ours has a name of its own there. A script that takes the
  version from it with `sed 's/jq-//'` would not get a number. That line is masked too, so `later run` says
  `same` for these two because of the masks and not of a repair.
- Two scripts, which are not kept, show the order of `find` and of `grep -r`. That is the file system's, on any machine.

`results.tsv` has the first run, which stays, and the last one since. In the first run, `ruflo-daemon-manager` did not find nohup
in the box with ours. That was the runner's fault: its list of the commands that a script calls came from those
that had ended, and nohup had been killed.

The servers' answers are ours, not recordings: `fixture/` holds them, in the shape that each service documents, and
[`proxy.py`](../../batteries/real-world/proxy.py) sends them. A program that no Debian has, such as a cloud's client, is
a short stand-in in `input/`. `golden` is all that Debian's programs did: output, files, and requests, after the masks.
When they do something else, the run is not a reference: the script is not compared, and `run.py` fails.
[The shared README](../../batteries/real-world/README.md) says the rest.

<!-- scripts: written by run.py readme -->
| Script | Project | Author | License | What it does | Options | Commands |
|---|---|---|---|---|---|---|
| [clickhouse-good-prs](clickhouse-good-prs/report.sh) | [ClickHouse/ClickHouse](https://github.com/ClickHouse/ClickHouse/blob/af751229c622438325003a1999a61708dd166acf/.claude/skills/good-prs/report.sh) | ClickHouse, Inc. | [Apache-2.0](clickhouse-good-prs/LICENSE) | Sorts open pull requests by the state of their checks, many at a time | `-` | awk cat chmod cut grep jq ls mkdir mktemp rm sed sleep sort xargs |
| [cline-add-endpoints](cline-add-endpoints/add-endpoints-to-vsix.sh) | [cline/cline](https://github.com/cline/cline/blob/9989d14323e87ca176c90916100e9437751b9129/apps/vscode/scripts/add-endpoints-to-vsix.sh) | Cline Bot Inc. | [Apache-2.0](cline-add-endpoints/LICENSE) | Checks a file of addresses, and packs it into an editor's extension | `-` | basename cp dirname jq mktemp rm sort unzip zip |
| [debezium-list-contributors](debezium-list-contributors/list-contributors.sh) | [debezium/debezium](https://github.com/debezium/debezium/blob/3326069ca4713f2be6b63cc9e541dc917bebbbe5/github-support/list-contributors.sh) | The Debezium Authors | [Apache-2.0](debezium-list-contributors/LICENSE) | Lists who contributed to a release in nineteen repositories, with aliases | `-` | awk cp curl cut grep head jq mkdir rm sed sort tr uniq |
| [gvisor-backfill-releases](gvisor-backfill-releases/backfill-releases.sh) | [gvisor/gvisor](https://github.com/gvisor/gvisor/blob/9706abe38b17d640131a79884dd6324014042106/.buildkite/scripts/fscheckpoint/backfill-releases.sh) | The gVisor Authors | [Apache-2.0](gvisor-backfill-releases/LICENSE) | Unpacks published releases as they arrive, and stamps what a test makes of them | `-` | bzip2 chmod curl date head jq ls mkdir mktemp mv rm stat tail tar uname |
| [ktor-collect-youtrack-issues](ktor-collect-youtrack-issues/collect-youtrack-issues.sh) | [ktorio/ktor](https://github.com/ktorio/ktor/blob/72c7a87bc3655f083890236b37d22f59ff397609/.github/scripts/collect-youtrack-issues.sh) | JetBrains s.r.o. | [Apache-2.0](ktor-collect-youtrack-issues/LICENSE) | Collects the issues that a change closes, and follows their links in an issue tracker | `-` | awk cat curl echo grep jq sed seq tail xargs |
| [omarchy-theme-set-vscode](omarchy-theme-set-vscode/omarchy-theme-set-vscode) | [omacom/omarchy](https://github.com/omacom/omarchy/blob/27fb4ec57222635fa4357d1002cbb1f844511082/bin/omarchy-theme-set-vscode) | David Heinemeier Hansson | [MIT](omarchy-theme-set-vscode/LICENSE) | Writes a color theme as an extension of an editor, and sets it in settings that have comments | `-` | basename cat chmod cksum cp cut dirname grep jq mkdir mktemp mv rm sed |
| [prowler-megaprowler](prowler-megaprowler/megaprowler.sh) | [prowler-cloud/prowler](https://github.com/prowler-cloud/prowler/blob/f15e0fbc29140fedd21736588cf2cc5bec4a4194/contrib/other-contrib/multi-account/megaprowler.sh) | Toni de la Fuente | [Apache-2.0](prowler-megaprowler/LICENSE) | Audits every account of several cloud organizations | `-` | cat chmod cut date dirname grep jq ls mkdir mktemp rm tr |
| [rscode-fetch-extensions](rscode-fetch-extensions/fetch-builtin-extensions) | [rokartur/rscode](https://github.com/rokartur/rscode/blob/edb1012db1568dacd019ace713bf8994a307dcd4/port/tools/build/fetch-builtin-extensions) | The rscode authors | [Apache-2.0](rscode-fetch-extensions/LICENSE) | Fetches an editor's extensions, checks their hashes, unpacks them, and changes their manifests | `-` | cat curl cut dirname grep jq ls mkdir mktemp mv rm sed sha256sum sort tr uname unzip |
| [ruflo-daemon-manager](ruflo-daemon-manager/daemon-manager.sh) | [ruvnet/ruflo](https://github.com/ruvnet/ruflo/blob/497369ce8b090225285708bc6aaa2e2f89926465/.claude/helpers/daemon-manager.sh) | ruvnet | [MIT](ruflo-daemon-manager/LICENSE) | Starts, watches, and stops background programs, and shows their state | `-` | cat chmod date dirname grep jq mkdir nohup ps rm sleep wc |
| [temporal-visibility-rollback](temporal-visibility-rollback/rollback.sh) | [temporalio/temporal](https://github.com/temporalio/temporal/blob/3d5633b060526deb3c357ed5158a7518b1004c45/schema/elasticsearch/visibility/versioned/v1/rollback.sh) | Temporal Technologies Inc. | [MIT](temporal-visibility-rollback/LICENSE) | Copies the documents of one search index into another, and waits until that is done | `-` | curl dirname jq realpath sed tr |
<!-- scripts: end -->
