# Programs and sessions at random

These scripts make things that people type, by chance and from a seed, run them with Debian's
commands and with ours, and show what differs. Each difference is made shorter as long as it
stays, and is put into a group with the others of its kind.

There are two generators with one command, `run.py`:

- **Programs** (`programs.py`): pipelines of two to seven commands, small scripts for sh and bash, and
  programs for awk, sed, and jq. They run in a folder of their own, as an account without rights.
- **Sessions** (`sessions.py`): what an administrator types on a server, 5 to 40 steps as root, in two
  systems that are alike. After each step the output, the messages, the status, the processes, and
  every file with its owner, rights, times, access control list, and attributes are compared.

They run for minutes or hours, so they are no part of `scripts/check.py`.

## Running them

```sh
python3 run.py KIND SEED COUNT [--show N] [--jobs N] [--out FILE]
```

The same KIND and SEED give the same programs each time. Take a number of your own, such as the
week, to get others. `--show` says how many differences each worker makes shorter, which takes
most of the time.

| KIND | What it makes |
|---|---|
| `pipe`, `script`, `awk`, `sed`, `jq` | programs of one kind, and `programs` takes all of them |
| `accounts` | useradd, usermod, passwd, chage, gpasswd, adduser, vipw, pwck, su, and their kind |
| `sudo` | rules for sudo, and commands run through it |
| `files` | owners, rights, access control lists, attributes, links, and copies |
| `packs` | tar, cpio, zip, rsync, and cp on whole folders |
| `etc` | settings that are edited, patched, and checked, and tables of crontab |
| `rotate` | logrotate, with logs that grow between the runs |
| `net` | ip, nft, ifconfig, and their kind, in a network of the session's own |
| `proc` | signals, priorities, syslogd, and services |
| `cron` | cron and at, with a wait until the minute is over |
| `disks` | tables of partitions, file systems, loop devices, mount, and swap, on files |

To see one of them, or to make it shorter by hand:

```sh
python3 run.py KIND SEED --only NUMBER [--short] [-v]
python3 run.py KIND --try FILE [--folder SEED] [-v]
```

A number of a program is that of its worker and its own, such as `2/117`. In a FILE of a session, a line
`%%` stands between two steps.

`--self` runs Debian's commands in both places. What differs then is noise of the generator.

## What they need

Everything happens on Linux as root, without a route to another network. A program or a session has a
limit of time, of memory, and of processes. Even so, take a virtual machine or a container that
nobody misses, and never a system that you use.

**Programs** take a container of Debian with the right to mount, and a folder with our commands for Linux:

```sh
sh scripts/install.sh --original-names OURS
ln -s psh OURS/sh
docker run --rm --network none --cap-add SYS_ADMIN --cap-add NET_ADMIN --tmpfs /t:size=1500m \
    -v OURS:/ours:ro -v "$PWD/scripts/random:/r:ro" IMAGE python3 /r/run.py programs 1 5000
```

**Sessions** take a virtual machine with Python and a file system that keeps access control lists, such
as ext4. `disks` mounts what it made and uses loop devices of the kernel, so never run it in a container. The two
systems are two stages of [the container](../../container/README.md), written to files:

```sh
docker build -t originals --target originals -f container/Dockerfile .
docker build -t ours -f container/Dockerfile .
for i in originals ours; do docker create --name $i $i true; docker export -o $i.tar $i; docker rm $i; done
```

In the virtual machine, `sh roots.sh originals.tar ours.tar /roots` makes the two systems with the same accounts,
and `/t` is the folder for the sessions. ROOTS and ROOM name other places for both.

## What they say

The first line has the counts, and then each group has its number, its shortest member, and both answers. The
letters are, in the order of their weight:

| Letter | What differs |
|---|---|
| `H` | ours waits, and Debian's ends |
| `P` | ours ends by a fault of its own |
| `T` | the files |
| `K` | the processes, the network, or what the kernel and Debian's commands find in an image |
| `X` | the status |
| `O` | the output |
| `E` | the messages |

What is another thing in each run, such as a time of now, the salt of a password, or the number of a process, is the
same word for both. Each difference has to come again, and a step that Debian's commands do with two results is left
out. After a difference that stays in the files, the session goes on without that step.

Some things our commands do otherwise on purpose, and their pages say so. `PURPOSE` in `programs.py` and in
`sessions_text.py` lists them with a reason, and the first line counts them. When you add one, name the page.

To add what people type, add lines to the templates in `programs_text.py` and `sessions_text.py`. In a template,
`‹a¦b¦c›` is one of the three, `‹2-9›` is a number, and `‹name›` is another template. The number before a line says how
often it is taken.
