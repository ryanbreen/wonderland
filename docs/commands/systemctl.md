<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/systemctl.1. Do not edit it by hand. -->

# systemctl

Show and control services.

Compared with **systemd 257.13**, the version in Debian 13, in 104 of its [105 test cases](../../userland/systemctl/suite).

**[Where it works](#where-it-works):** Linux: with systemd, and files with `--root` · macOS: only files (`--root`) · FreeBSD: only files (`--root`) · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands that show](#commands-that-show) · [Commands that change](#commands-that-change) · [Commands for unit files](#commands-for-unit-files) · [Commands for the manager](#commands-for-the-manager) · [Commands for the system](#commands-for-the-system) · [Environment](#environment) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

See how the ssh server is.

```sh
systemctl status ssh
```

Stop cron now and for later starts of the system.

```sh
sudo systemctl disable --now cron
```

Change a setting of a service, and restart it.

```sh
printf '[Service]\nNice=5\n' | sudo systemctl edit --stdin nginx
sudo systemctl restart nginx
```

Use it in a script.

```
if systemctl is-active --quiet ssh; then echo runs; fi
```

## Usage

```
systemctl [OPTION]... [COMMAND] [NAME]...
```

Show and control the services of the system: on Linux the units of systemd, over D-Bus, and on Breenix the units and the services of its init, with the same words, layout, and exit statuses.

NAME is a unit, as cron.service or home.mount. A name without a type is a service. A path is the unit of a mount point or a device. A pattern such as 'ssh\*' means the units that the manager has loaded. Quote it.

`On Breenix,` init starts the units of the same folders as with systemd, whose files units-files(5) of Breenix describes, and the services of the table `/etc/breenix/services`, which svc(8) controls too. The commands here take both, and the lists show them together. A service of the table goes by the names that Debian uses as well: ssh is sshd, and crond is cron. Commands for unit files, such as mask and edit, are for units with a file. Who may start, stop, restart, or reload a service is up to init: root, and for a service of the table that runs as another user, that user as well. What has no meaning there is refused with a line that names what to use. What only systemd has is marked with "systemd" below.

## Options

- **`-t`**, **`--type=TYPE`**\
  Only units of this type, or with this state of loading. `-t` help lists them. What is in the table of Breenix is a service.

- **`--state=STATE`**, **`--failed`**\
  Only units in one of these states, or those that have failed.

- **`-a`**, **`--all`**\
  Also units that are not active, and in show also properties without a value.

- **`-p`**, **`--property=NAME`**, **`--value`**, **`-P NAME`**\
  Only these properties, only the values, or both.

- **`-n`**, **`--lines=N`**\
  So many lines of the log in status, 10 without it, and none with 0.

- **`-o`**, **`--output=FORMAT`**\
  json and json-pretty have lists as JSON. Any other format of [journalctl(1)](journalctl.md) is for the log in status.

- **`-l`**, **`--full`**\
  Do not cut lines at the width of the terminal.

- **`--plain`**, **`--no-legend`**, **`--legend=BOOL`**\
  Lists without marks and trees, or without headings and counts.

- **`--timestamp=pretty|utc|unix`**\
  How to show times. With systemd also us and us+utc.

- **`--now`**\
  With enable, disable, reenable, and mask, start, restart, or stop the unit as well.

- **`--no-block`**\
  Do not wait until it is done.

- **`-f`**, **`--force`**\
  With reboot, poweroff, and halt, do not stop the services first, and given twice, do not even ask the manager. With enable, link, and others, put links in the place of links that lead elsewhere, and with edit `--full` a file in the place of a link.

- **`--root=DIR`**\
  Work on the unit files, and with Breenix also the table and init's own targets, of the system below DIR. Nothing there runs, so commands that need a manager are refused. Links there lead to places below DIR. A name stands for what it would there: a service of the table with exactly this name, then a unit file, and then the other name of a service in the table.

- **`--image=FILE`**\
  The same for the unit files of a system in a disk image, or on a disk, for root: in the partition whose type says that it is the root for this kind of machine, by the Discoverable Partitions Specification, or else in the only one of the type for Linux in general, or in a file system without partitions. The image is mounted where this command alone sees it, and is let go when the command ends, however that comes. A command that only reads changes nothing in it, and does not replay a journal. One that changes something has the image for itself.

- **`-q`**, **`--quiet`**\
  Print less. The is- commands then only have a status.

- **`--no-pager`**\
  Do not show long output with a pager. Without it, `SYSTEMD_PAGER` or PAGER names the pager, and it is less otherwise.

- **`--system`**, **`--user`**, **`--global`**\
  systemd: the manager of the system, your own one, or the unit files of all users. Breenix has only that of the system.

- **`-H`**, **`--host=[USER@]HOST`**\
  systemd: the system on another machine, over [ssh(1)](ssh.md). HOST can have a port after a colon, and the name of a container there after a slash. That machine needs systemd-stdio-bridge. Nothing is done on this one. With `--user` it is your own manager there. The shell there has to have `XDG_RUNTIME_DIR`, as after a login with pam\_systemd(8). `--global`, `--root`, edit, cat, switch-root, and a second `--force` are refused with it.

- **`-M`**, **`--machine=[USER@]NAME`**\
  systemd: the system in a container that systemd-machined(8) lists, for root. The command asks that system over its own bus, as USER there, or as root. With `--user` it is the manager of that user, which has to run already. `.host` is this system. What is refused with `--host` is refused here too.

- **`-C`**, **`--capsule=NAME`**\
  systemd: the manager of a capsule, which capsule@.service(5) describes.

- **`-r`**, **`--recursive`**\
  systemd: with list-units, list-sockets, list-timers, list-paths, and list-automounts, also the units of the containers that run here, each after the name of its container and a colon.

- **`--no-reload`**, **`--no-warn`**, **`--no-ask-password`**\
  systemd: do not have the manager read the unit files after a change, do not warn, and do not ask for a password. Breenix does none of this in any case.

- **`--runtime`**\
  Have a change last only until the next start.

- **`--preset-mode=MODE`**\
  With preset, full, or enable-only, or disable-only.

- **`--wait`**, **`-T`**, **`--show-transaction`**, **`--marked`**\
  With start, wait until the units have ended again. systemd: tell the other jobs that it brings, and with reload-or-restart take the units that are marked for it.

- **`--job-mode=MODE`**, **`--fail`**\
  What to do with jobs that are in the way, such as replace, fail, or ignore-dependencies.

- **`-s`**, **`--signal=SIGNAL`**, **`--kill-whom=WHOM`**, **`--kill-value=NUMBER`**\
  With kill, which signal, and whether to the main process, the control process, or all. `-s` list names the signals. systemd: a number to go with it.

- **`--what=RESOURCES`**\
  systemd: with clean, runtime, state, cache, logs, configuration, fdstore, or all.

- **`--reverse`**, **`--before`**, **`--after`**, **`--with-dependencies`**, **`--show-types`**\
  Other lines of list-dependencies. With `--before` and `--after`, list-jobs has the jobs that wait for one another. With `--with-dependencies`, status, cat, show, list-units, and list-unit-files take what a unit needs too. list-sockets then has the types of sockets.

- **`--drop-in=NAME`**, **`--stdin`**\
  With edit, another drop-in than override.conf, and the text from standard input.

- **`--mkdir`**, **`--read-only`**\
  systemd: see bind.

- **`--when=TIME`**, **`--message=TEXT`**, **`--no-wall`**, **`--dry-run`**\
  systemd: with reboot and its like, end the system at that time, with a reason for the users, or without telling them. The time is as in systemd.time(7), or show, cancel, or auto. `--dry-run` starts, stops, ends, and cancels nothing.

- **`-i`**, **`--check-inhibitors=auto|yes|no`**\
  systemd: whether programs that hold the system back count. `-i` is no.

- **`--reboot-argument=TEXT`**, **`--firmware-setup`**, **`--boot-loader-menu=TIME`**, **`--boot-loader-entry=NAME`**\
  systemd: what the machine does in its next start, now or with `--when`.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version. `--help` has the words of the system that it runs on.

## Commands that show

- **`status [NAME|PID]...`**\
  For each unit its state, its processes, and what it uses. With a process ID, the unit that it belongs to. Without a name, the state of the system and all the processes of units.

- **`show [NAME|JOB]...`**\
  Properties, one to a line, for programs. Without a name, those of the manager.

- **`cat NAME...`**\
  The unit files with their drop-ins, each after a comment with its path. For a service of Breenix's table, its lines there. A unit that is masked has a comment that says so.

- **`is-active`**, **`is-failed`**, **`is-enabled NAME...`**\
  Print a word for each unit. `is-failed` without a name is about the system.

- **`is-system-running`**\
  Print running, degraded if a unit has failed, or what else the system is doing. With `--wait`, wait until it has started.

- **`list-units [PATTERN]...`**\
  The units that run, have failed, or have a job, and with `--all` every one in memory. This is the command if there is none.

- **`list-unit-files [PATTERN]...`**\
  The unit files that there are, whether they start with the system, and what the vendor would have them do. On Breenix, also the services of the table.

- **`list-timers [PATTERN]...`**\
  When timers start something next, and when they last did. On Breenix the jobs of [cron(8)](cron.md) follow by the time of their next run, with the table that each is in. What cron does not write down is left out. Tables that you may not read are named on standard error.

- **`list-sockets`**, **`list-paths`**, **`list-automounts [PATTERN]...`**\
  What these units listen on, watch, or mount, and what they start.

- **`list-dependencies [NAME]...`**\
  What a unit needs and wants, as a tree. Targets show what is below them, and with `--all` every unit does. Without a name, it is default.target. `--reverse` shows what needs it, and `--before` and `--after` the order.

- **`list-jobs [PATTERN]...`**, **`cancel [JOB]...`**\
  The jobs that wait or run. Without a number, cancel ends all of them.

- **`help NAME|PID...`**\
  The manual pages that the units name.

- **`whoami [PID]...`**\
  The units that processes belong to, or that this command does.

- **`list-machines`**\
  The state of this system, and with systemd of the containers that run here. Only root can ask a container.

## Commands that change

- **`start`**, **`stop`**, **`restart`**, **`reload NAME...`**\
  Do it, and wait until it is done. Only a service that has a way to reload can be reloaded.

- **`try-restart NAME...`**\
  Restart what runs, and leave what does not.

- **`reload-or-restart`**, **`try-reload-or-restart NAME...`**\
  Reload what can, and restart another one.

- **`isolate NAME`**\
  Start this unit and what it needs, and stop everything else.

- **`kill NAME...`**\
  Send a signal to the processes, SIGTERM without `--signal`.

- **`reset-failed [NAME]...`**\
  Forget that units have failed, and how often they were started.

- **`clean`**, **`freeze`**, **`thaw NAME...`**\
  systemd: remove the cache, the runtime files, and with `--what` also other files of units that do not run. Stop all processes where they are, and let them go on.

- **`set-property NAME PROPERTY=VALUE...`**\
  systemd: change limits and other settings of a unit while it runs, and with `--runtime` only until the next start.

- **`bind NAME PATH [PATH]`**, **`mount-image NAME IMAGE [PATH [OPTIONS]]`**\
  systemd: show a file or directory of the system, or a disk image, inside a running service. `--mkdir` makes the place for it, and `--read-only` lets nobody write there.

- **`service-log-level`**, **`service-log-target NAME [VALUE]`**\
  systemd: how much a service logs, and where, if it can be asked over D-Bus.

## Commands for unit files

On Linux these also work without systemd, as in a container or a chroot: they then make the links by themselves.

- **`enable`**, **`disable`**, **`reenable NAME...`**\
  Whether a unit starts with the system. enable and reenable also take the path of a unit file, and link it. With `--now` also start or stop it. A template is enabled as the instance of its DefaultInstance=, and is not started. With disable and `--now` all of its instances that run are stopped. On Breenix the names of disabled services of the table are in `/etc/breenix/disabled`. That list is for good, so `--runtime` with one of them is refused. A link in a folder of a target that leads to `/dev/null` takes a link of the vendor's away, and does not count as enabled.

- **`mask`**, **`unmask NAME...`**\
  Have a unit not start at all, also not when another one asks for it.

- **`preset NAME...`**, **`preset-all`**\
  Enable or disable units as the files in `/etc/systemd/system-preset` and `/usr/lib/systemd/system-preset` say.

- **`link PATH...`**\
  Make a unit file from elsewhere known, without enabling it.

- **`edit NAME...`**\
  Change a unit in an editor. It opens a new drop-in, or with `--full` the whole file, with what is there now as comments. `--stdin` takes the text from standard input. It is for the unit files of this system, so it is refused with `--host`, `--machine`, and `--capsule`. The editor is the one of `SYSTEMD_EDITOR`, EDITOR, or VISUAL. Only you can read the draft. The new file keeps the owner, the group, and the rights of the one that it takes the place of. A new one, or one in the place of a link, is yours, and can be read by whoever can read the unit. When the file cannot be written, the draft stays, and its name is printed. `--full` of an instance makes a file for that instance alone.

- **`revert NAME...`**\
  Undo what edit, set-property, and mask have done, down to what the vendor has. In the folder of drop-ins only the files that end in `.conf` go, which are those that count. When there is another file in it, that one and the folder stay.

- **`add-wants`**, **`add-requires TARGET NAME...`**\
  Have a target start these units too.

- **`get-default`**, **`set-default TARGET`**\
  The target that the system starts. One that is masked is refused.

## Commands for the manager

- **`daemon-reload`**\
  Read the unit files again. On Breenix, init reads its table of services again too, and the command says what changed there. When the table cannot be read, all services stay as they are, and the status is 1.

- **`daemon-reexec`**\
  systemd: start the manager anew, and keep its units. Breenix refuses it, because init runs until the next start of the system.

- **`show-environment`**, **`set-environment`**, **`unset-environment`**, **`import-environment`**\
  systemd: the variables that units get. set-environment takes `NAME=VALUE`, and the last two take names.

- **`log-level [LEVEL]`**, **`log-target [TARGET]`**, **`service-watchdogs [BOOL]`**\
  systemd: show or set how much the manager logs, where, and whether it stops services that hang.

## Commands for the system

- **`reboot`**, **`poweroff`**, **`halt`**, **`rescue`**, **`emergency`**, **`default`**\
  Stop the services, and then restart the machine, turn it off, stop it, go to the maintenance level or to the smallest state, or come back to the usual one. [shutdown(8)](shutdown.md) can do so later, and tells the users. systemd: reboot takes a word for the boot loader. Breenix refuses it, because its init tells the boot loader nothing.

- **`kexec`**, **`soft-reboot`**, **`exit`**, **`switch-root`**\
  systemd: start another kernel or only the programs anew, end the manager with a status, or go on in another root.

- **`sleep`**, **`suspend`**, **`hibernate`**, **`hybrid-sleep`**, **`suspend-then-hibernate`**\
  systemd: have the machine sleep.

## Environment

systemd: `SYSTEMD_OFFLINE=1` works on unit files alone, and 0 asks the manager also in a chroot. `SYSTEMCTL_INSTALL_CLIENT_SIDE=1` has the links made here. `SYSTEMCTL_FORCE_BUS=1` has root ask over the system's bus. `SYSTEMD_BUS_TIMEOUT` is how long to wait for an answer. `DBUS_SYSTEM_BUS_ADDRESS`, `DBUS_SESSION_BUS_ADDRESS`, and `XDG_RUNTIME_DIR` say where the bus is, and `SYSTEMD_SSH` names another ssh. A program that runs with other rights than its caller ignores these.

The other end of the system's bus has to be root, or the account messagebus or dbus if the socket or its folder belongs to it. That of a manager's own socket has to be root or yourself. The command stops if it is somebody else. In a user namespace that has no root, as bwrap(1) makes one, the owner of the usual socket can be the user that stands for all others there. That does not go for a socket that `DBUS_SYSTEM_BUS_ADDRESS` names. In a namespace that has another root, as in a rootless container, the bus of the machine outside is refused.

## Exit status

- **`0`**\
  Success. For the is- commands, one of the units is active, has failed, or is enabled.

- **`1`**\
  An error, a command line that is refused, a unit that is not enabled, or one that has not failed.

- **`3`**\
  In status and is-active, a unit does not run. In reload, it has no reload.

- **`4`**\
  In status, is-active, is-failed, and is-enabled, there is no such unit. In start, a rule of the unit forbids it.

- **`5`**\
  There is no such unit to start, stop, restart, or reload.

- **`75`**\
  On Breenix, init is busy or does not answer. The state of a unit is then unknown.

## Limits

`--image` mounts the root alone, and no other partition of the image. One that is encrypted is refused, and so is `--image-policy`, because nothing here checks how an image is protected. Breenix can only read an ext4 with a journal, and a command that would change something there is refused. When a container is asked, status leaves out the names of its processes, and list-unit-files what the vendor would have the units do.

`--image` refuses an image that is in use: one that another program has locked, as a virtual machine does with its disk, or that a loop device shows, and a disk that is mounted, or a partition of which is. Several commands can read one at a time, also where a loop device shows it that takes no writes. When the file system was not unmounted, and its journal is to be replayed, a command can read it, and one that would change something is refused: mount it once first, or run [fsck(8)](fsck.md) on it.

Where the service manager makes the links, it decides by itself which of them it replaces.

On Breenix a unit has no control group and no figures of its memory, and a service of the table also no description, and no dependencies but the services, the network, and the random numbers that it waits for. Those lines and properties are left out.

An init of Breenix without `/run/breenix/units.sock` has only the services of its table. What needs a unit file is refused there.

## Where it works

On Linux the commands that need a manager need systemd as process 1, and say so on a system without it. They were compared with systemd 257 of Debian 13. On macOS and FreeBSD the command works on the files of another system with `--root` alone.

## Files

`/etc/systemd/system`, `/run/systemd/system`, `/usr/lib/systemd/system`, `/etc/breenix/services`, `/etc/breenix/disabled`, `/run/breenix/services`, `/run/breenix/units.sock`

## Related

[journalctl(1)](journalctl.md), [service(8)](service.md), svc(8), services(5), [shutdown(8)](shutdown.md), [crontab(1)](crontab.md)

[Manual page](../../userland/man/pages/man1/systemctl.1) · [All commands](README.md)
