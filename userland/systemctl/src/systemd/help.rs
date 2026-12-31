/// What --help prints where the command speaks for systemd.
pub const HELP: &str = "\
Usage: systemctl [OPTION]... [COMMAND] [NAME]...
Show and control the units of systemd, over D-Bus or in the files of a system
that does not run. NAME is a unit, as cron or cron.service. A PATTERN also finds
loaded units with *, ?, and [...]. Quote it.

See units:
  status [PATTERN|PID]...  the state, the processes, and what the units use
  show [PATTERN|JOB]...    properties, one to a line, or those of the manager
  cat PATTERN...           the unit files with their drop-ins
  help PATTERN|PID...      the manual pages that the units name
  is-active, is-failed PATTERN...
  list-units [PATTERN]...  the units in memory, as without a command
  list-sockets, list-timers, list-paths, list-automounts [PATTERN]...
  list-dependencies [UNIT]...  what a unit needs, as a tree
  whoami [PID]...          the units that processes belong to

Change units:
  start, stop, restart, try-restart, reload PATTERN...
  reload-or-restart, try-reload-or-restart PATTERN...
  isolate UNIT             start it, and stop everything else
  kill, clean, freeze, thaw PATTERN...
  reset-failed [PATTERN]...
  set-property UNIT NAME=VALUE...
  bind UNIT PATH [PATH]    show a file of the system in a running service
  mount-image UNIT PATH [PATH [OPTIONS]]
  service-log-level, service-log-target SERVICE [VALUE]

Unit files:
  list-unit-files [PATTERN]...
  enable, reenable, link NAME|PATH...
  disable, preset, mask, unmask, revert, is-enabled NAME...
  preset-all
  add-wants, add-requires TARGET NAME...
  edit NAME...
  get-default, set-default TARGET

The manager:
  daemon-reload, daemon-reexec
  list-jobs [PATTERN]..., cancel [JOB]...
  list-machines, is-system-running
  show-environment, set-environment NAME=VALUE..., unset-environment NAME...
  import-environment NAME...
  log-level [LEVEL], log-target [TARGET], service-watchdogs [BOOL]

The system:
  default, rescue, emergency, halt, poweroff, reboot, kexec, soft-reboot
  sleep, suspend, hibernate, hybrid-sleep, suspend-then-hibernate
  exit [STATUS], switch-root [ROOT [INIT]]

Which system, and which units:
      --system             the manager of the system
      --user               your own manager
      --global             the unit files of all users
  -H, --host=[USER@]HOST   over ssh(1)
  -M, --machine=[USER@]NAME  in a container that systemd-machined(8) knows
  -C, --capsule=NAME       the manager of a capsule, capsule@.service(5)
  -r, --recursive          with the lists, also the units of the containers
      --root=DIR           the unit files below DIR, without a manager
      --image=FILE         the same in a disk image, which only root can mount
  -t, --type=TYPE          only units of this type, or in this state of loading
      --state=STATE        only units in this state; --failed is --state=failed
  -a, --all                also units that are not active, and empty properties
      --with-dependencies  with status, cat, show, list-units, and list-unit-files:
                           also what the units need
      --reverse, --before, --after  other lines of list-dependencies, and with
                           list-jobs also the jobs that wait for one another

The output:
  -p, --property=NAME      only these properties, and -P NAME only the values
      --value              no names before the values
      --show-types         the types of sockets
  -n, --lines=N            lines of the log in status, and not 10
  -o, --output=FORMAT      json or json-pretty for lists
  -l, --full               do not cut lines; with edit, the whole unit file
      --plain              no marks, and no tree
      --no-legend          no headings and no counts; --legend=yes or no
      --timestamp=FORMAT   pretty, utc, unix, us, or us+utc
      --no-pager           no pager
  -q, --quiet              fewer messages
      --no-warn            no warnings

How to do it:
      --now                with enable, disable, mask, and reenable: also start,
                           stop, or restart the units
      --runtime            until the next start of the system
  -f, --force              put links in the place of others; end the system without
                           stopping units, and twice without the manager
      --preset-mode=MODE   full, enable-only, or disable-only
      --no-reload          the manager does not read the files again
      --no-block           do not wait for the jobs
      --wait               wait until started units have ended
      --job-mode=MODE      what to do with jobs that are waiting; --fail is fail
  -T, --show-transaction   tell all jobs that this one brings
      --marked             restart or reload the units that are marked for it
  -s, --signal=SIGNAL      what kill sends; -s list has them all
      --kill-whom=WHOM     main, control, all, cgroup, and with -fail at the end
      --kill-value=NUMBER  a number to go with a real-time signal
      --what=RESOURCES     what clean removes
      --drop-in=NAME       with edit, another name than override.conf
      --stdin              with edit, take the text from the standard input
      --mkdir, --read-only  with bind and mount-image
      --no-ask-password    never ask for a password
      --dry-run            do not start or stop anything, nor end the system
      --when=TIME          end the system then; show, cancel, or auto
      --message=TEXT       why the system ends, for its users
      --no-wall            do not tell the users
      --check-inhibitors=WHEN  auto, yes, or no, which -i stands for
      --reboot-argument=TEXT, --firmware-setup, --boot-loader-menu=TIME,
      --boot-loader-entry=NAME  what the next start does
  -h, --help
      --version

Refused, for nothing here checks how an image is protected:
      --image-policy=TEXT
";
