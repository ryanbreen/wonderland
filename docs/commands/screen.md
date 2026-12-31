<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/screen.1. Do not edit it by hand. -->

# screen

Run programs in windows that stay when the terminal goes away.

Compared with **GNU screen 4.9.1**, the version in Debian 13, in 55 of its [58 test cases](../../userland/screen/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys](#keys) · [Copy mode](#copy-mode) · [Commands](#commands) · [Strings](#strings) · [Programs in windows](#programs-in-windows) · [Serial lines](#serial-lines) · [Files](#files-1) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Start a session named work. Ctrl-a d leaves it.

```sh
screen -S work
```

Come back to it.

```sh
screen -r work
```

Come back to the last session wherever it is shown now, or start one. It suits the end of an ssh command.

```sh
screen -dRR
```

Run a command in the background, to look at later.

```sh
screen -dmS build make
```

Type a command into window 0 from a script. `^M` is the Enter key.

```sh
screen -S work -p 0 -X stuff 'make test^M'
```

Save all that a window has shown.

```sh
screen -S work -X hardcopy -h /tmp/all
```

Run a command and keep a log of it.

```sh
screen -L -Logfile build.log make
```

A `~/.screenrc` with a status line, a long scrollback, and Ctrl-a Ctrl-r to read it again:

```
startup_message off
defscrollback 10000
altscreen on
vbell off
hardstatus alwayslastline
hardstatus string "%{= kw}%H %{= kG}%-w%{= Gk}%n %t%{-}%+w %=%m-%d %0c"
bind ^r source ~/.screenrc
screen -t shell 1
screen -t log 2 tail -f /var/log/syslog
select 1
```

## Usage

```
screen [-AaimOqU] [-c FILE] [-e XY] [-f[n|a]] [-h LINES] [-L] [-Logfile FILE]
       [-p WINDOW] [-S NAME] [-s SHELL] [-T TERM] [-t TITLE] [PROGRAM [ARGUMENT]...]
```

Run several programs in one terminal, and keep them running when the terminal goes away. A connection that drops takes no work with it: log in again and type screen `-r`.

A session has windows, and each window is a terminal of its own with a program in it, mostly a shell. The terminal shows one window, or several of them in regions. A terminal that shows a session is a display, and a session can have more than one.

Keys go to the program. Those for screen follow the command character, Ctrl-a. What a key does is a command, which can also be typed after Ctrl-a :, written in a configuration file, or sent by `-X` from a script.

Within a session, screen *PROGRAM* opens one more window of it. The session ends with its last window.

## Options

- **`-A`**\
  Fit all windows to this terminal when it shows the session.

- **`-a`**\
  Give programs in windows the terminal type screen, whatever the terminal is.

- **`-c FILE`**\
  Read this configuration file, and not `~/.screenrc`.

- **`-D [SESSION]`**\
  Detach the session from its terminal, and end the login there. With `-r` or `-R` it comes to this terminal, and `-R` starts one if there is none. With `-m`, start a session without a terminal and wait until it ends. The end of the terminal or of the login where it was started does not end it, and SIGTERM does.

- **`-d [SESSION]`**\
  Detach the session from its terminal. With `-r` or `-R` it comes to this one. With `-m`, start a session without a terminal, which suits a script.

- **`-e XY`**\
  Let X be the command character, and Y the key after it that types X. `^A` stands for Ctrl-a. The usual ones are ^Aa.

- **`-f`**, **`-fn`**, **`-fa`**\
  Turn flow control on, off, or let the program choose.

- **`-h LINES`**\
  Keep so many lines that scrolled away, for each window. The usual number is 100.

- **`-L`**, **`-Logfile FILE`**\
  Write what the windows show to files. FILE is their name, in which %n is the number of the window. The usual one is screenlog.%n.

- **`-ls [SESSION]`**, **`-list [SESSION]`**\
  List the sessions, or those whose name begins so. With `-q`, print nothing: the exit status is 9 without a session, 10 if there are only some that cannot be resumed, and 11 or more if one can be.

- **`-m`**\
  Start a session although this is a window of another one.

- **`-p WINDOW`**\
  Begin with this window, or send the command of `-X` or `-Q` to it. It has a number or a title, `-` is for no window, + is for a new one, and = is for the list. A number is only ever that of a window, and never the beginning of a title.

- **`-Q COMMAND`**\
  Send a command to a session and print its answer. The commands echo, info, lastmsg, number, select, time, title, and windows have one.

- **`-q`**\
  Print no messages.

- **`-R [SESSION]`**, **`-RR [SESSION]`**\
  Come back to a detached session, or start one if there is none. With `-RR`, take the first if there are several.

- **`-r [SESSION]`**\
  Come back to a detached session.

- **`-S NAME`**\
  Give the new session a name. With `-r`, `-d`, `-X`, and the like it says which session is meant.

- **`-s SHELL`**\
  Run SHELL in windows, and not `$SHELL`. A dash before it asks for a login shell.

- **`-T TERM`**\
  Set the terminal type of windows.

- **`-t TITLE`**\
  Set the title of windows that run the shell.

- **`-U`**\
  Treat the terminal as one that shows UTF-8, whatever the environment says.

- **`-v`**, **`--version`**\
  Print the version of this program.

- **`-wipe [SESSION]`**\
  List the sessions, and remove what those left behind that died.

- **`-X COMMAND`**\
  Send a command to a session. The session need not have a terminal.

- **`-x [SESSION]`**\
  Use a session beside the terminals that show it now.

- **`--help`**\
  Print a summary.

A SESSION is a number, a name, or the beginning of one of them. PID.NAME names one exactly. The beginning counts for `-X` too: with no session build, screen `-S` build `-X` quit ends build-db, so a script that ends sessions names them by PID.NAME.

## Keys

These follow the command character, Ctrl-a. Most also work while Ctrl is held. Ctrl-a ? lists all of them.

- **`'`**, **`"`**\
  Go to a window by its number or title, or pick it from a list.

- **`0 to 9`**, **`-`**\
  Go to the window with this number, or to no window.

- **`c`**\
  Open a window with the shell.

- **`n`**, **`Space`**, **`p`**, **`Backspace`**, **`Ctrl-a`**\
  Go to the next window, to the one before, or to the one shown last.

- **`A`**, **`N`**\
  Set the title of the window, or say its number and title.

- **`k`**, **`Ctrl-\`**\
  End the window, or all windows and the session, after a question.

- **`d`**, **`D`**\
  Detach from the session, which goes on. D also ends the login.

- **`a`**\
  Type the command character to the program.

- **`S`**, **`|`**\
  Split the region into an upper and a lower one, or into left and right.

- **`Tab`**, **`Q`**, **`X`**\
  Go to the next region, keep only this one, or close it.

- **`F`**\
  Give the window the size of the region.

- **`[`**, **`Esc`**\
  Look at what has scrolled away, to copy from it.

- **`]`**\
  Paste what was copied.

- **`{`**, **`}`**\
  Type the last command again that begins like what is on the line.

- **`<`**, **`>`**, **`=`**\
  Read the paste buffer from its file, write it there, or remove that file.

- **`h`**, **`H`**\
  Write the screen to the file hardcopy.%n, or keep a log of the window.

- **`M`**, **`_`**\
  Watch the window for output, or for silence.

- **`i`**, **`w`**, **`*`**, **`t`**, **`m`**, **`v`**\
  Tell about the window, the windows, the displays, the time, the last message again, or the version.

- **`C`**, **`Z`**, **`l`**\
  Clear the window, reset its terminal, or draw the screen again.

- **`r`**, **`W`**, **`f`**\
  Turn wrapping at the margin on or off, change between 80 and 132 columns, or change flow control.

- **`s`**, **`q`**\
  Send Ctrl-s, or Ctrl-q.

- **`x`**, **`z`**\
  Lock the terminal, or suspend screen.

- **`.`**, **`:`**, **`?`**, **`,`**\
  Write a termcap entry for the window, ask for a command, show the keys, or show the notice.

- **`Ctrl-g`**, **`Ctrl-v`**\
  Turn the visual bell on or off, or type a character by two others.

In the list of windows, the arrow keys, j, k, and a number move, / searches, Enter picks, and Esc leaves. K ends the window that is chosen, after a question, and , and . move it up or down.

## Copy mode

Ctrl-a \[ stops at what the window shows and moves a cursor over it and over the scrollback. Space or Enter marks the first end of the text, and then the other end, which copies it. Esc and other keys leave copy mode. A number before a key repeats it.

- **`h`**, **`j`**, **`k`**, **`l`**, **`0`**, **`^`**, **`$`**\
  Move by a character or a line, to the start of the line, to its first character, or to its last one. The arrow keys do the same. + and `-` go to the start of a line further down or up.

- **`w`**, **`b`**, **`e`**, **`B`**, **`E`**\
  Move by words. B and E take everything between blanks as one word.

- **`H`**, **`M`**, **`L`**, **`g`**, **`G`**, **`%`**\
  Go to the top, the middle, or the bottom of the screen, to the oldest line, to the last one, or to the line with the number before G. A number before % is for that percentage of all lines.

- **`|`**\
  Go to the column with the number before it.

- **`f`**, **`F`**, **`t`**, **`T`**, **`;`**, **`,`**\
  Go to a character in the line, or next to it, forward or back, and again in the same or the other direction.

- **`Ctrl-u`**, **`Ctrl-d`**, **`Ctrl-b`**, **`Ctrl-f`**, **`Ctrl-y`**, **`Ctrl-e`**\
  Move by half a page, by a page, or by a line of the view, up or down.

- **`/`**, **`?`**, **`n`**, **`N`**, **`Ctrl-s`**, **`Ctrl-r`**\
  Search forward or back, search again, or search with each key that is typed.

- **`y`**, **`Y`**, **`W`**\
  Mark whole lines, copy the line, or copy the word.

- **`c`**, **`C`**\
  Set the left and the right margin of what is copied, for a column of a table.

- **`J`**\
  Choose what joins lines: a line feed, nothing, a blank, or a comma.

- **`a`**, **`A`**, **`>`**\
  Append to the paste buffer, append and end, or write it to its file at the end.

- **`x`**, **`o`**, **`v`**, **`@`**, **`Ctrl-g`**, **`Ctrl-l`**\
  Go to the other end of what is marked, show line numbers, do nothing, say where the cursor is, or draw again.

markkeys changes the keys: markkeys `h=^B:l=^F` lets Ctrl-b and Ctrl-f move by a character.

## Commands

A line begins with the name of a command. Words have blanks between them, and quotes hold a word together. # begins a comment, a backslash takes the meaning from the next character, and `^X` and \\*OCTAL* stand for a control character. `$NAME` is a variable of the environment. With *on|off* and no word, most commands turn the setting around. Commands whose name begins with def set what new windows have.

### Sessions and displays

- **`detach [-h]`**, **`pow_detach`**, **`pow_detach_msg [MESSAGE]`**\
  Detach the display. `-h` also hangs up the program that started screen, and `pow_detach` ends the login after a message.

- **`quit`**\
  End all windows and the session.

- **`sessionname [NAME]`**\
  Say the name of the session, or change it.

- **`autodetach on|off`**\
  Whether the session stays when its terminal hangs up. It is on.

- **`displays`**\
  Pick a display from a list, to detach it.

- **`lockscreen`**\
  Lock the terminal with the program that `$LOCKPRG` names where the display was attached, or with a key that is typed twice.

- **`password [TEXT|none]`**\
  Ask for this password from everyone who attaches. TEXT is what crypt(3) made of it, and without it screen asks.

- **`blanker`**, **`blankerprg [PROGRAM ARGUMENT...]`**, **`idle [SECONDS [COMMAND ARGUMENT...]]`**\
  Clear the screen until the next key, or run a program there meanwhile, or run a command after a time without keys.

- **`suspend`**, **`redisplay`**, **`dinfo`**, **`help [-c CLASS]`**, **`license`**, **`version`**, **`lastmsg`**, **`time [STRING]`**\
  Suspend screen, draw the screen again, or tell about the terminal, the keys, or something else.

### Windows

- **`screen [-OPTIONS] [NUMBER] [PROGRAM ARGUMENT...]`**\
  Open a window. The options are `-a`, `-f`, `-h`, `-L`, `-l`, `-M`, `-T`, and `-t`, where `-M` is monitor. The program //group is a group of windows.

- **`select [WINDOW]`**, **`next`**, **`prev`**, **`other`**\
  Go to a window. `-` is no window, and . is the one that is shown.

- **`windowlist [-bmg]`**, **`windowlist string|title [STRING]`**\
  Pick a window from a list. `-b` makes the screen blank first, `-m` puts the one used last at the top, and `-g` shows what is in groups too. string and title say what is in a line and in the heading.

- **`windows [STRING]`**, **`title [TITLE]`**, **`number [[+|-]N]`**, **`info`**\
  List the windows, name one, change places with another one, or tell about it.

- **`bumpleft`**, **`bumpright`**, **`collapse`**, **`sort`**\
  Move the window by one place, take gaps out of the numbers, or number windows by their titles.

- **`group [NAME|none]`**\
  Put the window into a group.

- **`kill`**\
  End the window.

- **`clear`**, **`reset`**, **`wrap`**, **`bce`**, **`crlf`**, **`fit`**, **`width [-w|-d] [COLUMNS [LINES]]`**, **`height [-w|-d] [LINES [COLUMNS]]`**\
  Change the terminal of the window. bce erases with the background color, and `-w` changes only the window. It keeps that size while it is shown, also when another region gets the focus, when only a title or a string changes, or when resize changes nothing. It gets the size of its region again when it is shown anew, after another window or the list of windows, when that region gets another size, and with fit, redisplay, caption always, or caption splitonly.

- **`monitor [on|off]`**, **`silence [on|off|SECONDS]`**, **`activity MESSAGE`**, **`silencewait SECONDS`**\
  Tell when there is output in the window while it is not shown, or when there is none for so long.

- **`vbell [on|off]`**, **`vbell_msg [MESSAGE]`**, **`vbellwait SECONDS`**, **`bell_msg [MESSAGE]`**\
  Show a message for a bell, or ring the terminal. The message for a bell in another window is `bell_msg`.

- **`flow [on|off|auto]`**, **`defflow on|off|auto [interrupt]`**, **`xon`**, **`xoff`**\
  Choose what Ctrl-s and Ctrl-q do: stop and go on with the output of the window, or reach the program.

- **`scrollback LINES`**, **`defscrollback LINES`**\
  Keep so many lines that scrolled away.

- **`encoding NAME [NAME]`**, **`utf8 [on|off] [on|off]`**, **`defencoding NAME`**, **`defutf8 on|off`**\
  Say how the program writes characters. A second name is for the terminal of the display, which otherwise has the encoding of its locale. The names are UTF-8, ISO8859-1 to ISO8859-10, ISO8859-15, eucJP, SJIS, jis, eucKR, eucCN, Big5, GBK, KOI8-R, KOI8-U, and CP1251. Capitals, `-` and `_` do not matter in them. In a configuration file, the second name is for the terminal that the session starts on. Lines and boxes that the encoding of a terminal does not have as single bytes are drawn with its line-drawing set. New windows have the encoding of the terminal that started the session, or that of defencoding.

- **`break [NUMBER]`**, **`pow_break [NUMBER]`**, **`breaktype [TYPE]`**, **`defbreaktype [TYPE]`**\
  Send a break on a serial line: 0.25 seconds for each number, and 15 seconds at most. `pow_break` opens the line anew before that. The types are tcsendbreak, TIOCSBRK, and TCSBRK. See [Serial lines](#serial-lines).

- **`writelock [on|off|auto]`**, **`dynamictitle on|off`**, **`hstatus STRING`**, **`slowpaste MILLISECONDS`**\
  Let only one user type, keep programs from naming the window, set its own part of the status line, or wait between characters that are pasted.

- **`zombie [KEYS [onerror]]`**, **`zombie_timeout [SECONDS]`**\
  Keep a window after its program ended, until one of two keys closes it or starts the program again. onerror does so only for one that failed.

### Regions and layouts

- **`split [-v]`**, **`focus [next|prev|up|down|left|right|top|bottom]`**, **`only`**, **`remove`**\
  Split the region, move between regions, or close them.

- **`resize [-h|-v|-b|-p|-l] [[+|-]SIZE[%]|=|max|min|_|0]`**, **`focusminsize [COLUMNS|max|_ LINES|max|_]`**\
  Change the size of the region, or set the least size of the one that is used.

- **`layout new [NAME]`**, **`next`**, **`prev`**, **`select`**, **`show`**, **`title`**, **`number`**, **`remove`**, **`save`**, **`attach`**, **`autosave`**, **`dump`**\
  Keep several arrangements of regions, and go between them. dump writes the one that is shown to a file, as commands.

### Copying and pasting

- **`copy`**, **`history`**\
  Enter copy mode, or type the last command again that begins like what is on the line.

- **`paste [KEYS [KEY]]`**, **`register [-e ENCODING] KEY TEXT`**, **`process [KEY]`**\
  Paste registers, or put them together in another one. For paste and register, . is the paste buffer, which copy mode, readbuf, and writebuf use too. process takes a register as if it had been typed, and its . is another one, which only readreg fills.

- **`readbuf [FILE]`**, **`writebuf [FILE]`**, **`removebuf`**, **`bufferfile [FILE]`**, **`readreg [KEY [FILE]]`**\
  Read the paste buffer from a file or write it to one. The usual file is `/tmp/screen-exchange`.

- **`markkeys STRING`**, **`ignorecase [on|off]`**\
  Change the keys of copy mode, or find letters in either case.

- **`stuff [TEXT]`**, **`stuff -k KEY`**\
  Type a text into the window, or what a key such as ku sends.

- **`digraph [PAIR [CHARACTER]]`**\
  Type a character by two others, or define one by its number.

### Files

- **`hardcopy [-h] [FILE]`**, **`hardcopy_append on|off`**, **`hardcopydir FOLDER`**\
  Write the screen to a file, and with `-h` the scrollback too.

- **`log [on|off]`**, **`logfile [FILE|flush SECONDS]`**, **`logtstamp [on|off|after SECONDS|string TEXT]`**\
  Write what the window shows to a file, every 10 seconds or so often, with the time after a pause.

- **`source FILE`**, **`chdir [FOLDER]`**, **`umask`**, **`defmode MODE`**, **`setenv [NAME [VALUE]]`**, **`unsetenv NAME`**\
  Read more commands, or change what new programs begin with.

- **`dumptermcap`**\
  Write the termcap entry of the window to `.termcap` in the folder of the sockets.

### Programs

- **`exec [[FILES] PROGRAM [ARGUMENT]...]`**\
  Run a program beside the one in the window. [Files](#files-1) has a character for each of its input, output, and errors: with . it is the terminal, with ! the program in the window, and with : what that one writes. exec !..| PROGRAM lets you type to the new program, whose output goes to the old one. kill ends it.

- **`backtick ID LIFESPAN REFRESH PROGRAM [ARGUMENT...]`**\
  Run a program for %ID\` in a string: a line of its output is good for LIFESPAN seconds, and it runs again after REFRESH. With 0 for both it runs on, and its last line counts.

- **`at WINDOW[#]|USER*|TERMINAL% COMMAND [ARGUMENT...]`**\
  Run a command for each of these windows, users, or terminals. # alone is for all windows, and \* for all displays.

- **`eval COMMAND...`**, **`echo [-n|-p] TEXT`**, **`sleep SECONDS`**, **`wall TEXT`**\
  Run several lines, show a text, wait before the next line of a file or of eval, or tell all displays something. In eval and in a file, what comes after a line that makes or chooses a window is for that window, as in eval "screen cat" "stuff text".

### Keys

- **`bind [-c CLASS] KEY [COMMAND [ARGUMENT...]]`**, **`unbindall`**, **`command [-c CLASS]`**\
  Say what a key does after the command character. Without a command it does nothing. Classes hold more keys, for the key after command `-c` CLASS.

- **`bindkey [-d|-m] [-a] [-t] [-k KEY|STRING [COMMAND [ARGUMENT...]]]`**\
  Say what a key does without the command character. `-k` takes a name from termcap, such as k1 for F1, `-m` is for copy mode, `-a` for keys in application mode, and `-t` is for keys whose characters are not waited for.

- **`escape XY`**, **`defescape XY`**, **`maptimeout [MILLISECONDS]`**, **`mapdefault`**, **`mapnotnext`**, **`meta`**\
  Change the command character, how long the rest of a key is waited for, or how the next key is taken.

- **`mousetrack [on|off]`**\
  Let a click choose the region, the line of a list, or the ends of what is copied.

### Looks and messages

- **`hardstatus [always][lastline|firstline] [STRING]`**, **`hardstatus on|off|message|ignore|string [STRING]`**\
  Show a status line, in a row of its own or in the title of the terminal. always takes the row also when the terminal has a title.

- **`caption always|splitonly|string [STRING]`**, **`caption [top|bottom] always|splitonly [STRING]`**\
  Show a line for each region.

- **`rendition bell|monitor|silence|so LOOK`**, **`sorendition LOOK`**, **`attrcolor LETTER [LOOK]`**\
  Change how titles in the list of windows, messages, and texts with an attribute look.

- **`msgwait SECONDS`**, **`msgminwait SECONDS`**, **`startup_message on|off`**, **`verbose on|off`**\
  Set how long a message stays, and whether there is a notice at the start.

- **`altscreen on|off`**\
  Let programs such as vi put back what was there before them. It is off.

- **`term TERM`**, **`termcap`**, **`terminfo`**, **`termcapinfo NAMES OUTSIDE [WINDOW]`**\
  Set the terminal type of windows, or change what is known about a terminal: Co, AX, hs, ts, fs, ti, te, and keys. Other capabilities are taken and not needed.

- **`maxwin NUMBER`**, **`shell PROGRAM`**, **`shelltitle TITLE`**\
  Set the largest number of windows, or the program and the title of a window without a program. A title such as "\$ |sh" takes the name of each command that follows the prompt "\$ ".

### Users

- **`multiuser on|off`**\
  Let others attach to this session. It is off. [Notes](#notes) says what others need for that.

- **`acladd USERS [HASH]`**, **`acldel USER`**, **`aclchg USERS CHANGE LIST`**, **`aclgrp USER [GROUP]`**, **`aclumask USERS+BITS`**\
  Say who may see a window (r), type there (w), or run a command (x). # is for all windows, and ? for all commands. Without r, a display has one line that says so in place of the window, and the lists have the title that a person gave the window. Copy mode, hardcopy, and log need r as well. Without w, the keys of zombie do nothing.

## Strings

Messages, captions, the status line, and the names of files hold these. No number in one counts for more than 10000, and no text gets longer than 65536 characters.

- **`%n`**, **`%t`**, **`%f`**, **`%h`**, **`%x`**, **`%X`**, **`%e`**\
  The number, the title, the flags, the own status, the command, the program, and the encoding of the window. In the name of a file, %t is the last title that a person gave, and %h is empty.

- **`%w`**, **`%W`**, **`%-w`**, **`%+w`**, **`%Lw`**\
  All windows, all but this one, those before it, those after it, or all with their flags.

- **`%H`**, **`%S`**, **`%p`**, **`%u`**, **`%l`**\
  The host, the session, its process number, the other users of the window, and the load of the machine.

- **`%c`**, **`%C`**, **`%s`**, **`%a`**, **`%A`**, **`%d`**, **`%m`**, **`%y`**, **`%Y`**, **`%D`**, **`%M`**\
  The time with 24 or 12 hours, the seconds, am or pm in small and in large letters, the day, the month, the year with 2 or 4 digits, and the names of the day and the month. %0c has a zero before a single digit, and %LD and %LM have long names.

- **`%?TEXT%:OTHER%?`**\
  TEXT if something in it is not empty, or OTHER. %F is true in the region that is used, %P in copy mode, and %E after the command character.

- **`%=`**, **`%<`**, **`%>`**\
  Fill with blanks up to a place, only cut the text there, or mark what is to be seen when it is cut. A number is a percentage of the width, a 0 before it makes it a column, + and `-` count from the last such place and from the right, and L shows dots where the text is cut.

- **`%{LOOK}`**, **`%{-}`**\
  Change the look, or go back to the one before. A look is =, +, `-`, or ! with the letters d (dim), u (underscore), b (bold), r (reverse), s (standout), and B (blink), and then a background and a text color: k, r, g, y, b, m, c, w, and d for the usual color, capital for bright ones, and . for no change.

- **`` %ID` ``**, **`%%`**\
  The output of a backtick, or a percent sign.

In the flags, \* is the window that is shown, `-` the one before it, @ one with output, ! one with a bell, & one that is shown elsewhere, (L) one with a log, and Z one whose program ended.

## Programs in windows

`$TERM` is screen.*TYPE* if there is a description of that, or screen. Programs can use 256 colors, and the outer terminal gets the nearest that it has. Colors of 24 bits are not known, as in the original. ESC k *TITLE* ESC \\ sets the title of the window, and ESC `_` *TEXT* ESC \\ its part of the status line.

A new window takes the settings of [stty(1)](stty.md), such as the key that erases, from the terminal that shows the session. Without one it has the usual ones.

## Serial lines

Where the program would be, the name of a device below `/dev`, such as `/dev/ttyUSB0`, opens a window for that line. What is typed goes to the line, and what comes from it is shown. The line is for screen alone until the window closes. When the other side hangs up, the window ends as if its program had. The word after the name sets the line, with commas and no spaces, as in `115200,cs8,-parenb`:

- **`NUMBER`**\
  The speed, 9600 if there is none.

- **`cs7`**, **`cs8`**\
  Characters of 7 or 8 bits, 8 if nothing is said.

- **`cstopb`**, **`parenb`**, **`parodd`**\
  Two stop bits, a parity bit, and an odd parity.

- **`ixon`**, **`ixoff`**\
  Ctrl-s and Ctrl-q stop and start what is sent, or what is received.

- **`istrip`**\
  Clear the eighth bit of what comes.

Each but the speed can have a `-` before it, which turns it off. A word that is none of these is passed over.

info shows the signals of the modem at the line: RTS, CTS, DTR, DSR, CD, and RI, with ! before one that is not there. They are in braces if the line is used without a modem, as it is here, and CTS and CD are in parentheses if the system looks after them. NO-TTY? stands for a line that has no signals.

A break of any type begins once all that was typed before it is sent. When a window ends, what was typed there still goes out while the line takes it, and what the line does not take for a second is thrown away. `pow_break` throws it away at once. All this, and opening a line, holds up no other window. A new window for a line that is still being closed waits for that, and a message says so after a second. A line keeps its settings when its window ends.

## Files

- **`/etc/screenrc`**, **`~/.screenrc`**\
  The configuration files, which are read in this order.

- **`/run/screen/S-USER`**, **`~/.screen`**\
  The sockets of the sessions. The folder in the home is for systems without `/run/screen`.

- **`/tmp/screen-exchange`**\
  The usual file of writebuf and readbuf.

## Environment

- **`SCREENDIR`**\
  Another folder for the sockets, with mode 700. It is not a link.

- **`SCREENRC`**, **`SYSSCREENRC`**\
  Another file than `~/.screenrc`, or than `/etc/screenrc`.

- **`STY`**, **`WINDOW`**\
  The session and the number of the window, set for programs in windows. With STY set, screen *PROGRAM* opens a window in that session.

- **`TERM`**, **`SHELL`**, **`HOME`**, **`TZ`**\
  The type of the terminal, the program for windows, the folder of the configuration, and the time zone of clocks.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The encoding of the terminal: that of the locale if it is installed, or else the one that its name ends with. A locale that is only called UTF-8, as on macOS, has that.

- **`LOCKPRG`**\
  The program that locks the terminal. It opens it again by ending without an error. One that fails at once is replaced by the key that is typed twice, and one that fails later runs again.

## Exit status

0 after a session or a command, and 1 if there was no such session or no terminal, and for a wrong option. `-Q` ends with 1 when a command has no answer, and `-q` `-ls` with a number that says what there is.

## Notes

`Other users.` screen is not set-user-ID here, as in Debian. So the access lists work only where root runs the other end: root can attach to the session of a user with screen `-x` USER/SESSION, and a session of root cannot be reached by others, who hear that screen must run suid root for that. To share a session, two people can log in to the same account and use screen `-x`. In the session of another user, root lends only the terminal: nothing that the session says runs a program, ends a login, or opens a file as root, and x locks with a key that is typed twice. Before the client says anything, it asks the system whose process has the other end of the socket, and goes on only if that is the owner of the folder or root.

`Drawing.` The client gives its terminal to a server of the same user, which reads and writes it without a detour. Between two users, the client keeps the terminal and passes the text on, and the server never has it. The server keeps each screen and sends a terminal only what changed since it was drawn last. So a slow terminal skips what has already scrolled away, a program is not held up by it, and there is no output left to come after Ctrl-c. The options `-i` and `-O` are taken and need nothing, and so are `-4` and `-6`, which are about windows for telnet.

`Copy mode.` B and E go to the words that vi goes to.

`Flow control.` The server looks for Ctrl-s and Ctrl-q itself, so the terminal of a display has no flow control of its own.

`Safety.` The usual file of writebuf is in a folder that all share, so it is never written or read through a link, or when it belongs to someone else, and only its owner can read it. `$SCREENDIR` is refused if it is a link. What a program sends as a title, a message, or its part of the status line is a text: control characters are dropped, and % and `^E` mean nothing in it. A program that prints without an end keeps no other window waiting, and a terminal that is 16 MiB behind misses bells and what ESC P holds, and is drawn again when it has caught up.

ESC P *STRING* ESC \\ goes to the outer terminal as it is, from each window that is shown, also from one without the focus, and what the outer terminal answers is typed into the window with the focus. That is what the sequence is for, and it means that a file from a stranger is better looked at with [less(1)](less.md) than with [cat(1)](cat.md).

`Logs.` A log that cannot be written, because the disk is full, goes on when it can. Up to 1 MiB for each window waits meanwhile, and where more came, the log says how many bytes are missing. The displays are told once, and without one the next that attaches is. When the window closes or the session ends, what still waits has until 2 seconds pass in which the file takes nothing, and 10 seconds at most. The other windows go on meanwhile, and the session ends after that. What was not written then is told like that, or when the session ends below its last message, to whoever ended it with `-X`, or by screen `-D` `-m`. When a session without a display ends on its own, nobody is there to be told.

`Messages.` An option that the command screen in a configuration does not know is told, and not left out in silence. In the list of sessions, those that began in the same second are in the order of their numbers.

## Limits

There are no windows for //telnet, as in Debian.

These commands take only the setting in brackets and say so for another one: allpartial and partial (off), autonuke (on), c1 and gr (off), cjkwidth (off), compacthist (off), console (off), nethack (off), nonblock (on), obuflimit, pastefont (off), printcmd (none), setsid (on), su, zmodem (off), and charset. The same is true of those with def before their names.

A character that the encoding of a program or a terminal does not have becomes ?, and bytes that are no character are shown as such a sign too. info names the encoding, but not the sets of characters that the program chose by escape sequences. No window is entered in the list of logins, and so there is no command login.

Pictures as sixels and links are not passed on. A character can have up to 6 marks on it. A program that does not read its input gets no more once 64 MiB wait for it. The filter of exec shows what is typed to it when its input is the terminal.

A terminal of the type vt100 gets no colors, as it has none.

A display and a window have at most 10000 columns, and at most 4194304 characters in all.

What a program prints stays a text, and so this differs from screen 4.9.1 of Debian: `^E` and a letter in a title for the status line are not expanded, the answer to CSI 21 t is an empty title, and the name of a log never has a title that a program chose. In a session with more than one user, seeing a window asks for the permission r wherever it is shown, and the keys of zombie ask for w.

When a client is killed with SIGKILL, the server puts its terminal right. A terminal that takes nothing for 5 seconds then keeps what was on it, and so does that of a client of another user, which the server never had.

## Where it works

On macOS, FreeBSD, and Breenix the sockets are in `~/.screen`, unless there is a folder `/run/screen`. The rest is the same as on Linux.

## Related

[tmux(1)](tmux.md), [stty(1)](stty.md), [ssh(1)](ssh.md), [nohup(1)](nohup.md), [setsid(1)](setsid.md), [bash(1)](bash.md), [vi(1)](vi.md), pty(7)

[Manual page](../../userland/man/pages/man1/screen.1) · [All commands](README.md)
