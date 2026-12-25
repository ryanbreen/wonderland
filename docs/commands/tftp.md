<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tftp.1. Do not edit it by hand. -->

# tftp

Transfer files over TFTP.

Compared with **tftp-hpa 5.2+20240610**, the version in Debian 13, in all of its [5 test cases](../../userland/tftp/suite).

## Usage

```
tftp [-m MODE] [HOST [PORT]] [-c COMMAND ...]
```

Use `-m` binary for unchanged bytes or `-m` ascii for network text. Enter get REMOTE \[LOCAL] or put LOCAL \[REMOTE] at the prompt or after `-c`. Use connect HOST \[PORT] to change the peer and quit to finish. Interactive lines are limited to 4096 bytes. Transfers use 512-byte data blocks.

[Manual page](../../userland/man/pages/man1/tftp.1) · [All commands](README.md)
