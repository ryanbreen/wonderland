<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tftp.1. Do not edit it by hand. -->

# tftp

Transfer files over TFTP.

Compared with **tftp-hpa 5.2+20240610**, the version in Debian 13, in all of its [5 test cases](../../userland/tftp/suite).

> [!NOTE]
> **Limits:** Without a host, tftp-hpa asks for one before its first prompt, and this one shows the prompt. When no answer comes, tftp-hpa ends with 0 after `-c`, and this one with 1.

## Examples

Read a file without changes to its bytes.

```sh
tftp -m binary boot.example.org -c get images/kernel kernel
```

Read two files from a server that is named with the first one.

```sh
printf 'binary\nget boot.example.org:kernel kernel\nget initrd\n' | tftp
```

Write a file, and show how much was sent.

```sh
tftp -v -m binary 192.0.2.7 -c put config.bin
```

## Usage

```
tftp [-4] [-6] [-l] [-v] [-m MODE] [-R LOW:HIGH] [HOST [PORT]] [-c COMMAND ...]
```

Read files from a TFTP server, or write files to it. PORT is a number or the name of a service, and 69 if it is absent. Without `-c`, tftp reads commands from standard input, one on each line of up to 4096 bytes, until quit or the end of the input.

TFTP has no passwords and no encryption. The blocks have 512 bytes.

## Options

- **`-4`**, **`-6`**\
  Use IPv4 addresses only, or IPv6 addresses only. This also holds for the command connect.

- **`-l`**\
  Take a colon in the name of a file as it is, as after the command literal.

- **`-R LOW:HIGH`**\
  Send from the first free port of this range, for a firewall that lets only these pass.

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

## Commands

The first letters of a command are enough when no other one begins so. A command that lacks a host, a file, or a time asks for it.

- **`connect HOST [PORT]`**\
  Use this server from now on. A host can have several addresses. When no answer comes from the first one, get and put go on to the next, and the next file begins with the one that answered.

- **`get REMOTE [LOCAL]`**, **`get REMOTE REMOTE REMOTE ...`**\
  Read a file from the server. Without LOCAL, it gets the last part of the remote name, in the current directory. The local file is made, or emptied, before the server answers. With three names or more, each is a file on the server.

  REMOTE can name its server, as in boot.example.org:images/kernel, or \[2001:db8::1]:kernel for an IPv6 address. That server is then in use for the next commands too, at the port of the last connect.

- **`put LOCAL [REMOTE]`**, **`put LOCAL LOCAL ... FOLDER`**\
  Write a file to the server. Without REMOTE, it gets the last part of the local name. With three names or more, the last one is a folder on the server for all the others. REMOTE and FOLDER can name their server, as with get.

- **`literal`**\
  Take a colon in the name of a file as a part of it, and not as the end of a server's name, or do so no longer.

- **`binary`**\
  Transfer bytes unchanged, which the protocol calls octet.

- **`ascii`**\
  Transfer text, which the protocol calls netascii: each line ends with CR LF on the network, and with LF in the files here. This is the mode at the start. It damages files that are not text.

- **`mode [MODE]`**\
  Take one of the modes of `-m`, or show which one is in use.

- **`verbose`**\
  Turn on, or off again, lines that say which address is in use, when the mode changes, which file goes where, and how many bytes went over the network and how fast.

- **`trace`**\
  Show each packet that is sent or received, or stop that.

- **`rexmt SECONDS`**\
  Send a packet again when no answer came for this long. The default is 5.

- **`timeout SECONDS`**\
  Give up when no answer to a packet came for this long. The default is 25. The time counts in whole steps of rexmt.

- **`status`**\
  Show the server, the mode, whether verbose, trace, and literal are on, and the two times.

- **`? [COMMAND]`**, **`help [COMMAND]`**\
  Explain the commands in short, or one of them.

- **`quit`**, **`q`**\
  End.

## Exit status

0, also when the server refuses a file or a local file cannot be opened. 1 for another error in the command of `-c`, in the options, or in HOST and PORT. An error in a command from standard input shows, and the next command follows. 64 for a MODE that `-m` does not know.

## Related

[curl(1)](curl.md), [ftp(1)](ftp.md), [tftpd(8)](tftpd.md)

[Manual page](../../userland/man/pages/man1/tftp.1) · [All commands](README.md)
