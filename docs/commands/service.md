<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/service.8. Do not edit it by hand. -->

# service

Control a service with the older words.

Compared with **init-system-helpers 1.69~deb13u1**, the version in Debian 13, in 4 of its [7 test cases](../../userland/service/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

## Examples

```sh
service ssh status
sudo service cron restart
service --status-all
```

## Usage

```
service NAME COMMAND [WORD]...
service NAME --full-restart
service --status-all
```

Control a service. NAME is as in [systemctl(1)](systemctl.md), or a script in `/etc/init.d` on Linux. It is a name, and no path.

Where systemd or the init of Breenix runs, the commands below go to [systemctl(1)](systemctl.md), which says who may do it. With systemd, a script also gets reload if its unit cannot do that, and every other command. Without either, as in a container, a script gets all commands. It starts in the root directory, with nothing of the environment but LANG, LANGUAGE, the `LC_` variables, PATH, and TERM.

- **`start`**, **`stop`**, **`restart`**, **`status`**, **`reload`**, **`try-restart`**\
  As the commands of [systemctl(1)](systemctl.md). On Linux, reload does not wait for the result while the system starts or has failed units.

- **`force-reload`**\
  Reload the service if it can, and else restart it.

## Options

- **`--full-restart`**\
  Stop the service, and then start it.

- **`--status-all`**\
  On Linux, ask every script in `/etc/init.d` for its status, and print + if it runs, `-` if not, and, on standard error, ? if the script does not know that command. On Breenix, list the services that init has, with + for those that run and `-` for the others.

- **`-h`**, **`--help`**, **`--version`**\
  Show the commands, or the version.

Every WORD goes to the script as it is. A service of systemd or Breenix takes none: systemd's leaves them out, and Breenix refuses them.

## Exit status

That of [systemctl(1)](systemctl.md) or of the script, 1 for a service that is not there, and on Breenix 2 for a wrong command.

## Where it works

On macOS and FreeBSD the command says that it has nothing to control, and ends with status 1.

## Related

[systemctl(1)](systemctl.md), svc(8)

[Manual page](../../userland/man/pages/man8/service.8) · [All commands](README.md)
