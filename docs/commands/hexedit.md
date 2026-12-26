<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hexedit.1. Do not edit it by hand. -->

# hexedit

Edit bytes in a file or a device.

Compared with **hexedit 1.6**, the version in Debian 13, in 10 of its [12 test cases](../../userland/hexedit/suite).

> [!NOTE]
> **What's missing:** Marking, copying, and pasting bytes, colors, and the help screen.
>
> **Limits:** The options `-s` (`--sector`) and `--color` are refused. There is no F1 for help and no F3 to open another file. Bytes cannot be marked, copied, pasted, or filled, and a file cannot be cut short, as Esc T does in the original.

## Usage

```
hexedit [-m] [-l N] FILE
```

Use the arrows to move and Tab to switch between hexadecimal and text. Left and Right move by one hexadecimal digit, or by one byte in the text. At the first digit of the file, Left goes to the second one, as in the original. Type a hexadecimal digit to change the one at the cursor. Up, Down, Page Up, and Page Down do not move past either end of the file. \< goes to the start of the file and > to its end. To write one of them, or a /, as text, press `Ctrl-Q` first. Digits or text typed at the end make the file longer.  Use / to search forward, and `Ctrl-R` to search backward, which goes to the last byte of a match. The prompt holds what was sought before, for Enter to take again. Hexadecimal digits can have blanks between them. In the prompt, Tab changes the input format. Any key stops a long search. Enter asks for a hexadecimal position to go to.

F2 writes modified bytes to the open file. `Ctrl-X` prompts before leaving with pending edits. `Ctrl-C` discards unsaved edits.

The file is read a piece at a time, so it can be larger than memory, and it can be a device that allows reads at a position, such as `/dev/zero`. Only the edits stay in memory until they are written. A device cannot grow. The bottom line omits the size of a device that does not report one.

## Options

- **`-l N`**, **`--linelength N`**\
  Show N bytes in a row. If they do not fit, the command fails. A terminal that is made too narrow for them later shows as many as fit instead.

- **`-m`**, **`--maximize`**\
  Show as many groups of four bytes in a row as fit. That is so without an option too.

## Related

[hexdump(1)](hexdump.md), [xxd(1)](xxd.md)

[Manual page](../../userland/man/pages/man1/hexedit.1) · [All commands](README.md)
