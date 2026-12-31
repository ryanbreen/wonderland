<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/limits.conf.5. Do not edit it by hand. -->

# limits.conf

The limits of sessions, for each user.

> [!NOTE]
> See [Differences](#differences) for what is missing or different.
>
> **Limits:** The kernels of Linux and Breenix take the limits rss and locks, and show them, but hold no program to them.
>
> [cron(8)](cron.md), and all programs that are not named above, do not read these files.
>
> The modules of [pam.d(5)](pam.d.5.md) read other files in `/etc/security`, and [pam\_modules(8)](pam_modules.md) names them.

**On this page:** [Examples](#examples) · [Description](#description) · [Domain](#domain) · [Type](#type) · [Item](#item) · [Which line counts](#which-line-counts) · [What the programs do](#what-the-programs-do) · [Counting logins](#counting-logins) · [Differences](#differences) · [Files](#files) · [Related](#related)

## Examples

```
# At most 200 processes for everybody but the group builders.
*          hard  nproc    200
@builders  -     nproc    unlimited
# No core files, and two logins for guest.
guest      -     core     0
guest      -     maxlogins  2
# No limits at all for backup.
backup     -
```

## Description

The lines of `/etc/security/limits.conf`, and of the files in `/etc/security/limits.d` whose names end in `.conf`, set the resource limits of a session, a priority, a root directory, and how many sessions there can be. [su(1)](su.md), [runuser(1)](runuser.md), [login(1)](login.md), [sudo(8)](sudo.md), and [sshd(8)](sshd.md) read them on Linux and Breenix when a session starts. What counts is the user that the session is for, not the one who asks.

Where a system has rules in [pam.d(5)](pam.d.5.md), su, runuser, login, sudo, cron, atd, and sshd with UsePAM yes read these files only for a rule with `pam_limits`, which Debian's own rules have.

A line has four fields with blanks between them:

[Domain](#domain) [Type](#type) [Item](#item) VALUE

A number sign starts a comment. The case of a type and of an item does not matter. A line that is wrong goes to the system's log, with the authpriv facility, and the other lines count.

## Domain

- **`NAME`**\
  The user of this name.

- **`@GROUP`**\
  Each user in the group, whether it is the primary group or another one, and whichever source of nsswitch.conf(5) has it.

- **`*`**\
  Everybody.

- **`UID:`**, **`UID:UID`**, **`:UID`**\
  The user IDs from the first number on, those from the first to the last, or this one alone.

- **`@GID:`**, **`@GID:GID`**, **`@:GID`**\
  The same for the ID of the primary group. The last form counts for the other groups too.

- **`%`**, **`%GROUP`**, **`%:GID`**\
  Only for maxlogins: all users together, or all members of the group together.

If a source of groups cannot be asked, a limit for a group holds for each user who may be in it, and a line with a dash alone, as below, only for known members. The same goes for whose logins count for %GROUP.

For root, only its name and the forms with a colon count. A line of a group and a dash alone, as below, is the exception: it holds for a root in that group too.

## Type

- **`soft`**\
  The limit that holds. A program can raise its own up to the hard one.

- **`hard`**\
  The most that a program can have. A soft limit above it comes down to it.

- **`-`**\
  Both.

A line with a domain and a dash alone means no limits for these users, not even those of the lines above it, and no file after this one is read for them. This works for a user or a group, but not for \* or %.

## Item

- **`core`**, **`data`**, **`fsize`**, **`memlock`**, **`rss`**, **`stack`**, **`as`**\
  Kilobytes of a core file, the data of a process, a file, memory that is locked, resident memory, the stack, and the address space.

- **`cpu`**\
  Minutes of processor time.

- **`nofile`**, **`nproc`**, **`locks`**, **`sigpending`**\
  How many open files, processes of the user, file locks, and pending signals. No limit for nofile means the number in `/proc/sys/fs/nr_open`.

- **`msgqueue`**\
  Bytes in the message queues of POSIX.

- **`nice`**, **`rtprio`**\
  The best nice value, from `-20` to 19, and the highest realtime priority that a program of the session can ask for.

- **`priority`**\
  The nice value of the session itself, from `-20` to 19.

- **`nonewprivs`**\
  With 1, no program of the session can get more rights through a set-user-ID file, so sudo and su do not work in it. 0 is the default.

- **`chroot`**\
  The root directory of the session, as an absolute path. What the session runs must be there. Choose one that only root can move or replace: a user who can write to a directory above it can put a link to / in its place, and the next session has the whole system.

- **`maxlogins`**\
  How many sessions there can be. With as many there, the user gets no other one.

- **`maxsyslogins`**\
  How many sessions of all users there can be when this user's starts. With more there, it does not start.

The value is a whole number. What follows its digits does not count, so 0x10 is 0. `-1`, unlimited, and infinity mean no limit, but not for nice, priority, and nonewprivs.

## Which line counts

limits.conf comes first, and then the files of limits.d in the order of the bytes of their names. The order says less than the domain does: a line for the user, by name or ID, counts for more than one for a group, and that one for more than \*. Of two that are as close, the later one counts. This goes for each item, and for soft and hard on its own. But a line for both that loses the soft limit to a closer one does not set the hard one either.

For priority, nonewprivs, and chroot, the last line counts, whatever its domain is. maxlogins and maxsyslogins are one item here: of all their lines, one counts. The closest is that for a user, and then come `@GROUP`, %GROUP, %, and \*.

## What the programs do

su and runuser start from the caller's limits, but nice and rtprio go to 0, fsize and as have no limit, and the soft limit for nofile is 1024. login and sshd start from the limits that they have themselves. sudo starts from the caller's, and the `rlimit_` settings of [sudoers(5)](sudoers.5.md) count for more than these files. The editor of sudoedit runs with the limits of the user whose files it edits.

The file holds for a shell, for a command, and for each subsystem of sshd, such as SFTP. sshd reads it once for each connection, and has the limits itself from then on, but for fsize. So they hold for a connection that only forwards ports too, and nofile limits how many it can forward at once. A user with too many logins, or whose priority or root directory cannot be set, gets no forwarding either. It does not hold for sudo `-l` and sudo `-v`, which start nothing, and for [sulogin(8)](sulogin.md).

A limit that the system refuses goes to its log, and the session starts without it. A priority or a root directory that cannot be set ends the session.

## Counting logins

The sessions are those that logind(8) knows, and the ones in utmp(5) that it does not know and whose process still runs: those of login, of sshd with a terminal, and of others that write there. A connection that only forwards ports is no session here. sshd counts when a connection begins, and again when it starts a session, unless one of its own with a terminal is still there. Those of su, runuser, and sudo are not in it, but the limit holds for them too, so a user with as many logins as allowed cannot use su. Nothing here limits how many sessions root has.

## Differences

On Debian 13, a limit of one login does nothing: its programs ask for 2 or more, because a session is counted together with the one that starts. Here 1 means one. Debian 13 counts the sessions of logind alone, and without it none.

With a chroot, sshd looks up the hosts of a forwarding outside that directory, and Debian's inside, where a name of `/etc/hosts` may be unknown. Debian's SFTP server also starts in a root directory that somebody else than root can change. This one refuses it, and the log of sshd says why. sudoedit does not edit for a user with a chroot, where the original starts the editor in there. With nofile, a connection to sshd can forward about half as many ports at once as with Debian's, because each takes two open files.

## Files

- **`/etc/security/limits.conf`**, **`/etc/security/limits.d/*.conf`**

## Related

[su(1)](su.md), [runuser(1)](runuser.md), [login(1)](login.md), [sudo(8)](sudo.md), [sudoers(5)](sudoers.5.md), [sshd(8)](sshd.md), [pam.d(5)](pam.d.5.md), [pam\_modules(8)](pam_modules.md), [prlimit(1)](prlimit.md), utmp(5)

[Manual page](../../userland/man/pages/man5/limits.conf.5) · [All commands](README.md)
