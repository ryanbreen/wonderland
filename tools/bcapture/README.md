# Capturing reference output with bcapture

Use **`--linux`** for GNU coreutils, including library suites that use
a coreutils command as their reference. The upstream release lives in
[`userland/COREUTILS-REFERENCE`](../../userland/COREUTILS-REFERENCE).
bcapture checks the installed package against it, and breplay checks the
recorded versions before replay. The Debian revision and image ID stay
in each ORACLE row for reproducibility. When upgrading, check the version
banner in the image, update the reference file, rebuild both tools, and
recapture the affected rows together, with `--all`.

Use `--linux` for the other commands too. Its image has the packages of
the current Debian stable, whose versions the suites follow, and
[`docs/compatibility.md`](../../docs/compatibility.md) lists each command's.
Build the image with

    docker build -t breenix-bcapture-linux -f linux.Dockerfile .

and give bcapture its full ID in `BCAPTURE_LINUX_IMAGE`. The `absent` lines of
[`scripts/reference-projects.tsv`](../../scripts/reference-projects.tsv) name
the commands that Debian stable does not have, and where theirs come from.

In the Linux image, `process.pl` starts two named workers for the pidwait,
killall, and pmap captures. It waits for each executable to acknowledge
startup, expands the selectors, and verifies both exit statuses. For
pidwait it requests line buffering and releases one worker on the case's
`BTEST_EXIT_ON` line. For pmap it records the header with the observed
PID and executable path replaced by their fixture tokens.

Install with `cargo install --locked --path tools/bcapture`. On Linux, add the two options for
[static programs](../../README.md#one-command). Build the
reference from the repository root and select it with

    docker build -t breenix-bcapture-linux -f tools/bcapture/linux.Dockerfile tools/bcapture
    bcapture --linux userland/<program>/suite

The Dockerfile pins Debian stable (trixie) by digest and installs binary
packages only. Package updates can change the result of a fresh build.
bcapture resolves the local tag once and runs by immutable image ID.
For a shared Docker daemon, build under a private tag and set
`BCAPTURE_LINUX_IMAGE` to its complete `sha256:` image ID. This also
allows replay of an ORACLE entry without moving the default tag.
The build checks that util-linux-extra installed hwclock.
Each Linux ORACLE row records that SHA-256 ID, command and installed
package version (including the Debian revision), even for commands
without a version flag. Keep the built image to replay that exact build.
The same read-only mounts, network isolation and scratch copy described
below apply to both Docker modes.

The `psh` suite runs `bash --posix` from the image, and the `bash` suite runs
`bash`. The `dash` suite runs `dash`. Their scripts write files and then run them, so for bash and dash the
scratch copy permits execution. psh follows POSIX where bash differs, and those
cases are manual. See the [suite's README](../../userland/psh/suite/README.md).

## Which cases a run captures

`bcapture --linux SUITE` captures the cases that have no row in `golden/ORACLE` yet, and those
whose manifest row, input, or fixture differs from the last commit. It names them at the
end. The other goldens and their rows stay as they are.

    bcapture --linux userland/file/suite                 new and changed cases
    bcapture --linux userland/file/suite text scripts    these cases
    bcapture --linux userland/file/suite --all           every case, such as for a new image

Outside a Git checkout every case is new. Cases that share a private network (below) record it
together, so one of them brings the others.

## One container for each run

bcapture starts one container and runs all of the suite's cases in it, because a new container
costs Docker far more processor time than most cases do. Each case still gets what a new
container would give it (`src/cases.sh` and `src/case.sh`):

- its own mount, process, IPC, host name, network, and control group namespaces, so that no
  process, shared memory, or changed limit stays for the next case;
- a new `/tmp`, `/work`, `/dev`, `/proc`, and `/sys`, over the image's read-only root;
- at most 16 processes, no-new-privileges, and none of the capabilities that the container has
  for making all this, unless the case asks for one of those listed below;
- Docker's default filter of system calls. The container may administer, for which Docker opens
  its filter, so each case gets a filter that closes it again.

The older images of `--debian` have no tool that can load that filter, and an image for another
architecture runs in an emulator that cannot. Their cases have the rest.

A case that is still running at its limit is killed, and the error names it. The container ends
when bcapture does, also when bcapture is killed, and Docker then removes it.

Some captures need containers of their own. The cases of a private network (below) change the
network and its kernel settings, so each of those fixtures has one, or two if it changes the
network. A battery has one for its two runs, and one that looks up its commands' packages.

## Loopback fixtures

Build the example `bcapture-peer` of `bu-fixture` like the PTY example below, with
`-p bu-fixture --example bcapture-peer`, and set `BCAPTURE_PEER` to its absolute path. Cases with `LOOPBACK_PEER=1` run the
driver inside the isolated container. It binds before launching the reference,
checks the exchange, and joins the worker. The guest and host use the same
fixture. The recorder writes the loopback and wildcard addresses as tokens.
Comparison expands them to their exact numeric values.

## Traces

The cases of strace trace `calls`, an example of `bu-sys` that makes the system calls
that its arguments name. Build it for Linux with `--release -p bu-sys --example calls`, and set
`BCAPTURE_CALLS` to its absolute path. The recorder writes process IDs, user IDs, and
times in a trace as tokens, because they are others in each run.

## Private networks

ip and ss show and change the kernel's network, and nft the rules of its firewall, so their
cases run in a network of their own, in a container of their own. It has no network but the
one its fixture sets up, and NET_ADMIN and NET_RAW reach only that. Nothing touches the
host's interfaces.

- A fixture with a `network.sh` sets up a network that all of its cases look at.
- A fixture with a `change.sh` has one case, which changes the network. The
  reference and our command each get a container. Afterwards the reference
  prints the state of both, which must agree.

The golden is the reference's output. Our command must print the same from the
same network, and its record of what the kernel answered becomes the fixture's
`kernel` file (see [bu-netcfg](../../userland/crates/bu-netcfg/README.md)), so the
case replays on any host. A fixture that lists `proc/net/tcp` stands for a
kernel without netlink, as Breenix's is, and gets no `kernel` file. bcapture
fills in the files that a fixture lists under `proc/net` or a folder there, and for an entry
`proc/NUMBER` the processes that hold sockets. Other files stay as written.

A recapture rewrites these fixtures, because inode numbers and hardware
addresses change. Set `BCAPTURE_LINUX_IMAGE` as above. It needs the
aarch64 or x86-64 musl target that matches the image.

## Archives and compressors

For output files, use the [tree field](https://github.com/ryanbreen/breenix/blob/e06739edccea6a7ce45b5af9dfafafaf80095038/userland/btest/README.md#outputs-and-decoder-cases),
which the guide of Breenix's own test runner describes.
The static tree helper runs in the same disposable tmpfs as the reference.
It appends the tree and its little-endian byte length to the stdout pipe.
A case with steps can have a tree too: the helper then runs the terminal driver.
bcapture separates the streams before checking sizes or writing goldens.
Both sides use the same bu-case recorder, including for non-UTF-8 paths.

Use `"source":"gnu","cross_decode":true` on deterministic encoder rows.
Provide the uncompressed bytes as `inputs/<id>.in` and choose stdin and
stdout options for the encoder. If the archive holds the time of its input, as zip's
does, put the same bytes in a file of a fixture instead of reading them from stdin.
For example, run

    bcapture --linux --cross-decode gzip userland/gzip/suite
    bcapture --linux --cross-decode zstd userland/zstd/suite
    bcapture --linux --cross-decode unzip userland/zip/suite

For tar and cpio, pass the command name as the decoder and use a GNU
row with the fixture named `archive-member` containing one regular file
named `member`. Leave `cross_decode` unset on these file-based rows.
The reference produces the golden. The workspace encoder must match
it byte for byte, and the reference must recover the file on stdout.

For compressed tar output use the fixture name `compressed-member` and
a separate `-z`, `-j`, `-J`, or `--lzma` argument. Run with
`--linux --cross-decode tar`. The workspace supplies the compressed
bytes, and reference tar must extract the complete `member` file.

lzop uses the same fixture name with `-c member`, because its header holds the
time of the input. Run with `--linux --cross-decode lzop`.

For streams the decoder name is gzip, bzip2, xz, lzma, lzop, base64, or uudecode.
A marked row runs the workspace encoder. Other GNU rows still run the
reference. The encoder must succeed. For compressed streams the named
reference must accept `-t`, then `-dc` must reproduce the input byte for
byte. Base64 has only the decode step (`-d`). For uudecode, `-o -` sends
either format to stdout regardless of the embedded name. The comparison
checks both end positions. A failure stops publication of the batch.
ORACLE records the encoder,
musl target, decoder, image ID, and installed decoder package version.

Tree and encoder captures use Cargo with rust-lld and the Linux musl target
matching the reference image architecture. The build uses the locked
userland workspace in the suite's checkout. For a temporary
manifest outside a checkout, run bcapture from the intended working tree.
The image records the installed package versions in
`/usr/share/bcapture-versions`. The archive tools in the initial capture
image (see `userland/crates/bu-crc/suite/golden/ORACLE`) were

| Package | Debian version |
| --- | --- |
| gzip | 1.13-1+deb13u1 |
| bzip2 | 1.0.8-6 |
| xz-utils | 5.8.1-1+deb13u2 |
| tar | 1.35+dfsg-3.1 |
| cpio | 2.15+dfsg-2 |
| binutils | 2.44-3 |
| sharutils | 1:4.15.2-12 |
| unzip | 6.0-29+deb13u1 |
| zip | 3.0-15+deb13u1 |
| ncompress | 5.0-3 |
| lzip | 1.25-3 |

The lzop suite was captured later, with lzop 1.04-2+b1. The suites of file,
envsubst, gettext, and ngettext used file 1:5.46-5 and gettext-base 0.23.1-2.
The catalogs in the last two were built with msgfmt from gettext 0.23.1-2.

## Cases and older captures

Use a reviewed suite with deterministic inputs. Keep help, host-specific
diagnostics, and other hand-written expectations marked `"source":"manual"`.

An `argv` entry may be a string or a byte sequence such as
`{"hex":"ff2de9"}`. The latter supplies one argument with three bytes.
NUL is invalid. Build both bcapture and the guest btest runner from
this tree before using byte arguments.

Set `TERM` in each case of `clear`, `reset`, `tput`, and `tset` to pin the
terminal capabilities.
Without `--linux` or `--debian`, bcapture runs Homebrew's g-prefixed binary
from gawk and other formulas, as older captures did. The Mac sandbox permits
writes to the fresh fixture directory, a private `TMPDIR`, and `/dev/null`. It
denies forks and network access and allows execution only of the selected
oracle. Use trusted cases with relative fixture operands. Avoid destructive
commands.

For older captures, `bcapture --debian userland/<program>/suite` remains available.
Docker runs the pinned Debian bookworm-slim image, also one container for each run. The fixture
is mounted read-only, and networking is disabled. Each command works on a writable
tmpfs copy with a private `/tmp`. Both backends reject diagnostics
reporting operation denials, read-only filesystems or failed command
launches. Write such expectations manually. Exit codes above 123 are
reserved for execution errors and signals. Two references give such
answers on a kernel without SELinux, and bcapture records them: chcon's
refusal to write a context (`failed to change context of ...: Operation
not permitted`), since that attribute needs CAP_SYS_ADMIN, and runcon's
exit status 125 after its own diagnostic. bcapture also records iptunnel's
exit status 255 after a diagnostic, which stands for a refused tunnel,
swapon's and swapoff's, which stands for an area they could not use, and that
of dialog and whiptail, which stands for the Escape key. In a
`BTEST_UNPRIVILEGED`
case, bcapture records the privilege refusals of four network
commands, which are the behavior those cases pin: nameif's `cannot change
name of ...: Operation not permitted`, ipmaddr's and iptunnel's `ioctl: Operation not
permitted`, and arping's `socket: Operation not permitted`. The image
copies arping without its file capability, because a container with
no-new-privileges refuses to run a program that carries one. The Linux prefix reader
closes the pipe inside the container and reports SIGPIPE separately.
For a closed-stdout case the container wrapper reopens stdout read-only,
as btest and breplay do, so the reference's writes fail with EBADF.
Scripted PTY cases cannot close stdout.

A case has none of Docker's default capabilities. A `BTEST_ROOT` case of su,
runuser, sudo, sudoedit, visudo, login, or sulogin gets SETUID, SETGID, and
AUDIT_WRITE back, a private `/run`, and the host name `localhost`, so the
reference can change identity, keep sudo's records, and resolve its own
name as the guest does. sudo and sudoedit also get a private `/var/tmp`, where
sudoedit keeps its copies. The directory of a case is mounted without execute
permission, so its editor is a script that `sh` runs. bu-harness puts a case's own
directory in place of the container's in their messages. A `BTEST_ROOT` case of accton gets SYS_PACCT back,
which acct(2) needs. A `BTEST_ROOT` case of fsfreeze gets SYS_ADMIN back,
which FIFREEZE and FITHAW need. A `BTEST_ROOT` case of unshare or nsenter gets
SYS_ADMIN back for namespaces and mounts, SETFCAP to map user 0
(user_namespaces(7)), SYS_CHROOT, SETUID, and SETGID, one of chroot gets
SYS_CHROOT, SETUID, and SETGID, and one of setpriv gets SETPCAP, SETUID, and
SETGID. A case of rsync whose daemon the script `serve` starts gets SETGID, since that daemon gives up its groups. Root cases of other commands keep the dropped set. setarch's container and cases run without Docker's default seccomp profile,
which refuses most personality(2) values. losetup's cases see an empty
`/sys/block`, because the Docker host's loop devices are not the container's, and one free
device, `/dev/loop0`, that only root may open.
A `BTEST_UNPRIVILEGED` case, or any case of telinit or losetup, runs the reference as user and group 65534
without those three capabilities, in a fixture directory that user owns. A
`BTEST_INSTALLED` case runs it as that user too, but the set-user-ID bit of the program
counts, and the three capabilities are what the bit can give. Its container starts
without no-new-privileges, which every other case in it then sets for itself. It has
Docker's filter as the container has it, because loading another sets no-new-privileges. A
`BTEST_ACCOUNTS` case mounts the fixture's `etc/passwd`, `etc/group`, and
`etc/shadow` read-only over the image's, as btest's root directory for the
case supplies them on a Breenix guest. It mounts
the fixture's `etc/subuid` and `etc/subgid` the same way when the fixture
has them, for getsubids, newuidmap, and newgidmap. For swapon and swapoff it
mounts the fixture's `etc/fstab` and `proc/swaps`, so neither command sees the
Docker host's swap areas, and without SYS_ADMIN neither can change one. For chmem and chcpu, which have no option for another
sysfs, it mounts the case's own copy of the fixture's `sys` over `/sys`,
writable, so the reference reads and changes the fixture and never the
machine's sysfs. An htop case with `HTOP_ROOT` mounts the fixture's `proc`,
`sys/devices/system/cpu`, and `etc/passwd` over the container's, and the
directory of each process with the owner that its `status` names, because the
reference takes the user of a process from there.

apropos, whatis, accessdb, catman, and mandb read an index that each implementation
keeps in its own format. When a fixture has an `index.db`, at its top or in one of its
directories, the container replaces each with one that the reference's mandb makes from
the same pages, and puts the directories' times back. Those cases and every case of
mandb run as user and group 65534, because mandb as root changes the owner of what it
writes. bu-harness puts a case's own directory in place of the container's in
the messages of mandb and catman. manconv and zsoelim run from
`/usr/libexec/man-db`.

All backends use bu-case's manifest and fixture code, optional
`inputs/<id>.in`, a cleared environment with `PATH=/usr/bin:/bin`,
`HOME=.` (the scratch tree), `TZ=UTC` and `LC_ALL=C.UTF-8` as in btest.
Case variables can extend this base. Set `"env":{"LC_ALL":"C"}` for
byte-oriented cases.

With `--linux`, a case can also set `LC_ALL` to `fr_FR.UTF-8`, which the image has
for message catalogs, or to an empty string. It can set `PATH` to `.`, its own folder, to
show what a command says when a program that it runs is not installed.

Some cases print fields that change from run to run or from file system to
file system. For the cases listed in `src/tokens.rs`, bcapture writes a token
in place of each such field, `{time}` for a number or `{uname:n}` for the host
name, and refuses a capture without the field.

Each run stages its cases before replacing files in
`golden/`. Review the byte streams, normalized `{prog}:` diagnostics,
newline-terminated status and `ORACLE` together. The latter maps each
case ID to the oracle and version in tab-separated fields.
For a curl or wget case with `BTEST_TIME`, a time, a speed, or a local port in
what the client tells about a transfer becomes `{time}`, and the random end of a
form's boundary becomes `{random:22}`.

Manual files stay untouched. A suite with only manual cases has
no case to capture and returns an error. A manual case that bcapture
cannot drive still gets an ORACLE row, written by hand: the reference
command line, the image ID, and why bcapture could not capture it.
Recaptures keep the rows of manual cases still in the manifest.

A manual case still gets an `ORACLE` row, written by hand after running
the reference in the pinned image. The row starts with the case ID and
ends with the package version. Between them it names the image and the
reference command line, and after `manual:` it says why bcapture could not
record the case. A recapture keeps the rows of the manifest's manual cases.

Run `cargo test --locked --manifest-path tools/bcapture/Cargo.toml`
with Homebrew coreutils, Docker and the built Linux image available. The yes comparison opts
its portable prefix cases into capture in a temporary manifest.

## Additional binary packages

`patch.Dockerfile` made the older captures of patch. Use `--linux` for it, whose
image has the editor that ed scripts need.

`dump.Dockerfile` made the older captures of the dump, conversion, and getopt
suites, which `--linux` makes now.

kbd builds resizecons for x86 only, so its reference runs in an amd64 image
of Debian trixie with the same kbd release as the Linux image. Build it, then
capture with `--linux`, its image ID in `BCAPTURE_LINUX_IMAGE`, and
`DOCKER_DEFAULT_PLATFORM=linux/amd64`, which keeps Docker's platform warning
out of the goldens on an arm64 host.

    docker build -t breenix-bcapture-resizecons -f resizecons.Dockerfile .

Debian, Alpine, and Fedora build procps without hugetop, so its reference runs
in openSUSE Tumbleweed, whose procps installs it. Build the image, then
capture with `--linux` and its image ID in `BCAPTURE_LINUX_IMAGE`. The wrapper
names the package that owns the program with rpm when the image has no
dpkg.

    docker build -t breenix-bcapture-hugetop -f hugetop.Dockerfile .

Debian stable's util-linux is older than getino, so its reference runs in Debian
forky, pinned by digest. Build the image, then capture with `--linux` and its image
ID in `BCAPTURE_LINUX_IMAGE`.

    docker build -t breenix-bcapture-getino -f getino.Dockerfile .

A container has no network hardware, so the cases of ethtool ask a stand-in for the
kernel, `ethtool.c`, a library of our own that answers with the case's fixture.
`ethtool.Dockerfile` adds it and Debian's ethtool to the Linux image. Capture with
`--linux` and the new image's ID in `BCAPTURE_LINUX_IMAGE`.

    docker build -t breenix-bcapture-ethtool -f ethtool.Dockerfile .

The cases of bash whose names start with `loadable` need the loadable built-ins of the
reference. `bash-loadables.Dockerfile` adds them, compiled, to the Linux image. Build that
one first, then capture with `--linux` and the new image's ID in `BCAPTURE_LINUX_IMAGE`.

    docker build -t breenix-bcapture-bash-loadables -f bash-loadables.Dockerfile .

Capture od, basenc, base32, and base64 on Linux. For cases that seek,
supply a named fixture file because Docker pipes standard input. For wc,
the wrapper restores regular-file stdin so column widths match replay. It
does the same for ed, which reads a regular file as a script: replay and
the batteries give ed a regular file, and a script names its line in
explained errors and stops at the first error.

For native argument bytes use the hex object in the btest suite format.
Docker transports arguments as JSON, so the Debian wrapper decodes octal
words inside the container. Use Debian for regular files whose names the
host filesystem rejects. The temporary names are replaced inside the
writable fixture copy. `--linux` also transports non-UTF-8 environment
values as octal bytes, preserving trailing newlines.

## Scripted PTY captures

Use the steps format in [the guide of Breenix's test runner](https://github.com/ryanbreen/breenix/blob/e06739edccea6a7ce45b5af9dfafafaf80095038/userland/btest/README.md). Build the static
driver for the Linux image architecture and point BCAPTURE_PTY to it.
For an ARM64 image, from the checkout root, use

```sh
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld cargo build \
  --manifest-path userland/Cargo.toml --locked -p bu-harness --example bcapture-pty \
  --target aarch64-unknown-linux-musl
export BCAPTURE_PTY="$PWD/userland/target/aarch64-unknown-linux-musl/debug/examples/bcapture-pty"
bcapture --linux userland/stty/suite
```

The driver mounts read-only in the container and uses the same step
parser, PTY loop, and libvt as breplay. A `screen` step with `colors` records
the look of every cell and where the cursor is. With `ink` in place of `colors` it leaves
out what nobody sees: a blank has only its background, and a hidden cursor has no
place. The image records additional package
versions in /usr/share/bcapture-versions. The image used for the stty
captures contains the following binary packages.

| Package | Debian version |
| --- | --- |
| ed | 1.21.1-1 |
| fbset | 2.1-34 |
| groff-base | 1.23.0-9 |
| info | 7.1.1-1+b1 |
| kbd | 2.7.1-2 |
| less | 668-1 |
| man-db | 2.13.1-1 |
| vim | 2:9.1.1230-2+deb13u2 |
| xterm | 398-1 |
