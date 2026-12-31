<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/crond.8. Do not edit it by hand. -->

# crond

Run scheduled commands.

Compared with **cron 3.0pl1** in 1 of its [2 test cases](../../userland/crond/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** Some options of cronie's, such as `-n`, `-s`, `-m`, and `-p`.

## Usage

```
crond [-f] [-L MASK] [-c DIR] [--once]
```

Run `@reboot` entries at startup and check the tables at minute boundaries. The tables are the personal ones in `/var/spool/cron/crontabs`, `/etc/crontab`, and the files in `/etc/cron.d`. Each command runs as the account that its table or its line names. [cron(8)](cron.md) has the details, also of the rules of [pam.d(5)](pam.d.5.md), which are those of the service cron, and of what a full disk changes. `-f` leaves the daemon in the foreground.

`-L` takes a sum of 1 for starts, 2 for completions, 4 for failures, and 8 for process IDs. The default is 1.

`-c` DIR reads the private file DIR/crontab as the invoking account. In the background, a relative DIR keeps the daemon in the folder it was started in, and an absolute one lets it move to /. `--once` with `-c` runs only the startup entries, forwards output, and exits.

## Where it works

On macOS put system tables into `/etc/cron.d`. [cron(8)](cron.md) says more under [Where it works](#where-it-works).

On FreeBSD the personal tables are in `/var/cron/tabs`, which the system's own cron runs too, so only one of the two should run.

## Related

[cron(8)](cron.md), [crontab(1)](crontab.md)

[Manual page](../../userland/man/pages/man8/crond.8) · [All commands](README.md)
