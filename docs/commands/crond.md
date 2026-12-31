<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/crond.8. Do not edit it by hand. -->

# crond

Run scheduled commands.

Compared with **cron 3.0pl1** in 1 of its [2 test cases](../../userland/crond/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
crond [-fn] [-cipPs] [-m COMMAND] [-L MASK] [-x WORDS]
crond --spool DIR [-f] [--once]
```

Run `@reboot` entries at startup and check the tables at minute boundaries. The tables are the personal ones in `/var/spool/cron/crontabs`, `/etc/crontab`, and the files in `/etc/cron.d`. Each command runs as the account that its table or its line names. [cron(8)](cron.md) has the details, also of the rules of [pam.d(5)](pam.d.5.md), which are those of the service cron, and of what a full disk changes.

The options and the tables are those of cronie. A line with a mistake is left out, the log names it, and the other lines run. A field can be A\~B, for a value between the two that stays the same while the daemon runs and the line is where it was, and that differs from table to table. `RANDOM_DELAY=N` in a table starts its commands up to N minutes late, by a share that the daemon picks when it begins. A minus sign before a line of root's keeps the command out of the log. PATH is `/usr/bin:/bin:/usr/sbin:/sbin` at first, and USER is the name of the account, as LOGNAME is, whatever the table says.

In `/etc/cron.d` every name counts but one that starts with a period or a number sign, that ends with a tilde, `.rpmsave`, `.rpmorig`, `.rpmnew`, `.dpkg-old`, `.dpkg-dist`, `.dpkg-new`, `.dpkg-tmp`, `.dpkg-bak`, `.dpkg-backup`, or `.dpkg-remove`. The log names each file that is left out so, and each that is read although [cron(8)](cron.md) leaves it out, such as one with a dot in its name. It does that once.

What a command prints is mailed through `/usr/sbin/sendmail` to MAILTO, or to the account, and an empty MAILTO sends nothing. MAILTO and MAILFROM can name variables, as in cron-\$USER@example.org. Without sendmail the output goes to the log.

## Options

- **`-f`**, **`-n`**\
  Stay in the foreground.

- **`-s`**\
  Log each line that a command prints, as CMDOUT, and send no mail.

- **`-m COMMAND`**\
  Give each mail to this shell command on standard input, with its header. It runs as the account of the job. The word off sends nothing.

- **`-p`**\
  Take tables of any owner, mode, and kind. Whoever can write to such a file decides what runs. Without `-p` a table belongs to root or to its account, has one link, and is mode 0644 at most.

- **`-P`**\
  Inherit PATH instead of starting with the usual one.

- **`-c`**\
  Run the personal tables only on the host that the first line of `/var/spool/cron/crontabs/.cron.hostname` names, for hosts that share the folder. The file belongs to root. System tables run on every host.

- **`-i`**\
  Use polling, the native mode: the tables are looked at every minute, and a hangup signal changes nothing.

- **`-L MASK`**\
  Log the sum of 1 for starts, 2 for completions, 4 for failures, and 8 for process IDs. The default is 3.

- **`-x WORDS`**\
  Stay in the foreground, and print the messages of the log on standard error too. WORDS is a list with commas. sch adds each minute, proc the workers, load the number of entries of each table that is read, and pars their commands. With test the log says which commands would run, and nothing else happens: no command and no mailer runs, no PAM session opens, no `@reboot` entry counts as started, and no file changes. That holds with every other option, and also while another crond runs. ext, misc, and bit add nothing.

- **`--spool DIR`**\
  Read the private file DIR/crontab as the invoking account, and nothing else. In the background, a relative DIR keeps the daemon in the folder it was started in, and an absolute one lets it move to /.

- **`--once`**\
  With `--spool`, run only the startup entries, forward their output, and exit.

## Where it works

On macOS put system tables into `/etc/cron.d`. [cron(8)](cron.md) says more under [Where it works](#where-it-works).

On FreeBSD the personal tables are in `/var/cron/tabs`, which the system's own cron runs too, so only one of the two should run.

## Related

[cron(8)](cron.md), [cronnext(1)](cronnext.md), [crontab(1)](crontab.md)

[Manual page](../../userland/man/pages/man8/crond.8) · [All commands](README.md)
