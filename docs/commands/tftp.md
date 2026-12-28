<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tftp.1. Do not edit it by hand. -->

# tftp

Transfer files over TFTP.

Compared with **tftp-hpa 5.2+20240610**, the version in Debian 13, in all of its [5 test cases](../../userland/tftp/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Commands](#commands) · [Exit status](#exit-status) · [Related](#related)

## Examples

Read a file without changes to its bytes.

```sh
tftp -m binary boot.example.org -c get images/kernel kernel
```

Write a file, and show how much was sent.

```sh
tftp -v -m binary 192.0.2.7 -c put config.bin
```

## Usage

```
tftp [-4] [-6] [-v] [-m MODE] [HOST [PORT]] [-c COMMAND ...]
```

Read files from a TFTP server, or write files to it. PORT is a number or the name of a service, and 69 if it is absent. Without `-c`, tftp reads commands from standard input, one on each line of up to 4096 bytes, until quit or the end of the input.

TFTP has no passwords and no encryption. The blocks have 512 bytes.

## Options

- **`-4`**, **`-6`**\
  Use IPv4 addresses only, or IPv6 addresses only. This also holds for the command connect.

- **`-v`**\
  Say more, as after the command verbose.

- **`-m MODE`**\
  Start in this mode: binary, octet, or image for one, and ascii or netascii for the other. See the command mode.

- **`-c COMMAND ...`**\
  Run this command, and end. All words after it belong to the command.

- **`-V`**, **`--version`**\
  Show the version.

- **`--help`**\
  Show the options and the commands.

## Limits

These parts of tftp-hpa are missing:

- the commands trace and literal, and the option `-l`;
- the form HOST:FILE for a file. Such a name goes to the server as it is, as after literal there;
- several files for one get or put;
- the option `-R`, which sets the range of local ports;
- short forms of the commands, and ? with the name of a command;
- questions for words that a command lacks. Here that is an error.

The prompt shows only when the input is a terminal, and status leaves out tracing and literal. When no answer comes, tftp-hpa ends with 0 after `-c`, and this one with 1.

## Commands

- **`connect HOST [PORT]`**\
  Use this server from now on. A host can have several addresses. When no answer comes from the first one, get and put go on to the next, but the line of the command verbose names only the first.

- **`get REMOTE [LOCAL]`**\
  Read a file from the server. Without LOCAL, it gets the last part of the remote name, in the current directory. The local file is made, or emptied, before the server answers.

- **`put LOCAL [REMOTE]`**\
  Write a file to the server. Without REMOTE, it gets the last part of the local name.

- **`binary`**\
  Transfer bytes unchanged, which the protocol calls octet.

- **`ascii`**\
  Transfer text, which the protocol calls netascii: each line ends with CR LF on the network, and with LF in the files here. This is the mode at the start. It damages files that are not text.

- **`mode [MODE]`**\
  Take one of the modes of `-m`, or show which one is in use.

- **`verbose`**\
  Turn on, or off again, lines that say which address is in use, when the mode changes, which file goes where, and how many bytes went over the network and how fast.

- **`rexmt SECONDS`**\
  Send a packet again when no answer came for this long. The default is 5.

- **`timeout SECONDS`**\
  Give up when no answer to a packet came for this long. The default is 25. The time counts in whole steps of rexmt.

- **`status`**\
  Show the server, the mode, whether verbose is on, and the two times.

- **`?`**, **`help`**\
  Show the commands in short.

- **`quit`**, **`q`**\
  End.

## Exit status

0, also when the server refuses a file or a local file cannot be opened. 1 for another error in the command of `-c`, in the options, or in HOST and PORT. An error in a command from standard input shows, and the next command follows. 64 for a MODE that `-m` does not know.

## Related

[curl(1)](curl.md), [ftp(1)](ftp.md), [tftpd(8)](tftpd.md)

[Manual page](../../userland/man/pages/man1/tftp.1) · [All commands](README.md)
