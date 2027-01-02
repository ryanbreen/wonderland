# Replay a userland suite on a host

`breplay [--nice VALUE] [--installed] BINARY SUITE NEW_WORK_ROOT [ALIAS ...]` runs the cases in
`SUITE/manifest.json` as the invoking account.
`breplay [--nice VALUE] --all BINARIES SUITES NEW_WORK_ROOT` does that for
[every suite](#every-suite). Use an unprivileged account
except for chroot on Linux and FreeBSD, and for `--root`, as described below. It requires
a trusted, prebuilt command for the host and a trusted suite. It does no
installation or guest setup. On macOS, the guard checks the suite program's
Cargo tree and refuses a dependency on libbreenix. It has Cargo build the
program if it is older than its source, and refuses a file that is not Cargo's artifact,
before it makes the private copy. Keep the checkout and Python 3 available. Use the original debug or
release path so the guard can select the matching profile and target.
On macOS, Linux, and FreeBSD the runner builds from Wonderland's
packages alone; the case runner it shares with btest is
`userland/crates/bu-harness`. btest runs the same suites on Breenix. It needs
that system's own accounts and processes, so it is in the Breenix repository,
under `userspace/commands/btest`. Only edges gated to Breenix targets reach a
Breenix package.

`--nice VALUE` raises the runner to that nice value, counted from 0. nice(1) adds to the
caller's own value instead. A runner that already has a higher value keeps it.

From the repository root, with a compatible build of clear:

```sh
cargo build --locked --release --manifest-path tools/breplay/Cargo.toml
cargo build --locked --release --manifest-path userland/Cargo.toml -p clear
tools/breplay/target/release/breplay userland/target/release/clear userland/clear/suite ./clear-work
```

On Linux, build both as [static programs](../../README.md#one-command).

Choose a fresh leaf in a trusted directory on an executable filesystem.
Some cases fail if its path is long or has a space, or inside a Git repository, so use one
below `/tmp`. The suite of man refuses one with a folder named `man` in its path, because man
takes the name after it for the language of a page.
The runner creates it with mode 0700, stages a read-only copy under the
manifest's binary name, and hard-links optional aliases in the same private
bin directory. This directory is the default PATH. Each case has its own
working directory and HOME. TMPDIR points there too, except in the `env`
suite, which inspects the captured environment, and tar's `volume` case,
which records the default temporary directory in a PAX header.
Manifest values override defaults.
The runner removes scratch after comparison and removes the root on return.
It refuses an existing root, including a symlink.

## Every suite

`--all` looks for `SUITES/PROGRAM/suite/manifest.json`, and replays each suite whose program
is in the directory BINARIES, one after another, each in a run of breplay of its own. It
prints a line for each suite, then the totals, the reasons of the unsupported cases, and
the programs that BINARIES lacks. Each failed case follows with its difference, and each
suite that could not run with what breplay said. If breplay cannot look for a suite or a
program, such as in a directory it may not search, it runs nothing and exits 2. For all the
commands, install them in a new folder and replay that. The suites run the very files in it, and
the guard above does not look at them. `--installed` says the same of one program of such a folder.

```sh
sh scripts/install.sh --privileged --object-tools --system-names --tests userland/target/programs
tools/breplay/target/release/breplay --all userland/target/programs userland /tmp/work
```

Then compare what each program says to `--version` with its `Cargo.toml`. A program that is not
there is an error, so give the two that `install.sh` leaves out as well:

```sh
cargo build --locked --release --manifest-path userland/Cargo.toml -p battery -p fixtured
python3 tools/breplay/versions.py userland/target/programs userland/target/release/{battery,fixtured}
```

Exit 0 means that some suite ran and that nothing failed. Unsupported cases do not change
it, unlike in a run of one suite: read their count. On Linux, the five suites that
[need other container options](#linux) fail or report unsupported cases in a run without them.

The suite of renice comes last. On a FreeBSD account with no other processes, its `user` case
raises the nice value of the account's processes, breplay and the login shell among them, by
4. Log in again before it reaches 18, or snice's `change` case fails.

## Root on FreeBSD

`breplay --root --all BINARIES SUITES NEW_WORK_ROOT` runs, as root, the cases whose reason is
`privileged`, and no others. `breplay --root BINARY SUITE NEW_WORK_ROOT` does that for one suite. The
cases change accounts, mounts, the host name, and the processes of others, so this is only for a
FreeBSD machine that is thrown away afterward, and the runner refuses it on any other system.

The machine needs the groups `adm` and `users`, and `/etc/hosts` has to know its host name. Process
accounting has to be as on a new machine: off, with no `/var/account/acct`. The runner
puts `/bin` and `/usr/bin` behind the staged programs in `PATH`, mounts a memory disk for the
cases of umount, sets and restores the host name, and gives a program its set-user-ID bit or an
ordinary account where a case asks for one, as btest does in the guest. renice's cases, which signal
no process but touch those of a whole account, stay out.

## Helpers

For suites that launch external `echo`, build the userland `echo` beside the
command with the same target and profile. For example, build `-p find -p echo`
and pass the path to `find` as usual. The runner copies the sibling executable
into the private PATH and applies the same native safety checks to both files.
It also stages `echo` for `xargs`, whose default command is implicit. An alias
cannot replace the helper. The other sibling binaries use the same staging
and verification steps. On macOS the guard builds a helper that is missing or older than
its source. Elsewhere build them alongside the command: a run that lacks some names them
all before it starts.

| Suites | Additional sibling binaries |
|---|---|
| env | nice and nohup for SIGPIPE inheritance |
| nice, setsid | echo, true, false, or tty as named in the arguments |
| choom | cat, which reads the adjustment back |
| setarch | echo, cat, or true as named in the arguments |
| inetd | cat for `dispatch` |
| wget | echo for `site-askpass` |
| chrt, find, nohup, pipesz, prlimit, setpgid | echo, as named in the arguments |
| enosys | echo, false, or uname as named in the arguments |
| unshare | echo, for the case that changes nothing |
| strace | on Linux, calls, which makes the system calls that its arguments name. It is an example of bu-sys: build it with `-p bu-sys --example calls` |
| timeout, taskset, flock, xargs | echo, true, or false as named in the arguments, and echo and sleep for flock's `wait` |
| time | true, false, or sleep as named in the arguments |
| fd | echo, false, or printf as named in the arguments |
| rg | cat for `pre` |
| socat | cat for the cases that run it, and sleep for `system-stop` and `system-second` |
| chroot | id, pwd, or touch as named in the arguments, and psh for `shell` |
| stdbuf | echo or printenv as named in the arguments |
| ssh-agent | ssh-add for `keys` |
| gpg-agent | gpg-connect-agent and ssh-add, for the cases that run a script |
| gpg-connect-agent | gpg-agent, for the cases with a server in a pipe |
| scp | cp |
| rsync | cat and dd, for the script that stands for a daemon |
| make | ar, cat, sed, and what else the recipes run |
| install | cat for `strip` and false for `strip-fails`, in place of strip |
| man | head for `pager`, and less for the cases that start with `less` |
| ed | cat for shell |
| sed | stat for mode and permissions |
| tar | cat for command, child-ignore, and child-reset, ln for check-link, gzip for filter, and lzop for lzop |
| vi, ex | tr |
| bash, psh | cat, env, kill, and sleep, and more for the cases of psh that start with `more` |
| dash | cat, env, kill, and sleep, and the small tools that scripts use, such as grep, ls, sed, and sort |
| watch | echo, touch, or cat |
| kill, renice | cat |
| split | cat for the two filters that invoke it |
| diff3, sdiff | diff, echo, false, and true, for the cases that start with `program` |
| unshar | chmod, gzip, md5sum, mkdir, sed, touch, uudecode, and wc, for the archives |
| zcmp, bzcmp, lzcmp, xzcmp | cmp |
| zdiff, bzdiff, lzdiff, xzdiff | diff |
| zgrep, zegrep, zfgrep, the bz, lz, and xz commands of the same kinds, and zstdgrep | grep |
| zless | less and gzip |
| xzless, lzless | less and xz |
| zstdless | less and zstd |
| zmore, xzmore, lzmore | more or grep, as selected by PAGER |

The runner decides by the names of the program and the case which helpers a case gets, and
whether it may use the shell or read a system file. Those lists are `helpers`, `shell`, and
`unsupported` in `src/main.rs`, and `src/selectors.rs`. They are in the runner, so a suite
cannot give its own cases more access. A new or renamed case that needs a helper or the
shell needs a line there.

The split filters and the zless, zstdless, xzless, and lzless preprocessors use the shell. The which suite
looks up executable metadata without launching the named programs. It
uses the command's default search path unless the fixture supplies PATH.

Process selectors use btest's two named workers.
Each has a private executable, an acknowledgement pipe, and an exit pipe.
The host supplies its own account and root ancestor for guest-specific
fields. Commands that can change a worker require a reviewed argument
sequence. On Linux, commands that inspect protected proc records or send signals inherit
the same Landlock domain as their workers from a dedicated case thread.

A case can signal only its own processes. On macOS its sandbox refuses every other
target. The workers run outside that sandbox, so for them the command joins their process
group, which holds nothing else. On Linux the Landlock domain holds the signals from ABI 6
on, and the container's PID namespace keeps older kernels to the container. FreeBSD has no
such limit for an ordinary account: there the suites run in a guest that does nothing else.
A file is not a private target, because another process can have it open, as a virtual
machine does with the folders that it shares. So the case of `fuser -k` also asks with `-w`
for the one worker that can write to the file. `fuser`'s cases that name every user of
a file need a work folder that no virtual machine shares.

fuser's `closed-stdout` and lsof's `bound` look for the process that holds a UDP
port on loopback. On macOS that is the runner. On Linux a command cannot read the
descriptors of the runner, which is outside its Landlock domain, so a worker inside
the domain holds a copy of the socket.

A fixture file with `"parts"`, a list of `{"at": OFFSET, "hex": BYTES}`, has those
bytes over its repeated contents, so a disk image lists only what is not zero.
A fixture file with `"owner_ids": true` has `{uid}` and `{gid}` in its `text`
replaced by the IDs of the file's owner, the account that runs the case. bu-case
makes the replacement, so breplay, btest, and bcapture all do it.

The `kill` and `renice` fixtures substitute the PID of a sandboxed `cat` reading from
a private pipe. After the command exits, the runner requires the specified
signal or a live child that exits successfully on EOF. On macOS and FreeBSD the nested
`flock` command uses the staged binary in place of `/proc/self/exe`.

Cases that launch a shell can read `/bin/sh`. For commands that search PATH
for `sh`, a private link points there. Shell access alone does not grant the
recorder's PTY permissions. On Linux, job-control scripts re-execute a copy
of breplay on the private executable volume. After fork, `df` can read
its own mount table, and the descriptor cases of `ls` can list their own
`/proc/self/fd`. The `find` case `proc-status` and tar's `x-unsupported`
can list directories under `/proc`. Only the latter can read `/proc/version`.
The `lscpu` suite can read `/proc/cpuinfo`, because lscpu reads the system
before it checks its columns, as the reference does. The suites declare these cases unsupported on macOS and FreeBSD, which have
no `/proc` here.

Linux grants read and execute access to the staged helper for those cases.
The `id`, `groups`, `whoami`, and `logname` suites can read the pinned image's
`/etc/passwd` and `/etc/group`. The rules grant neither directory access nor
write access. Every suite can read `/etc/nsswitch.conf`, which names the sources of accounts. The `namei`, `lastcomm`, `sa`, `getfacl`, and `setfacl` suites read
the same two files to name users and groups. So does the `owners` case of `find`, which
macOS also allows, to look up the owner and the group of a file. The `pwck` suite can read
`/etc/group`, and the `grpck` suite `/etc/passwd`, on both. The `mke2fs`,
`mkfs-ext2`, `mkfs-ext3`, and `mkfs-ext4` suites can read `/etc/mke2fs.conf`, which has
the settings of each type, where there is one. The `sendmail` suite can read
`/etc/mail/sendmail.cf`, `/etc/mail/local-host-names`, the aliases, and `/etc/hosts`,
where the system has them, because sendmail sends nothing with a configuration that it
cannot read.

On Linux the `choom` suite can read and write `/proc/self/oom_score_adj`,
which its `run` cases read back through `cat`, and the `pipesz` suite can
read `/proc/sys/fs/pipe-max-size`, its default size. The `nameif`,
`iptunnel`, and `ipmaddr` suites can read `/proc`, read-only, for the interface list
in `/proc/net/dev` and the multicast tables beside it; `/proc/net` is a link
through `/proc/self`, so the grant names `/proc`. The `losetup` suite can list
`/sys/block`.

On Linux the suites of the commands that report on processes and the
system (ps, top, pgrep, pkill, pidwait, killall, pidof, pstree, pmap, pwdx,
fuser, skill, snice, free, uptime, vmstat, w, slabtop, iostat, pidstat, mpstat,
sar, sadc, sa1, lsns, getino, strace, and ss)
can read
`/proc`, as well as `/etc/passwd` and `/etc/group`. They cannot write
them. Other suites get only the narrower grants above. In the pinned
container, the PID namespace limits the process table to the replay's
own processes.
The detached `logname` case needs no guest account. For `renice`, the runner
reads the inherited priority and translates the zero-based captures to the
private child PID and host priority range. At nice 15, `change` requests
absolute priority 19, and `relative` adds 2 to reach 17. The `group` case
names group 0, which setpriority(2) reads as the caller's own group. Its
`user` case names user 0, the caller's own account, and so also changes the
account's other processes in the same PID namespace. On Linux it runs only
when the container starts the runner itself. On FreeBSD it runs only when
ps(1) lists no process of the account except the runner and its ancestors.
It stays unsupported on macOS and on a shared account. The old priority in
its output is the account's lowest nice value, from getpriority(2).

The `snice` case `change` sets a worker to nice 18, and an ordinary account can only
raise a nice value. It fails when the runner starts at 18 or above.

chroot's `shell` case runs `$SHELL`, which the runner sets to the staged psh. The
golden holds the prompts of psh, which is `/bin/sh` on the guest.

The `script` suite sets `SHELL=/bin/sh` for cases that record a command. In a few,
SHELL names a missing file, so that the recorder looks for its name in the private PATH.
Those cases need a second PTY inside the supervisor's sandbox. Linux uses
the pinned container's private devpts mount. The macOS profile permits
the PTY allocator and the slaves that the sandboxed process allocated. It
refuses other terminals, so suites can run in parallel. Run only trusted
suites.

A `mesg` case changes the mode of its own terminal. The macOS profile permits
that for the slave opened for the case, by name. It refuses a mode change on
other terminals, including the one that started the runner.

The `resize` suite uses the same `SHELL=/bin/sh` value to select output
syntax. It keeps the ordinary sandbox profile without shell access.

## Host variants

Host replay accepts an optional `SUITE/hosts.tsv`. Each row has three
tab-separated fields. Case IDs refer to the shared manifest.

| Case ID | Field | Value | Meaning |
|---|---|---|---|
| `list` | `stdout` | `macos` | On macOS, require `SUITE/hosts/macos/list.out` for stdout. |
| `bare` | `stderr` | `macos` | On macOS, require `SUITE/hosts/macos/bare.err` for stderr. |
| `parenb` | `stty` | `macos` | Require the native PTY record, stderr, and exit status under `SUITE/hosts/macos/golden/`. |
| `restore` | `macos-stty-save` | saved modes | Replace the final colon-separated hex operand with the macOS save word. |
| `bytes` | `create` | `2` | The command must create the filename at zero-based manifest argv index 2. |
| `encoded-name` | `create` | `tree` | The input supplies the single output name listed in the manifest tree. |
| `full-extract` | `create` | `tree-bytes` | Probe the single non-UTF-8 output name among several tree entries. |
| `relative` | `nice` | `inherited` | Add the inherited niceness to the zero-baseline capture and apply the host ceiling. |
| `effective` | `account` | `inherited` | Replace the guest account in the capture with what the host's `id -un` (`whoami`) or `id -Gn` (`groups`) prints. |
| `named` | `members` | `macos` | On macOS, require the groups that the host's `id -Gn root` prints. Each folder that a Mac shares can add one. |
| `version` | `run` | `unprivileged` | Run this case of a `BTEST_ROOT` suite as the invoking account. It ends before any privileged call. |
| `invalid` | `run` | `inherited-name` | The same, for a case whose `BTEST_HOST_INITIAL` names the guest. The host keeps its own name in place of that one. |
| `addresses` | `query` | `inherited` | For `hostname`, require what the host's own tools print instead of the guest golden. |
| `set` | `unsupported` | `privileged` | The case needs root on macOS, Linux, and FreeBSD. |
| `x-refused` | `macos-unsupported` | `host lacks the facility` | Only macOS lacks it. `linux-unsupported` and `freebsd-unsupported` work the same way. |
| `add-gre` | `linux-interface` | `gre0` | The case asks the Linux kernel for a tunnel of this kind, which it has only with this interface in `/proc/net/dev`. Without it the host lacks the facility. |
| `linux32` | `golden` | `x86_64` | On x86-64, require the capture under `SUITE/hosts/x86_64/golden/` in place of the shared one, with its exit status and its output tree. |
| `debian-file` | `golden` | `freebsd` | The same on FreeBSD, where the command ends in another way. |
| `limits` | `golden` | `breenix` | Only Breenix's test runner reads it, which then takes `SUITE/hosts/breenix/golden/`: there a program's start makes calls of its own. |
| `max` | `breenix-unsupported` | `deadline-scheduling` | Only Breenix's test runner reads it: Breenix lacks this on purpose. The runner counts the case apart, and it refuses a word that it does not know. |
| `native` | `refused-name` | `macos` | The file system on macOS refuses a name this case needs. |

A row for one host counts before an `unsupported` row for all of them. So a case that needs root
on every host, and that FreeBSD cannot run for root either, has both.

An unsupported case takes one of the five reasons listed below. The test
`core_suites_declare_their_reasons` fails when a core case cannot run on
the host under test and its suite gives no reason. Outside the core, the
runner still infers a reason from the fixture. A `refused-name` row
does not skip the case: the runner tries the name each time and runs the
case if the file system accepts it. A refusal without a row fails.
`run` is for commands that print a version or reject their arguments.
On FreeBSD, chroot(2) reports a missing directory before it checks for
root, so chroot's `missing` case runs there. macOS and Linux check first.
It is refused when the manifest expects the case to set the host name.
The runner reads uname(2) before and after each `run` case, and the case
fails if the host name changed. It reads the name and does not set it.

A `query` row compares with hostname(1) on the host, run with the same
arguments. On macOS and FreeBSD `-I` is checked against ifconfig(8), because
hostname(1) lacks it there. On macOS `-f` is checked against dscacheutil(1).
On FreeBSD `-f` and `-d` are checked against getent(1), because hostname(1)
there prints and trims the node name.
Apple's `-f` prints the node name, and Debian's prints the resolver's name.
The macOS profile lets this suite read `/etc/hosts` and reach the system
resolver. On Linux it can read `/etc/hosts`.
getent's `loopback` case and traceroute's `names` read `/etc/hosts` on both
hosts, because the address or the name is looked up there. tcpdump's `names` and `ports`
cases read `/etc/hosts` and `/etc/services` for the same reason. nc's `listen` case may bind and
accept on its loopback port under the macOS profile; the client that drives
it waits for nc's `Listening on` line before it connects. The cases of ping,
ping6, and traceroute send to this host's own addresses, and the macOS profile
lets them reach loopback alone.

`{uname:s}` and the fields `n`, `r`, `v`, and `m` in an expected stdout are
filled in from the host's uname(1). btest fills them from uname(2).

The `nice` variant reads the launcher's priority with getpriority(2) before
the command runs. At niceness 15, the captured increments 4, 2, and 10
require 19, 17, and 19 on Linux or 19, 17, and 20 on macOS, each with
a trailing newline. The ceilings come from the hosts' getpriority(2) manuals.

Use `stdout` for host data such as signal lists from `kill -l`, system
information from `uname`, and filesystem types from `stat -f` and `df`.
The OS field accepts `linux`, `macos`, or `freebsd`. A `stdout` row also accepts
`x86_64`, for the records of utmp(5), whose widths depend on the architecture and not
on the system. The shared goldens
remain required. A stdout declaration keeps stderr, status, and output
trees shared. When the case sets `stdout_prefix_bytes`, the runner reads as
many bytes as the host's file holds, so that file must reach as far into the
output as the shared golden does. A `stderr` row shares everything but stderr. Use it where
Breenix keeps its own words and the hosts follow the reference tool.
`{pipe:N}` in a host's file stands for a pipe that a command passes to its child by
name. It matches `/dev/fd/N`. FreeBSD has no such name above 2 unless fdescfs(4) is
mounted, and there it matches the whole path of the named pipe that takes its place
in the case directory.
For scripted stty cases, use the host name in the `stty` row and the
corresponding `macos-stty-save` or `freebsd-stty-save` field for restore.
See the [macOS](../../userland/stty/suite/hosts/macos/README.md) and
[FreeBSD](../../docs/portable/freebsd-vm.md#core-replay) observations.
The guest runner and capture tool read the original manifest.

Declare `create` only for a required new file in the case directory.
For example, `script` needs the log name after `-O`. After fixture setup,
the runner tries exclusive creation with the original bytes and removes
the probe before launch. Only EILSEQ accounts for an unsupported output
name. Other creation errors and cleanup errors fail the case.

## Results

The JSON result gives the program, counts, and per-case IDs, statuses, and
diagnostics. Unsupported details are `privileged`, `keyboard`, `clock`,
`console`, or `host lacks the facility`. An unrepresentable fixture or
output name uses the last reason and counts toward completion without
counting as a pass.

For a core command, `options.by_case` maps case IDs to option names matched
in the manifest's native argv. The `daily` and `full` arrays under `options`
are the distinct names exercised by passing comparisons. The matcher reads each
golden status. It credits status 0 and ordinary exit-one differences or
false results for cmp, diff, diff3, sdiff, test, bracket, and the grep family. It also
credits comm's `strict` and patch's `forward` refusals by case name, 124 and
137 for timeout, which stand for the limit and for KILL, and 8 for watch,
where `-e` stopped it. Other nonzero exits leave the case map empty. The result identifies the
host OS, architecture, and binary form. See the
[release page instructions](../../docs/portable/release-page.md) for storage,
guest conversion, and the limits of the option inventory.

`breplay --option-map SUITE [HOST]` prints just the ID-to-name map without
launching a command. Name a host to credit the cases that its `query` rows
answer. A guest refuses those, so `breenix` or no name leaves them empty.
The guest converter uses this mode with the matching checkout.
The matcher recognizes exact names, grouped short flags, attached values,
and separate required arguments. It stops at `--`. It does not expand long
abbreviations or infer options from input, shell strings, or environment data.
ip's rows also name words, such as `@route-via`. The matcher finds
each after its object, and does not count the value of another word. For
`ip -b -` it reads the commands in the case's input, when all of them succeed.
Options of ip count only before the object. ip's `force` case counts although
it exits 1, because only `-force` runs the rest of its batch.

Exit 0 requires a pass or a measured filename refusal. Remaining cases
must pass, encounter a declared filename refusal, or have a host-specific
`host lacks the facility` declaration. Those declarations still count as
unsupported and earn no option coverage. An inferred reason or an
unqualified `unsupported` row cannot complete a suite.
Exit 1 means a failure or another unsupported case, such as a guest
fixture. Exit 2 means a setup error.
Missing goldens, timeouts, and comparison differences fail. The diagnostic
excerpt is limited to 4,096 characters after comparison.

A case has 5 seconds, times the load of the last minute for each processor, up to 12, so a busy
machine is no failure. A limit that the case names itself, `timeout_ms`, says something of the command
and never grows. If such a case needs more, raise it there, and say why in the README of its suite.
The supervisor also uses a 1 MiB limit per captured stream, and
btest's 64 MiB scratch accounting.
Each case starts with default signal actions and an empty signal mask. A
runner launched by nohup or from a background shell ignores HUP, INT, or
QUIT, and the case would otherwise inherit that through exec.
It starts a session per case and cleans up the process group. On macOS,
kill(2) returns EPERM for a group with only exiting members, and for an
emptied group that the kernel has not released. Cleanup then accepts the
group if sysctl(3) lists no member that can still run. Child limits
cover CPU time (a minute), file size, process count, and address space where supported.
On FreeBSD and Linux the address-space limit is the case's memory plus the pages
that the program's own segments map, which its input cannot change. The combined
binary maps more than the 32 MiB of a fuzz case, and a limit that counted them
left no room to start, so each command died of SIGSEGV before it read its input.
The process allowances on the Mac and Linux account for the invoking account's
existing processes. Linux counts them per user ID across the host, including
those in other containers. The runner finds the count before each case by
looking for the lowest limit that still permits a fork, then lets the case
add 14 processes. If no limit permits a fork, the account or the container is
full, and the case gets a limit of 14 for the whole account. A burst of other
processes under the same ID during a case can still use up that room. Some Mac
systems reject the address-space limit with EINVAL.

## Linux

Linux requires Landlock ABI 3 or later. For the musl baseline use the pinned
bcapture Linux image with a non-root UID, read-only inputs, an executable
work tmpfs, no capabilities, and no network. The repository's
[README](../../README.md#run-the-tests) has the whole command.

As process 1 of a container, the runner starts itself once more and waits for each process
whose parent ended, as the init of a system does.

The cases of `runcon` that print the label of a process are unsupported where AppArmor gives
the container one, and those of `sysctl` with a value of several lines where the kernel has no
`kernel.core_modes`.

Five suites need different container options. Without them, the cases that ask for more than the
container has are unsupported.

- `chroot` needs root for chroot(2). Drop the default capabilities, add back
  SETGID, SETUID, and SYS_CHROOT, and use `--user=0:0`. The runner accepts
  root only with exactly that bounding set, and only for this suite. Its
  privileged cases then run. FreeBSD uses a
  [temporary guest jail](../../docs/portable/freebsd-vm.md#chroot-in-a-temporary-jail)
  and checks `security.jail.jailed` before accepting root. Both hosts
  require the chroot program and binary with `BTEST_ROOT=1` on each case.
  macOS refuses root and reports the privileged cases as unsupported.
- `hostname` and `dnsdomainname` need a name that resolves and an address to
  list. With `--network=none`, the container's `/etc/hosts` does not name it, and
  the reference `hostname -f` fails too. Give the container
  `--hostname=node.example.test` and a private network made with
  `docker network create --internal --ipv6 NAME`.
- `losetup` needs an empty `/sys/block`, as bcapture gives the reference, so that it
  lists none of the Docker host's loop devices, and a free device that the runner may not
  open. Add `--tmpfs=/sys/block:ro,size=4k`, and as root
  `mknod -m 660 /dev/loop0 b 7 0`.
- `setarch` needs personality(2). Docker's default seccomp profile refuses most
  of its values with EPERM, and bcapture leaves that profile out for the
  reference. Add `--security-opt=seccomp=unconfined`. The suite still runs with
  no capabilities, and Landlock still confines its cases.

The Linux PTY driver is shared
with btest and bcapture. On macOS the runner uses sandbox-exec and compiles
a small native adapter for POSIX limits and terminal attributes. It translates
measured terminal state into btest's record format. The host restrictions
guard against accidental out-of-tree file access in these tests. Use a
separate isolation boundary for untrusted code.

For stopped jobs on macOS and FreeBSD, a session leader hands the PTY
to a new foreground group. It reports waitpid(2) stops and exits over
a private socket. Playback records the stopped settings before sending
SIGCONT to the group and checks the final settings against the same capture.
On both hosts, a child stopped with SIGSTOP reported a stop with waitpid
option 2 (WUNTRACED) and exited normally after SIGCONT.

Run the dedicated integration probe with
`cargo test --locked --manifest-path tools/breplay/Cargo.toml --test replay -- --test-threads 8`.
