# Debian with Wonderland's commands

This is a container image to try Wonderland in: Debian 13.8 with 604 of Wonderland's
commands in the places of its own. Debian's are still there, as `debian-ls`,
`debian-tar`, and so on, so you can compare the two. Nobody has audited Wonderland, so keep
no secrets in the container.

The image is not published. Build it from the root of the repository, for the processor
of your machine:

```sh
docker build -t wonderland-debian -f container/Dockerfile .
docker run -it --rm wonderland-debian
```

The build compiles every command, which takes a while and a lot of memory. If you have a
[static `bu`](../README.md#a-static-linux-binary) already, and the commands of
[`own-files`](own-files) as static programs of their own, put them in one folder with nothing
else, and add `--build-context wonderland=FOLDER`.

## What to try

`demos` lists these. Each is one word, takes less than a minute, and needs no network. The
times are measured while you watch, with Debian's program and ours in turns, and they are
shown as they are, also where Debian's is faster.

| Demo | What it does |
|---|---|
| `squeeze` | Packs and unpacks the same 10 MB with bzip2, zstd, and xz, and checks that each program reads the other's files. |
| `fetch` | Downloads with curl and wget from a web server in the container, over HTTP/1.1, TLS, and HTTP/2, and takes up a broken download. The server is Debian's nginx, or with `fetch nginx` ours, which is teapot. |
| `steps` | Runs [a script that somebody else wrote](../userland/batteries/fresh-scripts/software-engineering-word-counter) with both sets of commands, and compares what each step reads and writes. |
| `hosts` | Gathers the logs of four servers over ssh, and makes a report of them with tar, scp, awk, sort, and curl. Two of the servers have Debian's sshd, and two have ours. |

`hosts` runs its four servers in the one container. To give each a container of its own:

```sh
docker compose -f container/demos/compose.yaml run --rm desk
docker compose -f container/demos/compose.yaml down --volumes
```

The ratios of the two should be close. In the one container, a relay stands before each server
and asks for TCP segments as short as those of Ethernet. Over loopback without it, Debian's
`ssh` waits for 40 ms in each login at our `sshd`, and between two containers it does not.

The keys for ssh are made when it starts, and the private ones never leave the container
that made them.

## Where everything is

- `/usr/bin/ls`, and every other command at the path that Debian has it at, leads to
  `/usr/lib/wonderland/bu`, the one static program that holds them all. Only `bash` and
  the servers in [`own-files`](own-files) have static programs of their own, in
  `/usr/lib/wonderland/bin`.
- `nginx` and `certbot` run `teapot` and `waxseal`, our programs that are compatible with them.
  Both names work, for the manual pages too, and Debian's are `debian-nginx` and
  `debian-certbot`. Start the server as `nginx` or with `service nginx start`:
  `service nginx reload` and `stop` do nothing to one that was started as `teapot`, and do not
  say so.
- `/usr/lib/debian/bin` has Debian's programs under their own names. `dpkg-divert` moved
  them, so `apt` puts new versions there, and ours stay in place. To run a whole script with
  Debian's: `PATH=/usr/lib/debian/bin:$PATH debian-bash script.sh`
- `debian-NAME` is a link, or a line of shell where a link is not enough: some programs go
  by the name that they are started with, and some start others, as `tar` starts `gzip`.
  [`names.py`](names.py) found out which by running each of them, and
  [`starters.tsv`](starters.tsv) has the result. The 20 rows marked `fixed` start others by
  their full path, so `debian-bzgrep`, for example, runs our `bzip2` and `grep`.
- `man ls` is our manual page, and `man debian-ls` is Debian's.
- `/usr/lib/wonderland/commands.tsv` lists where both programs of each command are.

`/bin/sh` is still Debian's dash, because Wonderland has no command `sh`.

## What is left out, and what is different

- `tones` is left out: it plays only on Breenix.
- These have no original beside them, because Debian 13 has no such program or not for
  this processor: `addpart`, `bsh`, `delpart`, `faillog`, `getino`, `groupmems`, `hugetop`,
  `i386`, `irqtop`, `klogd`, `last`, `lastb`, `lastlog`, `logoutd`, `lsclocks`, `mesg`,
  `psh`, `resizecons`, `setpgid`, `uname26`, `utmpdump`, `write`, and `x86_64`. On x86-64,
  `i386`, `resizecons`, and `x86_64` have one.
- The originals of `crond`, `cronnext`, and `ping6` are unpacked in `/usr/lib/debian`, and
  their packages are not installed, because they conflict with others here.
- None of ours is set-user-ID. You are root in the container, so `su`, `sudo`, and `passwd`
  work, but another user cannot become root with them. That user cannot use `crontab` either.
- `start-stop-daemon --exec PROGRAM` goes by the file that a process runs, and that is `bu`
  for all commands without a program of their own. For one of those, such as `sleep`,
  `--start` says that it is already running when any other one runs, and **`--stop` ends all of
  them**. Use `--pidfile` or `--name` for them. The service scripts are not affected, because
  the servers have their own programs.
- Our `sshd` has no logins for root, no logins with a password, no PAM, and no X11 forwarding.
  In this container you are root, so `ssh localhost` needs an account and a key first. It
  warns about lines in `sshd_config` that ask for one of these, such as `PermitRootLogin yes`.
  `debian-sshd` has them.
- `service ssh start` ends without a word and without a server, because Debian's script looks
  for the name OpenSSH in what `sshd -?` prints. This starts ours:
  `ssh-keygen -A; mkdir -p /run/sshd; /usr/sbin/sshd`
- Our `bash` does not collect the processes that it inherits as the first process of a
  container, and they stay as zombies. Without a command, the image starts Debian's `sh`
  first, which collects them. With one, as in `docker run wonderland-debian bash SCRIPT`,
  add `--init`.
- The programs are static, so they cannot check the yescrypt passwords that Debian's `passwd`
  makes. Our `passwd` makes SHA-512 ones, which both can check.

Some commands need more rights than a plain `docker run` gives, ours and Debian's alike.
These did when we tried: `mount`, `umount`, `losetup`, `unshare`, `nsenter`, `chattr`,
`chrt`, `renice` to a higher priority, `dmesg`, `accton`, `openvt`, `sysctl` and `hostname` when they set something, and `ip` when it changes something.
`fdisk` and the `mkfs` commands work on image files, and need a device only for a disk. For
the rest, start the container with `docker run -it --rm --privileged`, which lets it
change your machine too. `debian-clockdiff` does not start at all without the right
`CAP_SYS_NICE`.

## How it is built

The [Dockerfile](Dockerfile) installs the packages with the originals from
snapshot.debian.org, as they were on December 26, 2026, on a base image that is named by its
digest. Then [`install.py`](install.py) puts ours in their places. It takes the
commands from the tables of [the README](../README.md#every-command). The finished image asks
Debian's usual servers, so `apt update` and `apt upgrade` work as always.

It differs from the static build in the README in one point: `bu` itself is built with
`opt-level=3`. In one program, the commands lose the levels that their own packages have,
and `grep` and `wc` were 2.7 to 9 times as slow as the separate programs. Built like this,
they are within 5 percent, and `sort` and `gzip` within 6. Starting a command takes up to
0.12 ms more than the separate program does.

To test the originals again after a new version of Debian, build the stage `originals`, and run
`names.py` in a container of it, as root, with `README.md` and `userland/man/pages` copied
to `/build/README.md` and `/build/man`. It runs programs that change the system, so give the
container nothing that matters.

## Licenses and sources

Wonderland is under the MIT license or the Apache License 2.0, and both are in
`/usr/share/doc/wonderland`. Debian's packages have licenses of their own, many of them the
GPL, which are in `/usr/share/doc/PACKAGE/copyright`, and under `/usr/lib/debian` for the two that
are only unpacked. Nothing in them was changed.
`/usr/lib/wonderland/packages` lists the exact version of each. Their sources are at
`https://snapshot.debian.org/package/SOURCE/VERSION/`, where Debian keeps every version, and
`apt-get source PACKAGE` fetches the current one after you add `deb-src` to the `Types:` in
`/etc/apt/sources.list.d/debian.sources`.
