<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/service.8. Do not edit it by hand. -->

# service

Control a service with the older words.

Compared with **init-system-helpers 1.69~deb13u1**, the version in Debian 13, in 4 of its [7 test cases](../../userland/service/suite).

**[Where it works](#where-it-works):** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

## Examples

```sh
service sshd status
sudo service cron restart
service --status-all
```

## Usage

```
service NAME COMMAND
service NAME --full-restart
service --status-all
```

Control a service of Breenix's init. NAME is as in [systemctl(1)](systemctl.md), which does the work and says who may do it.

- **`start`**, **`stop`**, **`restart`**, **`status`**, **`reload`**, **`try-restart`**\
  As the commands of [systemctl(1)](systemctl.md).

- **`force-reload`**\
  Reload the service if it can, and else restart it.

## Options

- **`--full-restart`**\
  Stop the service, and then start it.

- **`--status-all`**\
  List the services that init has, with + for those that run and `-` for the others.

- **`-h`**, **`--help`**, **`--version`**\
  Show the commands, or the version.

NAME takes one command and nothing after it. Debian passes more words on to a script in `/etc/init.d`, and Breenix has none, so they are an error.

## Exit status

That of [systemctl(1)](systemctl.md), 2 for a wrong command, and 1 for a wrong command to a service that is not there.

## Where it works

On a system without the init of Breenix the command says so and ends with status 1.

## Related

[systemctl(1)](systemctl.md), svc(8)

[Manual page](../../userland/man/pages/man8/service.8) · [All commands](README.md)
