<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sftp-server.8. Do not edit it by hand. -->

# sftp-server

Serve files over SFTP.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [2 test cases](../../userland/sftp-server/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This program has had no outside audit. `-R`, `-P`, and `-p` limit SFTP alone: someone who can also run commands over SSH is not held by them. ForceCommand internal-sftp in [sshd\_config(5)](sshd_config.5.md) keeps users to SFTP.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Files](#files) · [Exit status](#exit-status) · [Related](#related)

## Examples

A line for `/etc/ssh/sshd_config` that lets clients read, but not write, and logs what they read:

```
Subsystem sftp internal-sftp -R -l INFO
```

Look at a folder of this computer with sftp, and see each request:

```sh
sftp -D "/usr/lib/openssh/sftp-server -e -l VERBOSE"
```

## Usage

```
sftp-server [-eR] [-d FOLDER] [-f FACILITY] [-l LEVEL]
[-P REQUESTS] [-p REQUESTS] [-u MASK]
sftp-server -Q requests
```

sftp-server lets a client list, read, write, and remove files with the SFTP protocol, version 3, on its standard input and output. It has the rights of the user who runs it, and begins in the current folder. [sshd(8)](sshd.md) starts it for [sftp(1)](sftp.md), [scp(1)](scp.md), and other clients, once a user has logged in. Nobody needs to start it by hand.

The sshd of Wonderland has the same server built in. It starts that one, with the same options, for a Subsystem line in [sshd\_config(5)](sshd_config.5.md) that names internal-sftp, or a program called sftp-server that is not there. This program is for other SSH servers, and for `sftp -D` , which talks to it without a network.

## Options

- **`-d FOLDER`**\
  Begin in FOLDER, and not in the home folder. %u in it stands for the name of the user, %d for the home folder, and %% for a percent sign. If the folder is not there, the session begins in the current one.

- **`-R`**\
  Change nothing: refuse to open files for writing, and refuse each request that would change a file, a name, or an attribute.

- **`-P REQUESTS`**\
  Refuse these requests, with commas between them. `-Q` requests lists the names. `-P`, and `-p` too, can be given only once.

- **`-p REQUESTS`**\
  Refuse all requests but these. `-P` counts first. Clients make requests that nobody typed: sftp, for one, needs realpath to begin at all.

- **`-Q requests`**\
  List the names of the requests, and end.

- **`-u MASK`**\
  The rights that new files and folders do not get, in octal, in place of the user's own mask.

- **`-l LEVEL`**\
  What goes into the log. ERROR is usual. QUIET and FATAL are less. INFO adds a line for each session, for each file and folder that is opened, closed, changed, or removed, and for each request that failed. VERBOSE adds those that only look, and those that `-P`, `-p`, and `-R` refuse. DEBUG, DEBUG1, DEBUG2, and DEBUG3 mean the same as VERBOSE.

- **`-f FACILITY`**\
  What the system's log files the lines under: AUTH, which is usual, DAEMON, USER, or LOCAL0 to LOCAL7.

- **`-e`**\
  Write the log to standard error, and not to the system's log. sshd throws away what a subsystem writes there.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Limits

It differs from the original here:

- An unknown name after `-P` or `-p` is an error. The original ignores it, and a request that was misspelled stays allowed.
- DEBUG shows no more than VERBOSE. The original shows the numbers of requests and handles too.
- A request that this server does not know gets an answer that says so. The original ends the session for some.
- Control characters in the names of the log are shown as octal numbers, so that a name adds no line to it.
- The system's log has the lines of internal-sftp in [sshd(8)](sshd.md) under the name sftp-server. The original has them under internal-sftp.

## Files

- **`/dev/log`**\
  The socket of the system's log. With ChrootDirectory in [sshd\_config(5)](sshd_config.5.md), the log needs this socket in the folder of the session.

## Exit status

0 when the client ended the session, 1 for a wrong option, and 255 when what came was not SFTP, for a wrong `-u` or `-d`, and for a second `-P` or `-p`.

## Related

[sftp(1)](sftp.md), [scp(1)](scp.md), [ssh(1)](ssh.md), [sshd(8)](sshd.md), [sshd\_config(5)](sshd_config.5.md)

The protocol is that of draft-ietf-secsh-filexfer-02.

[Manual page](../../userland/man/pages/man8/sftp-server.8) · [All commands](README.md)
