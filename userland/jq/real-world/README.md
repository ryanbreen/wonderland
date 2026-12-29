# Real-world scripts with jq

Ten scripts that other people wrote and use, each unchanged, with its license beside it. Each one calls jq and at
least six other commands: to load a search server, to sort pull requests, to pack an extension again, to stop what
runs in the background. They run on whole machines, shells included: Debian 13 with its own commands, the same Debian
with only ours, and a Breenix.

    python3 userland/batteries/real-world/run.py whole --breenix SSH_CONFIG:HOST jq/real-world

They are ten of thirty, from thirty projects, that were chosen by their work before anybody looked at what ours could do with
them, and that ran for the first time on December 28, 2026, at `865f641e`. Of the thirty, 28 gave the same result on Debian and
26 on Breenix, and none took longer than with Debian's programs. No difference was a fault of a command or a shell:

- `cline-add-endpoints` packs a folder with `zip -r`. The original takes the names in the order in which the file
  system lists them, and ours sorts them. `masks.tsv` now leaves the archive's bytes out, and what `unzip -t` finds in it
  is compared.
- `prowler-megaprowler` prints `jq --version`, and ours has a name of its own there. A script that takes the
  version from it with `sed 's/jq-//'` would not get a number.
- Two scripts, which are not kept, show the order of `find` and of `grep -r`. That is the file system's, on any machine.

`results.tsv` has the first run, which stays, and the last one since. In the first run, `ruflo-daemon-manager` did not find nohup
in the box with ours. That was the runner's fault: its list of the commands that a script calls came from those
that had ended, and nohup had been killed.

The servers' answers are ours, not recordings: `fixture/` holds them, in the shape that each service documents, and
[`proxy.py`](../../batteries/real-world/proxy.py) sends them. A program that no Debian has, such as a cloud's client, is
a short stand-in in `input/`. `golden` is all that Debian's programs did: output, files, and requests, after the masks.
[The shared README](../../batteries/real-world/README.md) says the rest.

<!-- scripts: written by run.py readme -->
<!-- /scripts -->
