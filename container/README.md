# Debian with Wonderland's commands

This is a container image to try Wonderland in: Debian 13 with Wonderland's commands
in the places of its own. Each is a static program of its own. Debian's are still
there, as `debian-ls`, `debian-tar`, and so on, so you can compare the two. Nobody has audited
Wonderland, so keep no secrets in the container.

The image is not published. Build it from the root of the repository. The commands are the same
for both processors, arm64 (an Apple silicon Mac, for example) and amd64 (Intel and AMD), and
the image is for the one that your machine has:

```sh
docker build -t wonderland-debian -f container/Dockerfile .
docker run -it --rm wonderland-debian
```

The build compiles every command, as many at once as there are gigabytes of free memory. On a
fast laptop with 8 GB for Docker it took a quarter of an hour, and 4 GB of disk. The image itself
is 1 GB, and 440 MB when it is packed. If you have
[built them](../README.md#all-of-them) for Linux already, with
`sh scripts/install.sh --privileged --original-names FOLDER`, add
`--build-context wonderland=FOLDER`. On a Mac, name the target too: `--target
aarch64-unknown-linux-musl`, or `x86_64-unknown-linux-musl` for Intel.

## What to try

`demos` lists these. Each is one word, takes less than a minute, and needs no network. The
times are measured while you watch, with Debian's program and ours in turns, and they are
shown as they are, also where Debian's is faster. `terminal` measures nothing.

| Demo | What it does |
|---|---|
| `squeeze` | Packs and unpacks the same 10 MB with bzip2, zstd, and xz, and checks that each program reads the other's files. |
| `fetch` | Downloads with curl and wget from a web server in the container, over HTTP/1.1, TLS, and HTTP/2, and takes up a broken download. The server is Debian's nginx, or with `fetch nginx` ours, which is teapot. |
| `steps` | Runs [a script that somebody else wrote](../userland/batteries/fresh-scripts/software-engineering-word-counter) with both sets of commands, and compares what each step reads and writes. |
| `search` | Searches a few thousand files of the image with `rg`, and finds files by name with `fd`, and checks that both programs find the same. |
| `terminal` | Opens tmux with vi, htop, and a shell in its panes, types for a while, and leaves you in the session. `terminal debian` does it with Debian's programs. |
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

- `/usr/bin/ls`, and every other command at the path that Debian has it at, leads to our
  program in `/usr/lib/wonderland/bin`. Most are smaller than 1 MB. You can copy one to another
  Linux machine with the same kind of processor, and use it there.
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
  [`starters.tsv`](starters.tsv) has the result. The rows marked `fixed` start others by
  their full path, so `debian-bzgrep`, for example, runs our `bzip2` and `grep`.
- `man ls` is our manual page, and `man debian-ls` is Debian's.
- `/usr/lib/wonderland/commands.tsv` lists where both programs of each command are.

`/bin/sh` is still Debian's dash, because Wonderland has no command `sh`. Ours is `dash`,
and `debian-dash` is the other one.

## What is left out, and what is different

- `tones` is left out: it plays only on Breenix.
- No systemd runs in the container. There `systemctl` works on unit files alone, as `enable` and `mask`
  do, `service` runs the scripts in `/etc/init.d`, and `journalctl` reads files with `--file` and `-D`.
  `hostnamectl`, `localectl`, and `timedatectl` say that systemd is not there, as Debian's do.
- Some have no original beside them, because Debian 13 has no such program or not for
  this processor. They are the rows marked `none` in [`starters.tsv`](starters.tsv).
- The originals of `crond` and `cronnext` are unpacked in `/usr/lib/debian`, and
  their packages are not installed, because they conflict with others here.
- None of ours is set-user-ID. You are root in the container, so `su`, `sudo`, and `passwd`
  work, but another user cannot become root with them. That user cannot use `crontab`, `at`, or `batch` either.
- `killall /usr/bin/sleep` and `start-stop-daemon --stop --exec /usr/bin/sleep` go by the file that
  a process runs, so ours and Debian's find each `sleep` of ours, and no `debian-sleep`.
- `service NAME stop` can leave a server running that has another user than root, such as lighttpd, and does
  not say so. A plain container does not let root see which file such a process runs, so neither our
  `start-stop-daemon` nor Debian's finds it. With `docker run --cap-add SYS_PTRACE` both do.
- The image has no keys and no `/etc/machine-id`, because everybody would have the same.
  `/usr/share/sendmail/update_tls new` makes those with which Debian's `sendmail` encrypts.
- `ssh-keygen -A; service ssh start` starts our `sshd`. It takes keys and passwords, but root needs
  a key: `ssh localhost` works once a public key of yours is in `~/.ssh/authorized_keys`. It follows
  Debian's rules for PAM in `/etc/pam.d`, as `su`, `sudo`, `login`, `passwd`, `cron`, and `atd` do.
- Our `bash` does not collect the processes that it inherits as the first process of a
  container, and they stay as zombies. Without a command, the image starts Debian's `sh`
  first, which collects them. With one, as in `docker run wonderland-debian bash SCRIPT`,
  add `--init`.
- Our `passwd`, `su`, `sshd`, and the others run `/usr/libexec/yescrypt-hash` for the passwords
  that Debian calls yescrypt. It is no part of Wonderland, but
  [a port of the original](https://github.com/ryanbreen/yescrypt-hash).

Some commands need more rights than a plain `docker run` gives, ours and Debian's alike.
These did when we tried: `mount`, `umount`, `losetup`, `unshare`, `nsenter`, `chattr`,
`chrt`, `renice` to a higher priority, `dmesg`, `accton`, `nft`, `openvt`, `sysctl` and `hostname` when they set something, and `ip` when it changes something.
`fdisk` and the `mkfs` commands work on image files, and need a device only for a disk. For
the rest, start the container with `docker run -it --rm --privileged`, which lets it
change your machine too. `debian-clockdiff` does not start at all without the right
`CAP_SYS_NICE`.

## How it is built

The [Dockerfile](Dockerfile) installs the packages with the originals from
snapshot.debian.org, as they were on December 30, 2026, on a base image that is named by its
digest. [`scripts/install.sh`](../scripts/install.sh) builds ours, and
[`install.py`](install.py) puts them in their places. It takes the
commands from the tables of [the README](../README.md#every-command). The finished image asks
Debian's usual servers, so `apt update` and `apt upgrade` work as always.

[`scripts/container.py`](../scripts/container.py) does the rest from the repository:

- `python3 scripts/container.py check` says which commands the image does not have a place for.
  `scripts/check.py` runs it, so a new command comes with its place here.
- `python3 scripts/container.py names NAME` gives it one: it tries Debian's program in a container,
  and writes the row of `starters.tsv`. Without a NAME it tries all of them again, for a new version
  of Debian.
- `python3 scripts/container.py trial FOLDER` builds the image from the folder of `install.sh`, and
  runs every demo once.

## Licenses and sources

Wonderland is under the MIT license or the Apache License 2.0, and both are in
`/usr/share/doc/wonderland`. Beside them, `NOTICE` lists the data of others that it contains, and
`NOTICE-LIBRARIES` has the licenses of musl and of Rust's library, which are in every program. Debian's packages have licenses of their own, many of them the
GPL, which are in `/usr/share/doc/PACKAGE/copyright`, and under `/usr/lib/debian` for the two that
are only unpacked. Nothing in them was changed. `yescrypt-hash` has its own, in
`/usr/share/doc/yescrypt-hash/LICENSE`.
`/usr/lib/wonderland/packages` lists the exact version of each. Their sources are at
`https://snapshot.debian.org/package/SOURCE/VERSION/`, where Debian keeps every version, and
`apt-get source PACKAGE` fetches the current one after you add `deb-src` to the `Types:` in
`/etc/apt/sources.list.d/debian.sources`.
