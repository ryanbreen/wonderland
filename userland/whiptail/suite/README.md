# whiptail cases

The reference is whiptail 0.52.25 of Debian 13. Every case that a terminal shows was captured from it on a
pseudoterminal, with the colors of each cell, by `tools/bcapture`. The answer and the exit status are in each case.

A case waits until the text and the cursor are where the reference had them, sends the next keys, and records the whole
screen. The fixture `files` has a text and a file with colors.

| Cases | What they hold |
| --- | --- |
| `msgbox*`, `yesno*`, `infobox`, `ok-button`, `top-left`, `clear` | Messages and questions, their sizes, and their buttons, with wide characters, long words, and other terminals |
| `inputbox*`, `passwordbox` | A line of text |
| `menu*`, `checklist*`, `radiolist`, `quotes` | Lists, how they scroll, and the quotes of their answers |
| `textbox`, `gauge` | A file, and a bar that follows standard input |
| `colors`, `colors-file` | Other colors, from a variable and from a file |
| `small`, `size` | Terminals of other sizes |
| `help`, `version`, `says-*` | Our own words and exit statuses, but for `says-option`, which is the reference's |

`tests/terminal.py` runs the program on a terminal of its own, for signals, answers in files, what must not reach the
terminal, a gauge whose input comes slowly, new sizes, and numbers that are far out of range. What differs from the
reference on purpose is under NOTES and LIMITS in [whiptail(1)](../../../docs/commands/whiptail.md), and no case has it.
