<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/inetd.8. Do not edit it by hand. -->

# inetd

Dispatch configured services on incoming socket activity.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in all of its [2 test cases](../../userland/inetd/suite).

> [!NOTE]
> **Limits:** At most 256 service endpoints and 256 concurrent children per endpoint. Configuration input is limited to one MiB in total.
>
> These options of the original are missing, and are refused: `-p`, `-R`, `--environment`, `--foreground`, and `--resolve`.

## Usage

```
inetd [-d] [--once] [configuration...]
```

Read the named files and directories, or `/etc/inetd.conf` and `/etc/inetd.d` by default. Listen only on the configured sockets. The system does not start inetd automatically.

For a stream service with nowait, accept a connection before launching the service. For a wait service, give the service the listening socket and suspend dispatch on that socket until the child exits. The socket supplies standard input, output, and error. The child assumes the configured identity before executing the program.

Send SIGHUP to reload the configuration. At startup and on reload, skip malformed entries, unknown accounts or groups, and unavailable sockets. Report these errors and child dispatch failures to syslog. If the configuration cannot be read, keep the previous configuration.

## Options

- **`-d`**, **`--debug`**\
  Stay in the foreground and print each bound address on standard error.

- **`--once`**\
  Stay in the foreground, dispatch one request, wait for its child, and exit.

- **`-?`**, **`--help`**\
  Show usage information.

- **`-V`**, **`--version`**\
  Show the package version.

## Related

[inetd.conf(5)](inetd.conf.5.md), [ftpd(8)](ftpd.md), [telnetd(8)](telnetd.md), and [tftpd(8)](tftpd.md)

[Manual page](../../userland/man/pages/man8/inetd.8) · [All commands](README.md)
