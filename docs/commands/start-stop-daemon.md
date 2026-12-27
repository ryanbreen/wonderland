<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/start-stop-daemon.8. Do not edit it by hand. -->

# start-stop-daemon

Start, stop, or look for the processes of a service.

Compared with **dpkg 1.22.22**, the version in Debian 13, in all of its [50 test cases](../../userland/start-stop-daemon/suite).

> [!NOTE]
> See [Differences](#differences) for what is missing or different.
>
> **Limits:** `-P` and `-I` fail on macOS and FreeBSD, which have other interfaces.
>
> On macOS the names of `--chuid` and `--user` come from the directory service, and the program gets the groups that it lists for the account.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Commands](#commands) · [Matching](#matching) · [Options for starting](#options-for-starting) · [Options for stopping](#options-for-stopping) · [Other options](#other-options) · [Exit status](#exit-status) · [Differences](#differences) · [Related](#related)

## Examples

Start a server in the background, and keep its number in a file.

```sh
start-stop-daemon -S -b -m -p /run/food.pid -c food \
    -x /usr/sbin/food -- --port 7
```

Stop it: ask, wait 30 seconds, and then use force.

```sh
start-stop-daemon -K -R TERM/30/KILL/5 -p /run/food.pid -x /usr/sbin/food
```

## Usage

```
start-stop-daemon -S|-K|-T MATCH... [OPTION...] [-- ARGUMENT...]
```

`-S` runs a program unless a process matches, `-K` sends a signal to the processes that match, and `-T` tells with its exit status whether there are any.

## Commands

- **`-S`**, **`--start`**\
  Start the program of `--startas`, or else that of `--exec`, with the *ARGUMENT*s. Without `--background` it takes the place of `start-stop-daemon`, and its exit status is the program's own.

- **`-K`**, **`--stop`**\
  Send TERM, or the signal of `--signal`.

- **`-T`**, **`--status`**\
  Say nothing, and tell the state with the exit status.

- **`-H`**, **`--help`**, **`-V`**, **`--version`**\
  Show the help or the version.

## Matching

At least one of these is needed, and a process has to satisfy each one given. `start-stop-daemon` never matches itself.

- **`--pid PID`**\
  The process of this number.

- **`--ppid PID`**\
  Children of this process.

- **`-p`**, **`--pidfile FILE`**\
  The process whose number *FILE* starts with. A PID file can outlive its process, and the number can then belong to another one, so give a second condition where you can. A *FILE* that every user can write is refused. When it is the only condition, so is one that another user than root owns, and so is a symbolic link.

- **`-x`**, **`--exec PROGRAM`**\
  Processes that run this file. A script's processes run its interpreter. After an upgrade has replaced the file, processes of the old one still match. A process in another mount namespace, such as a container's, matches only if it runs the same file, and not a file of the same name.

  Where many commands are links to one file, as with `bu`, only processes of the command that *PROGRAM* names match. They are told by the name that started them. A script does not match its own name, but that of its interpreter.

- **`-n`**, **`--name NAME`**\
  Processes of this name, which Linux and Breenix cut to 15 characters.

- **`-u`**, **`--user USER`**\
  Processes with this effective user, by name or number.

## Options for starting

- **`-a`**, **`--startas PROGRAM`**\
  Start this program. It needs its path: PATH is not searched.

- **`-c`**, **`--chuid USER[:GROUP]`**\
  Run as *USER*, with *GROUP* or the user's own group, the other groups that list the user, and HOME set. All of them are looked up before `--chroot`.

- **`-g`**, **`--group GROUP`**\
  Run as this group. Without `--chuid` the other groups stay as they are.

- **`-r`**, **`--chroot DIR`**\
  Make *DIR* the root directory. The PID file is written before that.

- **`-d`**, **`--chdir DIR`**\
  Run in *DIR*, and not in the root directory.

- **`-k`**, **`--umask MASK`**\
  Set the file mode mask. As in C, *MASK* is octal if it starts with 0, and decimal otherwise.

- **`-N`**, **`--nicelevel N`**\
  Add *N* to the nice value.

- **`-P`**, **`--procsched POLICY[:PRIORITY]`**\
  Set the scheduling policy: `other`, or `fifo` or `rr` with a priority from 1 to 99.

- **`-I`**, **`--iosched CLASS[:PRIORITY]`**\
  Set the input and output class: `idle`, or `best-effort` or `real-time` with a priority from 0 to 7. It is 4 unless given.

- **`-b`**, **`--background`**\
  Run the program in a session of its own, and return at once. Its standard files are `/dev/null`, and every other open file is closed.

- **`-C`**, **`--no-close`**\
  With `--background`, leave all files open, the standard ones included.

- **`-O`**, **`--output FILE`**\
  With `--background`, append standard output and standard error to *FILE*, an absolute path. A symbolic link of another user than root or the caller is refused.

- **`-m`**, **`--make-pidfile`**\
  Write the number of the process to the file of `--pidfile`.

- **`--notify-await`**\
  With `--background`, wait until the program writes `READY=1` to the socket that `NOTIFY_SOCKET` names, as sd\_notify(3) describes. `EXTEND_TIMEOUT_USEC` sets a new time to wait, and ERRNO ends the wait with a failure. The socket is in a new directory in `/run`, or else in TMPDIR or `/tmp`. With `--chroot` these are below the new root directory. If the socket cannot be made, the program is not started, and `--make-pidfile` writes nothing.

- **`--notify-timeout SECONDS`**\
  Wait this long, and not 60 seconds.

## Options for stopping

- **`-s`**, **`--signal SIGNAL`**\
  Send this signal, given by number or by a name such as HUP. These names are known: ABRT, ALRM, CHLD, CONT, FPE, HUP, ILL, INT, KILL, PIPE, QUIT, SEGV, STOP, TERM, TSTP, TTIN, TTOU, USR1, and USR2.

- **`-R`**, **`--retry SCHEDULE`**\
  See whether the processes end, and go on if they do not. *SCHEDULE* is a list of two or more steps with slashes between them. A step is a signal name, a signal number after a hyphen, a number of seconds to wait for the processes to end, or `forever`, which repeats the steps that follow it. Seconds alone stand for *SIGNAL*/*SECONDS*/KILL/*SECONDS*.

- **`--remove-pidfile`**\
  Remove the file of `--pidfile` afterward, unless processes would not end or could not be signaled.

## Other options

- **`-t`**, **`--test`**\
  Say what would be done, and do nothing.

- **`-o`**, **`--oknodo`**\
  Exit with 0, and not with 1, when there was nothing to do.

- **`-q`**, **`--quiet`**\
  Leave out the notices.

- **`-v`**, **`--verbose`**\
  Name the processes that were signaled, and on a terminal the steps of a start.

## Exit status

- **`0`**\
  Done. With `-T` a process matches.

- **`1`**\
  Nothing to do: a process matched `-S`, or none matched `-K`. With `-T` none matches, and the PID file is there.

- **`2`**\
  A failure, a process that could not be signaled, or with `--retry` processes that would not end.

- **`3`**\
  A wrong command line. With `-T` none matches.

- **`4`**\
  With `-T`, the state is not known.

With `--background`, a program that cannot be started leaves the status 0, as the original does. Use `--notify-await` where the program supports it, or ask with `-T` afterward.

## Differences

Where the original would do harm, this program does not. A PID file whose number is 0, negative, or too large names no process, where the original signals a group of processes or an unrelated one. If the PID file cannot be written, the program is not started, where the original starts it and reports a failure. A PID file with several names is not written. `--remove-pidfile` leaves `/dev/null` alone.

A process that has ended counts as gone, though its parent has not asked how it ended. The original finds it, does not start the program again, and says that it refused to die.

When a process cannot be signaled, the status is 2, and the PID file stays. The original says that no process was found, exits with 1, or with 0 after `--oknodo`, and removes the file.

The original follows a PID file or a file of `--output` that is a link of the service's own user, who can point it at any process or file. It takes a container's process for one of the host when both programs have the same path, and any command of a file that holds many, such as `bu`, for the one of `--exec`. It looks up the groups of `--chuid` below the directory of `--chroot`, where the service may write them, and leaves the socket of `--notify-await` outside, where the program cannot reach it.

## Related

[kill(1)](kill.md), [pidof(8)](pidof.md), [pkill(1)](pkill.md), and [setsid(1)](setsid.md)

[Manual page](../../userland/man/pages/man8/start-stop-daemon.8) · [All commands](README.md)
