# dialog cases

The reference is dialog 1.3-20250116 of Debian 13. Every case that a terminal shows was captured from it on a
pseudoterminal, with the colors of each cell, by `tools/bcapture`. The answer and the exit status are in each case.

A case waits until the text and the cursor are where the reference had them, sends the next keys, and records the whole
screen. The fixture `files` has texts, a file with a color for each part, and a folder for the lists of files. No case
depends on the clock: the dates and times are given.

| Cases | What they hold |
| --- | --- |
| `msgbox*`, `yesno*`, `infobox*` | Messages and questions, their sizes, and their buttons, with wide characters, long words, and other terminals |
| `hline` to `no-ok-no-cancel` | The frame, the shadow, the place, and which buttons there are |
| `blanks*`, `colors*` | What happens to blanks, tabs, and line feeds, and the colors in a text |
| `inputbox*`, `passwordbox*`, `max-input` | A line of text |
| `menu*`, `checklist*`, `radiolist`, `inputmenu*`, `buildlist*`, `treeview*`, `quotes*` | Lists, how they scroll, and the quotes of their answers |
| `form*`, `mixedform*`, `passwordform`, `editbox` | Several lines of text |
| `gauge`, `mixedgauge`, `rangebox*`, `calendar*`, `timebox*` | Bars, numbers, dates, and times |
| `textbox*`, `tailbox`, `fselect`, `dselect`, `programbox`, `progressbox`, `prgbox` | Files, and the output of programs |
| `rc-*`, `options-in-environment`, `status-*` | The file with colors, and the variables |
| `boxes*`, `print-size`, `last-key` | Several boxes, and what else an answer can have |
| `small`, `size` | Terminals of other sizes |
| `help`, `version`, `print-version`, `create-rc`, `says-*` | Our own words and exit statuses |

`tests/terminal.py` runs the program on a terminal of its own, for signals, time limits, answers in files, what must
not reach the terminal, files that grow, new sizes, and numbers that are far out of range. What differs from the
reference on purpose is under NOTES and LIMITS in [dialog(1)](../../../docs/commands/dialog.md), and no case has it.
