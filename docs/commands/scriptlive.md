<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/scriptlive.1. Do not edit it by hand. -->

# scriptlive

Execute recorded terminal input.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [13 test cases](../../userland/scriptlive/suite).

## Usage

```
scriptlive [-c command] [-E mode] [-d factor] [-m seconds] -t timing (-I input
           | -B combined)
```

Run the recorded keystrokes in a new terminal. Inspect the recording first. It can execute commands with your permissions.

Use `-I` for an input log or `-B` for mixed input and output. With a mixed log, the timing file must distinguish input from output. Use `-t` or `-T` for the timing file. Divide delays by the positive factor given to `-d` and limit them with `-m`.

Use `-E` with always, never, or auto to control echo. Use `-c` for a shell command in place of an interactive shell. SHELL selects the interpreter, or `/bin/sh` when it is not set. When the file it names is missing or not executable, scriptlive looks for the last part of the name in PATH. When that fails too, it says why and ends.

[Manual page](../../userland/man/pages/man1/scriptlive.1) · [All commands](README.md)
