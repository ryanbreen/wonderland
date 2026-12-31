<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/telnetd.8. Do not edit it by hand. -->

# telnetd

Conduct a remote terminal login.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in all of its [2 test cases](../../userland/telnetd/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** These options of the original are missing, and are refused: `-E`, `-l`, `-n`, `-S`, `-U`, `-X`, and `--accept-env`. There is no authentication or encryption of the Telnet connection itself. The original writes the diagnostics of `-D` to a file instead of the client.

## Usage

```
telnetd [-h] [-a MODE] [-D[WHAT]]
```

An administrator can enable telnetd as a stream service in inetd.conf, running as root with nowait. It expects one connected socket on standard input. The system starts no Telnet listener by default.

Telnet carries passwords and session data in clear text. Use it only on a trusted network.

The server starts `/bin/login` on a pseudoterminal with the peer address for the login records. Login checks the password and the account policy, records accepted and refused logins, and starts the user's shell. Telnetd records the logout when the session ends. When the client goes, the line hangs up. That ends the shell and its jobs, and login closes the session. A login that has not ended after 15 seconds gets SIGTERM, and SIGKILL after 15 more, so the line is always free again.

## Options

- **`-a MODE`**, **`--authmode=MODE`**\
  Both none (the default) and off require verification by login. The modes user, valid, and other require the Telnet authentication extension, which is unavailable. They refuse the connection.

- **`-D[WHAT]`**, **`--debug[=WHAT]`**\
  Send diagnostics to the client. Use options for negotiation, report (the default with this flag) for negotiation and session setup, auth for the authentication method, or encr for encryption status. The netdata and ptydata modes show byte counts to protect passwords.

- **`-h`**, **`--no-hostinfo`**\
  Leave the server name off the login prompt.

- **`-?`**, **`--help`**\
  Display usage information.

- **`-V`**, **`--version`**\
  Display the program version.

## Terminal

The initial exchange allows one second for terminal type, speed, and environment replies. Only a terminal name of up to 40 safe ASCII characters can supply TERM. A window size update takes effect throughout the session. The relay uses 4096-byte reads and discards suboptions longer than 512 bytes.

## Where it works

On FreeBSD telnetd starts `/usr/bin/login`, which must be root's own.

## Related

[login(1)](login.md), [inetd(8)](inetd.md), utmp(5)

[Manual page](../../userland/man/pages/man8/telnetd.8) · [All commands](README.md)
