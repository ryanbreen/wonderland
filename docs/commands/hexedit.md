<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hexedit.1. Do not edit it by hand. -->

# hexedit

Edit bytes in a file or a device.

Compared with **hexedit 1.6**, the version in Debian 13, in 14 of its [17 test cases](../../userland/hexedit/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Blank the first 16 bytes of a file: F9 sets the mark, End goes to the end of the row, F12 asks for the byte, F2 saves, and F10 leaves.

hexedit image.bin

## Usage

```
hexedit [-s] [-m] [-l N] [--color] [FILE]
```

Use the arrows to move and Tab to switch between hexadecimal and text. F1 shows the keys. Left and Right move by one hexadecimal digit, or by one byte in the text. At the first digit of the file, Left goes to the second one, as in the original. Type a hexadecimal digit to change the one at the cursor. Bytes that are not saved yet are bold. Without FILE, the command asks for its name.

Digits or text typed at the end make the file longer. In the text, \<, >, and / are keys too, and `Ctrl-Q` before one of them enters it as a byte. Among the hexadecimal digits, `Ctrl-Q` does nothing, and only a digit counts after it.

The file is read a piece at a time, so it can be larger than memory, and it can be a device that allows reads at a position, such as `/dev/zero`. Only the edits stay in memory until they are written. A device cannot grow. The bottom line omits the size of a device that does not report one.

### Keys

A key after Esc can also be typed with Alt.

- **`Arrows`**, **`Ctrl-F`**, **`Ctrl-B`**, **`Ctrl-N`**, **`Ctrl-P`**\
  Move. After Esc, or with Ctrl and an arrow, move four times, unless that would pass the start or the end of the file.

- **`Home`**, **`Ctrl-A`**, **`End`**, **`Ctrl-E`**\
  Go to the start or the end of the row.

- **`Page Up`**, **`Esc V`**, **`F5`**, **`Page Down`**, **`Ctrl-V`**, **`F6`**\
  Move by a page.

- **`<`**, **`>`**\
  Go to the start or the end of the file.

- **`Enter`**, **`Ctrl-G`**, **`F4`**\
  Go to a position, which is hexadecimal. With `-s`, Enter goes to a sector by its number.

- **`Esc L`**\
  Show the page that starts at the cursor.

- **`Ctrl-L`**\
  Draw the screen again.

- **`/`**, **`Ctrl-S`**, **`Ctrl-R`**\
  Search forward, or backward with `Ctrl-R`, which goes to the last byte of a match. The prompt holds what was sought before, for Enter to take again. Hexadecimal digits can have blanks between them. In the prompt, Tab changes the format. Any key stops a long search.

- **`Ctrl-Space`**, **`F9`**\
  Set the mark at the cursor, or take it away. The region is from the mark to the cursor, with the bytes at both ends.

- **`Esc W`**, **`Delete`**, **`F7`**\
  Copy the region.

- **`Ctrl-Y`**, **`Insert`**, **`F8`**\
  Write the copied bytes over those from the cursor on. They can go past the end of the file, and into another file that F3 opened.

- **`Esc Y`**, **`F11`**\
  Write the copied bytes to a file of their own. A file that exists keeps its owner and its permissions, and after an error it is as it was. When there is no memory for the bytes that it would lose, it is refused, and nothing is written.

- **`Esc I`**, **`F12`**\
  Fill the region with hexadecimal digits, or with text in the text, again and again up to its end. One digit alone is a byte.

- **`Esc T`**\
  End the file at the cursor. After a yes, that is done at once and cannot be undone.

- **`Backspace`**, **`Ctrl-U`**\
  Undo the byte before the cursor, or everything that is not saved.

- **`F2`**, **`Ctrl-W`**\
  Write the changed bytes to the file. After an error, such as a full disk, the file is as it was, and the edits stay.

- **`F3`**, **`Ctrl-O`**\
  Open another file. The copied bytes stay.

- **`Ctrl-X`**, **`F10`**, **`Ctrl-C`**\
  Leave. `Ctrl-X` and F10 ask first when something is not saved, and `Ctrl-C` does not.

## Options

- **`--color`**\
  Show NUL bytes in red, other control characters in green, and bytes over 126 in blue.

- **`-l N`**, **`--linelength N`**\
  Show N bytes in a row. If they do not fit, the command fails. A terminal that is made too narrow for them later shows as many as fit instead.

- **`-m`**, **`--maximize`**\
  Show as many groups of four bytes in a row as fit. That is so without an option too.

- **`-s`**, **`--sector`**\
  Show 16 bytes in a row and one sector of 512 bytes at a time, or half of one, and so on, on a screen with fewer rows. The bottom line names the sector. The option `-l` has no effect then.

## Limits

F1 shows a list of the keys, and the original its manual page. A region that is copied or filled can have at most 256 MiB, since it is in memory. The copied bytes cannot replace the file that is on the screen.

Escape ends a question without an answer, and the original takes it as text. `Ctrl-C` at a question leaves hexedit without saving, and the original stays. Ctrl and an arrow, as xterm sends them, are no key to the original, which takes the last letter for a digit or text.

## Related

[hexdump(1)](hexdump.md), [xxd(1)](xxd.md)

[Manual page](../../userland/man/pages/man1/hexedit.1) · [All commands](README.md)
