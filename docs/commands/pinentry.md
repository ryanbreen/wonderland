<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pinentry.1. Do not edit it by hand. -->

# pinentry

Ask for a passphrase on a terminal for another program.

Not compared with an original yet. It has [2 test cases](../../userland/pinentry/suite).

> [!NOTE]
> **Limits:**
>
> - There are no windows, neither on a display nor drawn with lines on a terminal.
> - No passphrase goes to or comes from another store, such as the one of a desktop.
> - After SIGKILL, which no program can answer, the terminal stays without echo, unless [gpg-agent(1)](gpg-agent.md) started pinentry and puts it back. The command `stty sane` helps there.

## Examples

Ask for a passphrase in a script. The answer is in the line that begins with D.

```
terminal=$(tty)
printf '%s\n' 'SETDESC The disk of the archive' \
    'SETPROMPT Passphrase:' GETPIN |
    gpg-connect-agent --exec pinentry --ttyname "$terminal"
```

## Usage

```
pinentry [option]...
```

pinentry asks you for a passphrase, or for a yes or no, when a program such as [gpg-agent(1)](gpg-agent.md) needs it. You rarely start it yourself. The other program writes commands to its standard input, such as SETDESC with a text and GETPIN, and reads the answers from its standard output.

The question comes on the terminal that the other program names with OPTION ttyname, or else on that of `--ttyname`. Without a terminal nothing is asked, and the answer is that you gave up. gpg passes on `GPG_TTY`, so set that in the start file of your shell:

```
export GPG_TTY=$(tty)
```

Nothing is shown as you type. Enter ends the passphrase, Backspace takes away one character, `Ctrl-U` takes away all, and `Ctrl-C` gives up. A question with a choice underlines a letter in each answer, and no two answers have the same one. Control characters in the text of a question are left out, so that it cannot change what the terminal shows.

The passphrase is in no file, message, or argument, and its memory is overwritten afterwards. There is no core dump of this program, and on Linux and Breenix no other process of yours can read its memory. The terminal is as it was before when it ends, also after a signal, or when the other program goes away.

## Options

- **`-T`**, **`--ttyname file`**\
  Ask on this terminal, unless a command names another one.

- **`-o`**, **`--timeout seconds`**\
  Give up after this time without an answer.

- **`--help`**, **`--version`**\
  Show a summary, or the version.

These are for windows, and have no effect here: `-a`, `--ttyalert`, `-c`, `--colors`, `-C`, `--lc-ctype`, `-d`, `--debug`, `-D`, `--display`, `-g`, `--no-global-grab`, `-M`, `--lc-messages`, `-N`, `--ttytype`, `-W`, and `--parent-wid`.

## Commands

Texts have %0A for a new line and %25 for a percent sign. An underscore in the text of a button stands in front of its letter. If another button has that letter, or there is no underscore, the next free letter or digit of the text counts, or else one that is put in front of it.

- **`SETTITLE`**, **`SETDESC`**, **`SETPROMPT`**, **`SETERROR`**\
  The title, the text of the question, the word in front of the answer, and what was wrong with the last one.

- **`SETOK`**, **`SETNOTOK`**, **`SETCANCEL`**\
  The texts of the buttons.

- **`SETREPEAT`**, **`SETREPEATERROR`**\
  Ask twice, with this in front of the second time, and say this if the two differ.

- **`SETTIMEOUT seconds`**\
  Give up after this time.

- **`GETPIN`**\
  Ask for a passphrase.

- **`CONFIRM [--one-button]`**, **`MESSAGE`**\
  Ask for a yes, or show a text until a key is typed.

- **`OPTION name[=value]`**\
  Set the terminal (ttyname) or the usual texts of the buttons (default-ok, default-cancel, default-prompt). Other names are for windows.

- **`GETINFO what`**\
  Tell the version, the pid, the flavor, or the ttyinfo.

- **`RESET`**, **`NOP`**, **`HELP`**, **`BYE`**\
  Forget all texts, do nothing, list the commands, or end.

SETKEYINFO, SETQUALITYBAR, SETGENPIN, and SETREPEATOK are accepted, and a terminal shows nothing for them.

## Exit status

0 when the other program ended the talk, also if a question was not answered, and 1 when standard input or output fails.

## Related

[gpg-agent(1)](gpg-agent.md), [gpg-connect-agent(1)](gpg-connect-agent.md), [gpg(1)](gpg.md)

The protocol is that of the manual "Pinentry", in its chapter about the protocol.

[Manual page](../../userland/man/pages/man1/pinentry.1) · [All commands](README.md)
