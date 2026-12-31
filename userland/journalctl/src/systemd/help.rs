/// What --help prints where the command speaks for systemd.
pub const HELP: &str = "\
Usage: journalctl [OPTION]... [FIELD=VALUE|PATH]...
Show the messages in the journal of systemd: those of the kernel, the output of the
services, and what programs sent to syslog and to the journal.

Which messages:
  -u, --unit=NAME          of a unit, as cron or cron.service, or of a pattern
      --user-unit=NAME     of a unit of your own manager
  -I, --invocation=RUN     of one run of the unit of -u: 0 is the last (as -I is), -1 the
                           one before, 1 the first, or an ID
  -t, --identifier=NAME    with this name before the text, which its sender chose
  -T, --exclude-identifier=NAME  without this name
  -k, --dmesg              of the kernel, since the system started
  -b, --boot[=WHICH]       since the system started, or of the start -1, -2, 1, or an ID;
                           all undoes it
  -S, --since=TIME         not older: '2026-12-29 10:00', today, '1h ago', -5min, @SECONDS
  -U, --until=TIME         not newer
  -p, --priority=LEVEL     of this level and those above: emerg, alert, crit, err,
                           warning, notice, info, debug, or 0 to 7, or a range A..B
      --facility=NAME,...  of these facilities; help lists them
  -g, --grep=PATTERN       whose text matches this pattern of Perl; with -n, the newest first
      --case-sensitive[=yes|no]  for -g, where only capitals make it so
  -n, --lines[=N]          the last N (10), the first with +N, or all
  -c, --cursor=CURSOR      from this message on
      --after-cursor=CURSOR  from the next one on
      --cursor-file=FILE   after the cursor in FILE, which then gets the last one
  FIELD=VALUE              with this value, as -o verbose has them; + means or
  PATH                     of this program, or of the kernel about this device

How to show them:
  -o, --output=FORMAT      short, short-full, short-iso, short-iso-precise, short-precise,
                           short-monotonic, short-delta, short-unix, verbose, export, json,
                           json-pretty, json-sse, json-seq, cat, or with-unit
      --output-fields=NAME,...  only these fields in verbose, export, json, and cat
  -x, --catalog            with explanations, for the messages that have one
  -r, --reverse            the newest first
  -f, --follow             wait for more
      --no-tail            all lines with -f, and not the last 10
  -e, --pager-end          begin at the end in the pager
  -a, --all                long texts and control characters too
  -l, --full               do not cut lines, as is usual; --no-full cuts them
      --truncate-newline   only the first line of each message
      --show-cursor        the cursor of the last message
      --utc                times in UTC
      --no-hostname        no name of the host
  -q, --quiet              fewer messages of its own
      --no-pager           no pager

Instead:
      --list-boots         the starts of the system that the journal knows
      --list-invocations   the runs of the unit of -u
      --list-namespaces    the namespaces that have a journal
  -N, --fields             the fields there are
  -F, --field=NAME         the values of a field
      --disk-usage         the size of the files
      --header             what the files say of themselves
      --verify             check that the files are whole
      --list-catalog, --dump-catalog [ID]...  the explanations
      --update-catalog     does nothing: the files of the explanations are read themselves

Ask journald:
      --sync               write all messages to the disk
      --flush              move the journal from /run to /var; --relinquish-var goes back,
                           and --smart-relinquish-var if /var is another disk
      --rotate             begin new files

Remove old files, which can go with --rotate:
      --vacuum-size=SIZE   until they take no more than this, as 500M
      --vacuum-files=N     until there are no more than this
      --vacuum-time=TIME   those that began earlier, as 2weeks

Which journal:
      --system, --user     the system's, or your own
  -m, --merge              also what came from other systems
      --namespace=NAME     that of a namespace; +NAME with the usual one, and '*' all
  -D, --directory=DIR      the files in this folder
  -i, --file=PATTERN       these files
      --root=DIR           the journal of the system below DIR
      --image=FILE         the same in a disk image, which only root can mount
  -M, --machine=NAME       that of a container, for root
  -h, --help
      --version

Refused:
      --setup-keys, --interval=TIME, --force, --verify-key=KEY  no seals
      --image-policy=TEXT  nothing here checks how an image is protected
";
