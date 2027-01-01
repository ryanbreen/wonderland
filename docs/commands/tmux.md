<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tmux.1. Do not edit it by hand. -->

# tmux

Keep programs running in sessions that a terminal can leave and come back to.

Compared with **tmux 3.5a**, the version in Debian 13, in all of its [108 test cases](../../userland/tmux/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys](#keys) · [Copy mode](#copy-mode) · [Mouse](#mouse) · [Commands](#commands) · [Control mode](#control-mode) · [Options of sessions, windows, and panes](#options-of-sessions-windows-and-panes) · [Formats](#formats) · [Styles](#styles) · [Configuration file](#configuration-file) · [Hooks](#hooks) · [Panes as terminals](#panes-as-terminals) · [Files](#files) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Start a session named work. Ctrl-b d leaves it.

```sh
tmux new -s work
```

Come back to it, from this terminal or another one.

```sh
tmux attach -t work
```

Come back to it, or start it when it is not there. It suits a login script or the end of an ssh command.

```sh
tmux new -A -s work
```

Run a command in the background, to look at later.

```sh
tmux new -d -s build 'make; read x'
```

Type a command into a session from a script.

```sh
tmux send-keys -t work 'make test' Enter
```

Save all that its pane has shown.

```sh
tmux capture-pane -p -S - -t work > log
```

Show top at the right, in 30% of the width.

```sh
tmux split-window -h -l 30% top
```

A `~/.tmux.conf` with Ctrl-a for the prefix, the mouse, windows from 1, and keys that split in the same folder:

```
set -g prefix C-a
bind C-a send-prefix
set -g mouse on
set -g base-index 1
set -g history-limit 50000
bind | split-window -h -c "#{pane_current_path}"
bind - split-window -v -c "#{pane_current_path}"
bind r source-file ~/.tmux.conf \; display "Read again"
set -g status-right "%a %H:%M"
```

## Usage

```
tmux [-2CDlNuVv] [-c SHELL-COMMAND] [-f FILE] [-L NAME] [-S PATH] [-T FEATURES]
     [COMMAND [FLAGS]]
```

Run several programs in one terminal, and keep them running when the terminal goes away. A connection that drops takes no work with it: log in again and type tmux attach.

A server holds the sessions. A session has windows, of which a terminal shows one at a time, and a window is one pane or is split into several. Each pane is a terminal with a program of its own, mostly a shell. A client is a terminal that shows a session. More than one can show the same one. The last line names the session and its windows.

Keys go to the program. Those for tmux follow the prefix, Ctrl-b. What a key does is a command, which can also be typed after Ctrl-b : or given as an argument, for a script.

Without a command, tmux starts a session. The server ends with its last session.

## Options

- **`-2`**\
  Treat the terminal as one with 256 colors.

- **`-C`**\
  Speak with a program and not with a person: see [Control mode](#control-mode). `-CC` is for a program that is a terminal itself.

- **`-c SHELL-COMMAND`**\
  Run a command with the shell of the option default-shell, as sh `-c` does. A server is not needed.

- **`-D`**\
  Keep the server in the foreground, and do not end it when it has no sessions.

- **`-f FILE`**\
  Read this configuration file, and not the usual ones. It can be given more than once.

- **`-L NAME`**\
  Use the server with this name, which has sessions and settings of its own. The usual name is default.

- **`-l`**\
  Behave as a login shell, for tmux as the shell of an account.

- **`-N`**\
  Do not start a server for a command that would do so.

- **`-S PATH`**\
  Use the server whose socket is at PATH. `-L` is ignored then.

- **`-T FEATURES`**\
  Say what the terminal can do, with commas between the names. They are listed at terminal-features below.

- **`-u`**\
  Treat the terminal as one that shows UTF-8, whatever the environment says.

- **`-V`**\
  Print the version of tmux that this one is like.

- **`-v`**\
  Write what the client and, if it starts, the server do to tmux-client-PID.log and tmux-server-PID.log in this folder. With a second `-v`, all that the server writes to terminals goes to tmux-out-PID.log. The signal SIGUSR2 turns the log of a server on and off. What is typed stands in it, so only its user can read it.

- **`--help`**, **`--version`**\
  Print a summary, or the version of this program.

## Keys

These follow the prefix. Ctrl-b ? lists all of them, and Ctrl-b / says what one key does.

### Sessions

- **`d`**, **`D`**\
  Leave the session, which goes on. D picks a client to send away.

- **`s`**, **`w`**\
  Pick a session, or a window, from a tree with a preview.

- **`$`**\
  Rename the session.

- **`(`**, **`)`**, **`L`**\
  Go to the session before, to the next one, or to the one shown last.

### Windows

- **`c`**\
  Open a window.

- **`0 to 9`**, **`'`**\
  Go to the window with this number. ' asks for a number, for those from 10 on.

- **`n`**, **`p`**, **`l`**\
  Go to the next window, the one before, or the one shown last. With Alt, n and p stop only where something happened.

- **`,`**, **`.`**\
  Rename the window, or give it another number.

- **`f`**\
  Find a window by its name, its title, or a text that it shows.

- **`&`**\
  End the window, after a question.

### Panes

- **`%`**, **`"`**\
  Split the pane into left and right, or into upper and lower.

- **`Arrow keys`**\
  Go to the pane on that side. With Ctrl or Alt, move the border by 1 or 5.

- **`o`**, **`;`**, **`q`**\
  Go to the next pane, to the one used last, or to one whose number is shown and typed.

- **`z`**\
  Let the pane fill the window, or put it back.

- **`Space`**, **`E`**, **`Alt-1 to Alt-7`**\
  Take the next layout, make the panes the same size, or take one layout: side by side, one above the other, one large pane at the top, one large pane at the left, tiled, one large pane at the bottom, or one large pane at the right.

- **`{`**, **`}`**, **`Ctrl-o`**, **`Alt-o`**\
  Swap the pane with the one before or after, or move all of them round, forward or back.

- **`m`**, **`M`**\
  Mark the pane, or no pane. The marked one is what join-pane and swap-pane take when none is given.

- **`!`**, **`x`**\
  Move the pane to a window of its own, or end it after a question.

### Copy and the rest

- **`[`**, **`PgUp`**\
  Look at what has scrolled away, to copy from it.

- **`]`**, **`=`**, **`#`**, **`-`**\
  Paste what was copied last, pick what to paste, list all that was copied, or delete the last copy.

- **`:`**\
  Type a command. Tab completes it.

- **`i`**, **`t`**, **`~`**, **`r`**\
  Show a line about the window, a clock, the messages so far, or draw everything again.

- **`Shift-arrows`**, **`Del`**\
  Move the part that is shown of a window larger than the terminal, or let it follow the cursor again.

- **`Ctrl-b`**, **`Ctrl-z`**\
  Send a Ctrl-b to the program, or suspend the client.

## Copy mode

Ctrl-b \[ stops the pane and lets the cursor move over its history. The corner shows how far back it is. The program goes on behind it.

- **`Move`**\
  Arrows, PgUp, PgDn, Home, End, Alt-\< for the top, Alt-> for the bottom, Alt-f and Alt-b by words, g for a line.

- **`Search`**\
  Ctrl-s forward and Ctrl-r back, while you type. n goes on, and N goes the other way.

- **`Copy`**\
  Ctrl-Space starts a selection, and Alt-w or Ctrl-w copies it and leaves. R makes it a rectangle, and Ctrl-k copies to the end of the line.

- **`Leave`**\
  q or Esc.

With VISUAL or EDITOR naming a vi, or after set `-g` mode-keys vi, the keys are those of vi: h, j, k, l, w, b, e, 0, \$, g, G, Ctrl-u, Ctrl-d, / and ?, n and N, f, t, and {. Space starts a selection, V one of lines, v makes it a rectangle, and Enter copies it. Digits before a key repeat it.

send-keys `-X` runs one of the actions behind these keys, so that other keys can have them. list-keys `-T` copy-mode and list-keys `-T` copy-mode-vi show the names of most. The others are stop-selection, rectangle-on, rectangle-off, scroll-top, scroll-bottom, search-forward-text, search-backward-text, search-forward-incremental, search-backward-incremental, and copies that say what follows: copy-selection, copy-line, copy-end-of-line, copy-pipe, copy-pipe-line, copy-pipe-end-of-line, and pipe, also with `-and-cancel`, and for the first six with `-no-clear`. A pipe gives the text to a shell command, or to that of the option copy-command.

## Mouse

set `-g` mouse on turns it on. A click goes to a pane or to a window in the status line, a drag moves a border or selects text, which is copied when the button is let go, two clicks copy a word, three a line, and the wheel goes back in the history. The right button opens a menu. Programs that use the mouse themselves get it in their pane. Hold Shift to select with the terminal itself, as in most of them.

A mouse key for bind-key is an action, a button, and a place, as in MouseDown1Pane, MouseUp3Status, MouseDrag1Border, WheelUpStatusLeft, DoubleClick1StatusRight, or TripleClick1StatusDefault. In its command, `-t` = is what was clicked.

## Commands

A command can be cut short while no other starts the same way. The short names are in brackets. Several commands stand in one line with ; between them, which a shell needs as \\;.

Most take a target after `-t`:

- **`session`**\
  Its name, the start of its name, a pattern such as we\*, or \$ and its ID. = before a name takes that name alone.

- **`window`**\
  session:window, where the window is a number, a name, or @ and its ID. ^, \$, !, +, and `-` are the first, the last, the one before, the next, and the previous one. +2 goes two on. Without a session, it is the current one.

- **`pane`**\
  session:window.pane, where the pane is a number, % and its ID, +, `-`, !, a side such as {top}, {bottom-right}, or {left-of}, or {marked} for the marked one, which \~ means too.

- **`client`**\
  The name of its terminal, as list-clients shows it.

Without `-t`, a command is about the pane that it was typed or run in.

### Sessions and clients

- **`new-session (new) [-AdDEPX] [-c FOLDER] [-e NAME=VALUE] [-F FORMAT] [-f FLAGS] [-n WINDOW] [-s NAME] [-t SESSION] [-x WIDTH] [-y HEIGHT] [COMMAND]`**\
  Start a session. `-d` does not show it, and `-x` and `-y` give its size then. `-A` shows it if it is there already, and `-D` and `-X` are those of attach-session for that. `-t` shares the windows of another session, so that each shows its own at a time. `-P` prints about it by a format. `-E` leaves out update-environment.

- **`attach-session (attach) [-dErx] [-c FOLDER] [-f FLAGS] [-t SESSION]`**\
  Show a session. `-d` sends its other clients away, and `-x` ends their shells too. `-r` only looks. `-f` sets flags with commas: read-only, ignore-size, active-pane, and those of [Control mode](#control-mode), or with ! before one to take it away. `-r` sets the first two. The size of a client with ignore-size counts only while no client without it is there.

- **`detach-client (detach) [-aP] [-E COMMAND] [-s SESSION] [-t CLIENT]`**\
  Send a client away, all but that one with `-a`, or all of a session. `-P` ends its shell too, and `-E` runs a command in its place.

- **`switch-client (switchc) [-ElnprZ] [-c CLIENT] [-t SESSION] [-T TABLE]`**\
  Show another session: the last one, the next, or the previous. `-r` changes whether it only looks. `-T` makes the next key come from another table.

- **`has-session (has) [-t SESSION]`**\
  End with status 0 if the session is there, and with 1 if not.

- **`rename-session (rename) [-t SESSION] NAME`**\
  Name a session.

- **`kill-session [-aC] [-t SESSION]`**\
  End a session, or all others with `-a`. `-C` only clears its alerts.

- **`list-sessions (ls) [-F FORMAT] [-f FILTER]`**, **`list-clients (lsc) [-F FORMAT] [-f FILTER] [-t SESSION]`**\
  Print a line for each. `-F` says what of it, and `-f` which.

- **`refresh-client (refresh) [-cDlLRSU] [-A PANE:STATE] [-B NAME:WHAT:FORMAT] [-C SIZE] [-f FLAGS] [-r PANE:REPORT] [-t CLIENT] [ADJUSTMENT]`**\
  Draw again, with `-S` the status line alone. `-L`, `-R`, `-U`, and `-D` move the shown part of a large window, and `-c` lets it follow the cursor. `-l` asks the terminal for its clipboard, and `-f` sets flags as attach-session does. `-A`, `-B`, `-C`, and `-r` are for [Control mode](#control-mode).

- **`suspend-client (suspendc) [-t CLIENT]`**\
  Stop a client as Ctrl-z stops a program.

- **`lock-client (lockc)`**, **`lock-session (locks)`**, **`lock-server (lock)`**\
  Run the command of the option lock-command in one terminal, those of a session, or all.

- **`server-access [-adlrw] [USER]`**\
  Let another user of this machine in with `-a`, and out with `-d`. With `-r` such a user can only look, with `-w` do all that you can, and `-l` lists them. The socket has to be open to them too, as chmod makes it. Who may write can run programs as you. `-r` and `-d` count at once: what such a user asked for and what still waits does not run.

- **`start-server (start)`**, **`kill-server`**\
  Start the server, or end it with all sessions.

### Windows

- **`new-window (neww) [-abdkPS] [-c FOLDER] [-e NAME=VALUE] [-F FORMAT] [-n NAME] [-t WINDOW] [COMMAND]`**\
  Open a window. `-a` and `-b` put it after or before the target, `-d` does not go there, `-k` takes the place of one with that number, and `-S` goes to one that has the name.

- **`select-window (selectw) [-lnpT] [-t WINDOW]`**\
  Go to a window: the last one with `-l`, the next with `-n`, or the previous with `-p`. `-T` goes to the last one when it is there already.

- **`next-window (next) [-a] [-t SESSION]`**, **`previous-window (prev) [-a] [-t SESSION]`**, **`last-window (last) [-t SESSION]`**\
  Go to a window beside this one, or to the one shown before it. `-a` stops only at one with an alert.

- **`rename-window (renamew) [-t WINDOW] NAME`**\
  Name a window, which then keeps the name.

- **`kill-window (killw) [-a] [-t WINDOW]`**\
  End a window, or all others.

- **`move-window (movew) [-abdkr] [-s WINDOW] [-t WINDOW]`**, **`link-window (linkw) [-abdk] [-s WINDOW] [-t WINDOW]`**\
  Give a window another number or session, or show it in a second place. `-r` numbers them again without gaps.

- **`unlink-window (unlinkw) [-k] [-t WINDOW]`**\
  Take a window out of one of its places. `-k` ends it if it has no other.

- **`swap-window (swapw) [-d] [-s WINDOW] [-t WINDOW]`**\
  Let two windows change places. `-d` stays where it is.

- **`find-window (findw) [-CiNrTZ] [-t PANE] TEXT`**\
  Show the windows with a text in their contents, name, or title, or in those chosen with `-C`, `-N`, and `-T`. `-i` ignores case, and `-r` takes a regular expression.

- **`resize-window (resizew) [-aADLRU] [-x WIDTH] [-y HEIGHT] [-t WINDOW] [ADJUSTMENT]`**\
  Size a window by hand. `-A` and `-a` take the size of its largest or smallest session.

- **`respawn-window (respawnw)`**, **`respawn-pane (respawnp) [-k] [-c FOLDER] [-e NAME=VALUE] [-t TARGET] [COMMAND]`**\
  Run a command again where one has ended. `-k` ends one that still runs.

- **`list-windows (lsw) [-a] [-F FORMAT] [-f FILTER] [-t SESSION]`**\
  Print a line for each window of a session, or of all with `-a`.

### Panes

- **`split-window (splitw) [-bdefhIPvZ] [-c FOLDER] [-e NAME=VALUE] [-F FORMAT] [-l SIZE] [-t PANE] [COMMAND]`**\
  Split a pane, side by side with `-h`. `-l` is a size in lines or columns, or a share with %. `-b` puts the new one before, `-f` splits the whole window, `-Z` keeps it large, and `-I` shows what comes from standard input.

- **`select-pane (selectp) [-DdeLlMmRUZ] [-T TITLE] [-t PANE]`**\
  Go to a pane, or to one beside it with `-L`, `-R`, `-U`, and `-D`. `-m` marks it, `-M` clears the mark, `-d` and `-e` turn off its input or on, and `-T` gives it a title.

- **`last-pane (lastp) [-deZ] [-t WINDOW]`**\
  Go to the pane used before this one. `-d` and `-e` turn off its input or on, and `-Z` keeps a large pane large.

- **`kill-pane (killp) [-a] [-t PANE]`**\
  End a pane, or all others.

- **`resize-pane (resizep) [-DLMRTUZ] [-x WIDTH] [-y HEIGHT] [-t PANE] [ADJUSTMENT]`**\
  Move a border, set a size in cells or with %, or let the pane fill the window with `-Z`. `-T` drops the lines below the cursor.

- **`swap-pane (swapp) [-dDUZ] [-s PANE] [-t PANE]`**, **`rotate-window (rotatew) [-DUZ] [-t WINDOW]`**\
  Swap two panes, or a pane with the one after or before, or move all round.

- **`break-pane (breakp) [-abdP] [-F FORMAT] [-n NAME] [-s PANE] [-t WINDOW]`**\
  Move a pane to a new window.

- **`join-pane (joinp)`**, **`move-pane (movep) [-bdfhv] [-l SIZE] [-s PANE] [-t PANE]`**\
  Split a pane and put another one there.

- **`select-layout (selectl) [-Enop] [-t PANE] [LAYOUT]`**, **`next-layout (nextl)`**, **`previous-layout (prevl) [-t WINDOW]`**\
  Arrange the panes as even-horizontal, even-vertical, main-horizontal, main-horizontal-mirrored, main-vertical, main-vertical-mirrored, or tiled, or as a layout that list-windows printed. `-E` evens out the panes beside the target, and `-o` goes back by one change.

- **`display-panes (displayp) [-bN] [-d TIME] [-t CLIENT] [COMMAND]`**\
  Show the number of each pane, and go to one that is typed. %% in COMMAND stands for its ID.

- **`pipe-pane (pipep) [-IOo] [-t PANE] [COMMAND]`**\
  Give what a pane shows from now on to a command, such as cat >> log. Without a command, stop. `-I` types what the command prints, and `-o` starts it only if there is none.

- **`list-panes (lsp) [-as] [-F FORMAT] [-f FILTER] [-t WINDOW]`**\
  Print a line for each pane of a window, of a session with `-s`, or of all with `-a`.

- **`clear-history (clearhist) [-H] [-t PANE]`**\
  Drop the history. `-H` forgets links too.

- **`clock-mode [-t PANE]`**, **`copy-mode [-deHMuq] [-s PANE] [-t PANE]`**\
  Show a clock, or start copy mode. `-u` and `-d` scroll by a page, `-e` leaves at the bottom, `-H` hides the position, `-s` shows another pane, and `-q` leaves.

### Scripts

- **`send-keys (send) [-FHKlMRX] [-c CLIENT] [-N COUNT] [-t PANE] KEY...`**\
  Type into a pane. A word that names a key, such as Enter, C-c, or Up, is that key, and any other is typed as it is. `-l` takes all words as text, and `-H` as numbers of characters in hexadecimal. `-X` runs an action of copy mode. `-K` gives the keys to the client, as if typed there. `-R` resets the terminal of the pane.

- **`send-prefix [-2] [-t PANE]`**\
  Type the prefix, or the second one.

- **`capture-pane (capturep) [-aCeJNpPqT] [-b BUFFER] [-E LINE] [-S LINE] [-t PANE]`**\
  Copy what a pane shows, to a buffer, or to standard output with `-p`. `-S` and `-E` are the first and the last line: 0 is the first one shown, negative ones are in the history, and `-` is its start or the end of the screen. `-e` keeps colors as escape sequences, `-C` writes those as octal, `-J` joins lines that wrapped, `-N` keeps spaces at the end of lines, `-T` leaves out cells that were never written, and `-a` takes the screen that a full-screen program covers. `-P` takes only what the program began and has not ended, such as half of an escape sequence.

- **`display-message (display) [-aIlNpv] [-c CLIENT] [-d TIME] [-F FORMAT] [-t PANE] [MESSAGE]`**\
  Show a line, or print it with `-p`. Formats in it are replaced, unless `-l` is there. `-a` lists all variables, `-v` tells step by step how the format was worked out, and `-I` gives standard input to an empty pane.

- **`run-shell (run) [-bC] [-c FOLDER] [-d SECONDS] [-t PANE] [COMMAND]`**\
  Run a shell command and show what it prints. `-b` does not wait for it, `-d` waits first, and `-C` runs a command of tmux.

- **`if-shell (if) [-bF] [-t PANE] CONDITION COMMAND [COMMAND]`**\
  Run the first command if a shell command succeeds, and else the second. With `-F` the condition is a format, which holds when it is neither empty nor 0.

- **`wait-for (wait) [-L|-S|-U] CHANNEL`**\
  Wait until another wait-for `-S` gives the same name. `-L` and `-U` lock a channel and unlock it.

- **`source-file (source) [-Fnqv] [-t PANE] FILE...`**\
  Run the commands of files, whose names can be patterns, or of standard input for `-`. `-n` only reads them, `-q` says nothing of missing ones, and `-v` prints the commands.

- **`set-environment (setenv) [-Fhgru] [-t SESSION] NAME [VALUE]`**, **`show-environment (showenv) [-hgs] [-t SESSION] [NAME]`**\
  Set, remove, or show variables of a session, or those of all with `-g`. New programs get them. `-r` keeps a variable from new programs, `-h` from programs but not from formats, and `-s` prints commands for a shell.

- **`set-hook [-agpRuw] [-t PANE] HOOK [COMMAND]`**, **`show-hooks [-gpw] [-t PANE]`**\
  Run a command at an event. See [Hooks](#hooks).

- **`show-messages (showmsgs) [-JT] [-t CLIENT]`**\
  Print the messages so far, the shell commands that run with `-J`, or what is known of the terminals with `-T`.

### Buffers

- **`set-buffer (setb) [-aw] [-b NAME] [-n NEW-NAME] [-t CLIENT] TEXT`**\
  Keep a text, add to one with `-a`, or rename one. `-w` gives it to the clipboard of the terminal too.

- **`load-buffer (loadb) [-b NAME] [-t CLIENT] FILE`**, **`save-buffer (saveb) [-a] [-b NAME] FILE`**\
  Read a file into a buffer, or write one, with `-` for standard input or output. `-a` adds to the file.

- **`show-buffer (showb) [-b NAME]`**, **`list-buffers (lsb) [-F FORMAT] [-f FILTER]`**, **`delete-buffer (deleteb) [-b NAME]`**\
  Print a buffer, print a line for each, or delete one. Without a name, it is the last one.

- **`paste-buffer (pasteb) [-dpr] [-s SEPARATOR] [-b NAME] [-t PANE]`**\
  Type a buffer into a pane. A line end becomes Enter, or the separator, or stays with `-r`. `-p` tells the program that it is pasted, if it asked for that, and `-d` deletes the buffer then.

### Asking and choosing

- **`command-prompt [-1bFkiN] [-I INPUTS] [-p PROMPTS] [-t CLIENT] [-T TYPE] [COMMAND]`**\
  Ask at the bottom, and run a command with the answer for %% and, with several prompts, %1 to %9. `-1` takes one key, `-k` its name, and `-N` digits. `-i` runs the command at each change. TYPE is the history: command, search, target, or window-target.

- **`confirm-before (confirm) [-by] [-c KEY] [-p PROMPT] [-t CLIENT] COMMAND`**\
  Ask before a command runs. `-y` also takes Enter for yes.

- **`display-menu (menu) [-MO] [-b LINES] [-c CLIENT] [-C CHOICE] [-H STYLE] [-s STYLE] [-S STYLE] [-t PANE] [-T TITLE] [-x POSITION] [-y POSITION] NAME KEY COMMAND...`**\
  Show a menu. An empty name is a line between entries, and a `-` before one turns it off. A position is a number, or C, R, P, M, W, or S for the middle, the right side, the pane, the mouse, the window, and the line beside the status line. `-O` keeps it open when the button is let go.

- **`display-popup (popup) [-BCE] [-b LINES] [-c CLIENT] [-d FOLDER] [-e NAME=VALUE] [-h HEIGHT] [-s STYLE] [-S STYLE] [-t PANE] [-T TITLE] [-w WIDTH] [-x POSITION] [-y POSITION] [COMMAND]`**\
  Run a program in a box over the panes. `-E` closes it with the program, `-EE` only if that succeeded, `-B` leaves out the border, and `-C` closes one that is open. The left button at the border moves the box, and at the lower right corner changes its size. The right button at the border, or beside the box, opens a menu: close the box, paste, fill the screen, put it in the middle, or make its program a pane of the window. If the box is closed before its program ends, the status of display-popup is 129.

- **`choose-tree [-GNrswZ]`**, **`choose-client`**, **`choose-buffer [-NrZ] [-F FORMAT] [-f FILTER] [-K FORMAT] [-O ORDER] [-t PANE] [COMMAND]`**\
  Pick from a list in the pane. Enter takes the line, x ends or deletes it, t tags it, X does that to all tagged, f filters, O changes the order, r turns it round, v shows the preview or not, C-s searches, and : types a command for the tagged ones. `-s` and `-w` start with sessions or windows folded, and `-N` without the preview. In choose-buffer, e opens the buffer in the editor of the option editor, and what is saved there takes its place when the editor ends with status 0. With another status the buffer stays as it was. If the buffer has another text by then or is gone, or if the editor was cut off, the text is in a new buffer, and a message names that.

- **`customize-mode [-NZ] [-F FORMAT] [-f FILTER] [-t PANE]`**\
  Look through all options and keys in the pane, and change them. Right opens a part and Left closes it. Enter or s sets an option for the pane, window, or session, w for the window, and S for all. u takes a value or a key away, and d brings back the first one. t tags, U and D do that to all that is tagged, / searches, f filters, H leaves out what is not set here, and v shows the description or not, as `-N` does. `-Z` makes the pane large. A format has the variables `option_name`, `option_value`, `option_unit`, `option_scope`, `option_is_global`, `option_is_array`, `is_option`, `is_key`, `key_table`, `key_string`, `key_command`, `key_note`, and `key_repeat`.

- **`show-prompt-history (showphist)`**, **`clear-prompt-history (clearphist) [-T TYPE]`**\
  Print what was typed at prompts, or forget it.

### Keys

- **`bind-key (bind) [-nr] [-T TABLE] [-N NOTE] KEY [COMMAND]`**\
  Give a key after the prefix a command. `-n` is for a key without the prefix. `-r` lets it repeat for a moment without another prefix. `-T` is a table of your own, which switch-client `-T` turns on. A key is a character, a name such as F5, Enter, Escape, Tab, BSpace, PPage, or Up, or one of them after C-, M-, or S-, for Ctrl, Alt, and Shift.

- **`unbind-key (unbind) [-anq] [-T TABLE] KEY`**\
  Take a command from a key, or all with `-a`.

- **`list-keys (lsk) [-1aN] [-P TEXT] [-T TABLE] [KEY]`**, **`list-commands (lscm) [-F FORMAT] [COMMAND]`**\
  Print the keys with their commands, or with `-N` their notes, or all commands with their flags.

### Options

- **`set-option (set) [-aFgopqsuUw] [-t PANE] OPTION [VALUE]`**\
  Set an option of a session, or with `-g` the one that all sessions have who set nothing else. `-w` and `-p` are for a window or a pane, and `-s` for the server. For an option that is known, tmux finds these itself. `-u` takes a value back, `-a` adds to it, `-o` keeps one that is there, and `-F` replaces formats in it now. A name that starts with @ is an option of your own.

- **`set-window-option (setw) [-aFgoqu] [-t WINDOW] OPTION [VALUE]`**\
  The same as set-option `-w`.

- **`show-options (show) [-AgHpqsvw] [-t PANE] [OPTION]`**, **`show-window-options (showw) [-gv] [-t WINDOW] [OPTION]`**\
  Print options, their values alone with `-v`, and those from above with `-A`.

## Control mode

With `-C`, tmux does not draw. A program writes commands to its standard input, one in a line, and reads lines from its standard output, so that it can show each pane in a window of its own. An empty line detaches it. With `-CC`, the terminal gets no echo, and all is between ESC P1000p and ESC \\, by which a terminal program knows what follows.

Each command has an answer: what it prints, between %begin and %end, or %error if it failed. These three lines have the time, the number of the command, and flags, where 1 stands for a command from this client. Between two answers, lines that start with % tell what happened. \$, @, and % begin the IDs of sessions, windows, and panes. A line of a pane or a buffer within an answer can look like any of these, and only the %end or %error with the time and the number of its %begin ends it. What a program of run-shell or if-shell prints, and what became of a file, comes after the answer.

- **`%output PANE TEXT`**, **`%extended-output PANE AGE ... : TEXT`**\
  A program wrote this. Characters below the space and \\ are \\ and three octal digits. The second one comes with pause-after, and has the milliseconds that the text waited.

- **`%pause PANE`**, **`%continue PANE`**\
  The client gets no more of this pane, because it was too slow, or gets it again.

- **`%layout-change WINDOW LAYOUT VISIBLE-LAYOUT FLAGS`**\
  The panes of a window have other places or sizes.

- **`%window-add WINDOW`**, **`%window-close WINDOW`**, **`%window-renamed WINDOW NAME`**, **`%window-pane-changed WINDOW PANE`**\
  A window of the session came, went, or has another name or pane. %unlinked-window-add, %unlinked-window-close, and %unlinked-window-renamed are for those of other sessions.

- **`%session-changed SESSION NAME`**, **`%client-session-changed CLIENT SESSION NAME`**, **`%client-detached CLIENT`**\
  This client shows another session, or another client does, or is gone.

- **`%session-renamed SESSION NAME`**, **`%sessions-changed`**, **`%session-window-changed SESSION WINDOW`**\
  A session has another name, one came or went, or one shows another window.

- **`%pane-mode-changed PANE`**, **`%paste-buffer-changed NAME`**, **`%paste-buffer-deleted NAME`**\
  A pane began or left copy mode or another mode, or a buffer came, changed, or went.

- **`%subscription-changed NAME SESSION WINDOW INDEX PANE ... : VALUE`**\
  A format of refresh-client `-B` has another value. `-` stands for what it is not about.

- **`%message TEXT`**, **`%config-error TEXT`**, **`%exit [REASON]`**\
  display-message to this client, a mistake in a configuration file, and the end.

refresh-client has flags for such a client. `-C` 90x30 says how large its windows are, and `-C` `@1:90x30` how large one is. `-A` '%0:off' stops the output of a pane for this client, on starts it, pause stops it until continue. `-B` NAME:WHAT:FORMAT asks once a second for the value of a format, where WHAT is a pane, a window, %\* or @\* for all of the session, or nothing for the session, and `-B` NAME ends that. `-r` gives a pane the answer of the terminal about its colors. `-f` sets no-output, `pause-after=SECONDS`, which pauses a pane whose output waits longer, and wait-exit, which keeps the client after %exit until its input ends or has an empty line.

The program can read as slowly as it likes. Nobody else waits for it. When output has waited for 5 minutes, or 256 MiB wait, the client is sent away with the reason that it is too far behind, unless pause-after pauses the pane first. Its next command waits while 64 MiB of answers do, and with more than 64 MiB of commands that have not run it is sent away.

## Options of sessions, windows, and panes

show `-g`, show `-gw`, and show `-s` list all options with their values. A flag is on or off, and set without a value turns it. Times are in milliseconds where no other unit is named. A name with \[] is a list, whose entries are set as name\[3], or all at once with a separator between them.

### Server

- **`backspace`**\
  The key that Backspace sends.

- **`buffer-limit`**, **`message-limit`**, **`prompt-history-limit`**\
  How many buffers, messages, and typed lines are kept.

- **`command-alias[]`**\
  Names of your own for commands, as in `zoom="resize-pane -Z"`.

- **`copy-command`**\
  What gets a text that copy mode copies.

- **`default-terminal`**\
  TERM for programs. It should be tmux, screen, or one of their kinds, because that is what a pane understands.

- **`editor`**\
  The command that programs find in EDITOR and tmux starts with. VISUAL or EDITOR sets it.

- **`escape-time`**, **`prefix-timeout`**\
  How long to wait for what follows an Esc that begins a key, and for a key after the prefix, where 0 waits for ever.

- **`exit-empty`**, **`exit-unattached`**\
  End the server when it has no sessions, or no clients.

- **`extended-keys`**, **`extended-keys-format`**\
  Give programs that ask for it, or all with always, keys such as Ctrl-Shift-A, in the form csi-u or xterm.

- **`focus-events`**\
  Tell programs when their pane becomes the active one.

- **`history-file`**\
  Where to keep what is typed at prompts.

- **`set-clipboard`**\
  Give copies to the clipboard of the terminal: off, external for those of tmux alone, or on for those of programs too.

- **`terminal-features[]`**\
  What terminals can do that terminfo does not say, as a pattern for TERM and names with : between them: 256, bpaste, ccolour, clipboard, cstyle, extkeys, focus, hyperlinks, ignorefkeys, margins, mouse, osc7, overline, rectfill, RGB, strikethrough, sync, title, and usstyle.

- **`terminal-overrides[]`**\
  Entries of terminfo to change, in the same form, with `name=value`, or name@ to take one away.

- **`user-keys[]`**\
  Sequences of a terminal that become the keys User0, User1, and so on.

### Session

- **`activity-action`**, **`bell-action`**, **`silence-action`**\
  In which windows an alert counts: none, any, current, or other.

- **`assume-paste-time`**\
  Keys that come faster than this are taken as pasted, and none of them as the prefix.

- **`base-index`**, **`renumber-windows`**\
  The number of the first window, and whether the others move up when one ends.

- **`default-command`**, **`default-shell`**\
  What a new window runs. Without the first, it is a login shell.

- **`default-size`**\
  The size of the windows of a session that no client shows. With window-size latest, a new window has the size of a client even then.

- **`destroy-unattached`**, **`detach-on-destroy`**\
  End a session with its last client: off, on, keep-last, or keep-group. What a client does when its session ends: on leaves, off shows another, and there are no-detached, previous, and next.

- **`display-panes-active-colour`**, **`display-panes-colour`**, **`display-panes-time`**, **`display-time`**\
  Colors and time of the numbers of panes, and the time that a message stays. 0 waits for a key.

- **`history-limit`**\
  Lines of history that a new pane keeps.

- **`key-table`**\
  The table that a key is looked up in first.

- **`lock-after-time`**, **`lock-command`**\
  Lock after so many seconds without a key, and the command that does it. It is lock `-np` at first, which is not in Wonderland.

- **`message-command-style`**, **`message-line`**, **`message-style`**\
  How messages and prompts look, and which status line they take.

- **`mouse`**\
  Use the mouse.

- **`prefix`**, **`prefix2`**\
  The key before the others, and a second one. None is no key.

- **`repeat-time`**\
  How long a key bound with `-r` can follow without the prefix.

- **`set-titles`**, **`set-titles-string`**\
  Set the title of the terminal, and to what.

- **`status`**, **`status-position`**, **`status-interval`**, **`status-justify`**\
  How many status lines there are, from off to 5, where they are, after how many seconds they are drawn again, and where the windows stand in them: left, centre, right, or absolute-centre.

- **`status-left`**, **`status-left-length`**, **`status-left-style`**, **`status-right`**, **`status-right-length`**, **`status-right-style`**\
  The text at each side, its greatest width, and its style.

- **`status-bg`**, **`status-fg`**, **`status-style`**, **`status-format[]`**, **`status-keys`**\
  The colors, the whole of each line as a format, and the keys at prompts, emacs or vi.

- **`update-environment[]`**\
  Variables that a session takes from each client that shows it.

- **`visual-activity`**, **`visual-bell`**, **`visual-silence`**\
  Say an alert with a message, on, in place of a bell, off, or with both.

- **`word-separators`**\
  What ends a word in copy mode.

### Window

- **`aggressive-resize`**, **`window-size`**\
  A window that several clients show has the size of the largest, the smallest, or the latest one, or stays as resize-window made it with manual. With aggressive-resize, only clients count that look at it. A window that no client has in front of it keeps its size until one does, so its programs are not told of sizes in between.

- **`automatic-rename`**, **`automatic-rename-format`**\
  Name windows after the program that runs in them.

- **`clock-mode-colour`**, **`clock-mode-style`**\
  The clock, with 12 or 24 hours.

- **`copy-mode-match-style`**, **`copy-mode-current-match-style`**, **`copy-mode-mark-style`**, **`mode-style`**, **`wrap-search`**\
  How copy mode shows what was found, the marked line, and the selection, and whether a search goes on at the other end.

- **`fill-character`**\
  What fills the part of a terminal that a smaller window leaves.

- **`main-pane-height`**, **`main-pane-width`**, **`other-pane-height`**, **`other-pane-width`**\
  The sizes for layouts with a large pane, in cells or with %.

- **`menu-style`**, **`menu-selected-style`**, **`menu-border-style`**, **`menu-border-lines`**, **`popup-style`**, **`popup-border-style`**, **`popup-border-lines`**\
  Menus and popups. Lines are single, rounded, double, heavy, simple, padded, or none.

- **`mode-keys`**\
  The keys of copy mode and lists, emacs or vi.

- **`monitor-activity`**, **`monitor-bell`**, **`monitor-silence`**\
  Raise an alert for output, for a bell, or after so many seconds without output.

- **`pane-base-index`**\
  The number of the first pane.

- **`pane-border-style`**, **`pane-active-border-style`**, **`pane-border-lines`**, **`pane-border-indicators`**\
  Borders. Lines are single, double, heavy, simple, or number, and the active pane is shown by colour, arrows, both, or not, off.

- **`pane-border-status`**, **`pane-border-format`**\
  A line with a text for each pane, at its top or bottom.

- **`window-status-format`**, **`window-status-style`**, **`window-status-separator`**\
  A window in the status line, and what stands between two. The current one has window-status-current-format and window-status-current-style, and window-status-last-style, window-status-activity-style, and window-status-bell-style come over the style of others.

### Pane

These can also be set for a window, for all its panes.

- **`allow-passthrough`**\
  Let programs write to the terminal itself, with on from a pane that is shown, and with all from any.

- **`allow-rename`**, **`allow-set-title`**\
  Let programs name their window, or their pane.

- **`alternate-screen`**\
  Give full-screen programs a screen of their own, which goes away with them.

- **`cursor-colour`**, **`cursor-style`**\
  The cursor, if the program says nothing: default, block, underline, or bar, or one of them after blinking-.

- **`pane-colours[]`**\
  Colors to use for those with the numbers 0 to 255.

- **`remain-on-exit`**, **`remain-on-exit-format`**\
  Keep a pane when its program ends, or only when it failed, and what it says then.

- **`scroll-on-clear`**\
  Keep in the history what a program clears from the screen.

- **`synchronize-panes`**\
  Give what is typed to all panes of the window that have it on.

- **`window-style`**, **`window-active-style`**\
  Colors of a pane where the program sets none, and of the active one.

## Formats

A format is a text with variables in it, for `-F`, for the status line, and for messages.

- **`#{name}`**\
  The variable name, the value of an option, or a variable of the environment. #S, #W, #I, #P, #D, #F, #T, #H, and #h are `session_name`, `window_name`, `window_index`, `pane_index`, `pane_id`, `window_flags`, `pane_title`, host, and `host_short`.

- **`#{?name,yes,no}`**\
  The first text if name is neither empty nor 0, and else the second. #, and #} are those characters themselves.

- **`#{==:a,b}`**\
  1 if two texts are the same, and else 0. There are !=, \<, >, \<=, >=, and || and && for two conditions.

- **`#{m:pattern,text}`**, **`#{C:pattern}`**\
  1 if the text matches, or the line of the pane that does. m/r takes a regular expression, and i after it ignores case.

- **`#{e|+:a,b}`**\
  Numbers: +, `-`, \*, /, m, and the comparisons. #{e|\*|f|2:a,b} has 2 digits after the point.

- **`#{=20:name}`**, **`#{=-20:name}`**, **`#{=/20/...:name}`**, **`#{p20:name}`**\
  At most 20 columns from the start or the end, with a mark where something was cut, or at least 20. n: is the length, and w: the width.

- **`#{t:name}`**, **`#{t/p:name}`**, **`#{t/f/%H#:%M:name}`**\
  A time as a text, a short one, or in a format of strftime(3).

- **`#{b:name}`**, **`#{d:name}`**, **`#{q:name}`**, **`#{l:text}`**, **`#{a:number}`**, **`#{c:color}`**\
  The last part of a path, its folder, a text safe for a shell, the text as it is, the character with a number, and a color as six digits.

- **`#{s/a/b/:name}`**\
  Put b for each match of the regular expression a, where \\1 is its first group.

- **`#{E:name}`**, **`#{T:name}`**\
  Replace formats in the value too, and with T also the marks of strftime(3).

- **`#{S:format}`**, **`#{W:format}`**, **`#{P:format}`**, **`#{L:format}`**, **`#{N/w:name}`**\
  The format for each session, window, pane, or client. A second one after a comma is for the current one. N/w and N/s say whether a window or a session has that name.

- **`#(command)`**\
  The last line that a shell command printed. The status line runs it again at each status-interval.

Colors stand in a text as `#[fg=red,bg=colour24,bold]`. In the status line, `#[align=right]`, `#[list=on]`, `#[range=left]`, and `#[fill=blue]` say where a part goes, which part is the list of windows, what a click there means, and the color of the rest. display-message `-a` prints all variables with their values, and list-sessions, list-windows, and list-panes take those of what they list.

## Styles

A style is default or a list with commas or spaces: fg=, bg=, and us= for the text, the background, and the underline, and bold, dim, italics, underscore, double-underscore, curly-underscore, dotted-underscore, dashed-underscore, blink, reverse, hidden, strikethrough, overline, and acs, each turned off with no before it. none turns all of them off.

A color is black, red, green, yellow, blue, magenta, cyan, or white, also with bright before it, colour0 to colour255, #rrggbb, a name of X11 such as orange, default, or terminal.

## Configuration file

It has commands of tmux, one or more in a line.

- **`# text`**\
  A comment. A \\ at the end of a line goes on in the next one.

- **`'text'`**, **`"text"`**, **`{commands}`**\
  Quotes keep a text together. In the second kind, and outside quotes, `$NAME`, \~, and \\n, \\t, \\e, \\u1234, and \\101 stand for something else. Braces hold commands over several lines, for bind-key and if-shell for instance.

- **`NAME=VALUE`**, **`%hidden NAME=VALUE`**\
  Set a variable for the rest of the file and for programs, or for the file alone.

- **`%if FORMAT`**, **`%elif FORMAT`**, **`%else`**, **`%endif`**\
  Read lines only if a format holds, for instance %if #{==:#{host},desk}.

A mistake in the syntax leaves out the whole file, and one in a command leaves out that command. The first client shows them.

## Hooks

set-hook `-g` NAME COMMAND runs a command when something happens. NAME is after- and one of many commands, such as after-new-window, or one of alert-activity, alert-bell, alert-silence, client-active, client-attached, client-detached, client-focus-in, client-focus-out, client-resized, client-session-changed, command-error, pane-died, pane-exited, pane-focus-in, pane-focus-out, pane-mode-changed, pane-set-clipboard, pane-title-changed, session-closed, session-created, session-renamed, session-window-changed, window-layout-changed, window-linked, window-pane-changed, window-renamed, window-resized, and window-unlinked. #{hook}, `#{hook_session_name}`, `#{hook_window}`, `#{hook_pane}`, and `#{hook_client}` say about what. set-hook `-R` runs a hook at once.

## Panes as terminals

TERM in a pane is tmux-256color, and what that entry of terminfo promises works: 256 colors and 24-bit ones, styled underlines, links, titles, the mouse, a screen for full-screen programs, lines drawn with the VT100 set, and bracketed paste. What the outer terminal cannot do is left out or put in another way, such as a near color. A pane in a terminal that says nothing about 24-bit color shows them with the 256.

What scrolls off the top goes to the history of the pane. It is wrapped again when the pane gets another width.

A program can show a picture as sixels. It lies on the cells where it was drawn, scrolls with them, and is cut to the pane; of a picture that is higher than the pane, the end is shown. What is written over it hides those rows of the picture that it touches. The history, copy mode, and a pane that got another size do not have it. A client whose terminal says that it has sixels, or whose terminal-features have sixel, draws the picture in the size of its own cells. Others show SIXEL IMAGE with the columns and rows that it takes, and so does a picture that would make those that are drawn at once larger than 16,777,216 points together.

## Files

- **`/etc/tmux.conf`**, **`~/.tmux.conf`**, **`~/.config/tmux/tmux.conf`**\
  Read in this order when the server starts, all that there are. `XDG_CONFIG_HOME` can name another folder than `~/.config`.

- **`/tmp/tmux-UID/default`**\
  The socket. Its folder belongs to the user and nobody else can open it. tmux refuses another one.

## Environment

- **`TMUX`**\
  Set in panes, with the socket, the ID of the server, and the session. tmux then talks to that server, and does not show a session within itself.

- **`TMUX_PANE`**\
  Set in panes, with the ID of the pane.

- **`TMUX_TMPDIR`**\
  The folder for sockets in place of `/tmp`.

- **`TERM`**\
  The terminal. Without a way to move the cursor, as with `TERM=dumb`, no session is shown.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  Whether the terminal shows UTF-8.

- **`SHELL`**, **`VISUAL`**, **`EDITOR`**\
  The shell for panes, and the keys: vi in one of the last two gives those of vi.

## Exit status

1 after a mistake, when has-session finds nothing, or when the server is gone, and 0 otherwise. A command given to run-shell without `-b` passes on its own status when tmux was run for it alone.

## Notes

tmux does a few things in another way than the original, on purpose.

`Safety.` The file of history-file can be read by its user only. A client shows an error for a server of the original on the same socket, and leaves that server alone, as the original does not understand this one either. Control characters in names of sessions, windows, and buffers are shown as octal numbers, and those from 128 to 159 in the output of a program are dropped, so they do nothing to the terminal. The private characters U+10FF80 to U+10FFFF, with which tmux itself keeps bytes that are no text, show as U+FFFD when a program prints them. Links lose their control characters, and #{q:} puts the end of a line in quotes, so that a name cannot start a command of its own. What a format puts in a command of a menu, a prompt, a hook, or run-shell `-C` is only text there: Copy Line also copies a line such as `-nwork`. A program that prints more than it lets a client show is slowed down, and so is no other pane. Many bells at once ring once for each time that the screen is drawn.

A file at the path of the socket that is no socket stays, as does a link, and tmux says so and ends with status 1. The server and the programs in its panes get none of the files that were open in the program that started the server. When the server is killed, each client still puts its terminal back in order.

The client gives its terminal to the server, which then reads and writes it without a detour. It does so only when both are processes of the same user. Between two users, such as root at the session of someone else, the client keeps the terminal and passes the text on, and the server never has it. No log follows a link, and nobody but its user can read it.

Before the client says anything, it asks the system whose process has the other end of the socket. It goes on when that is the user or root. With the server of anybody else it speaks only when `-S` names the socket, and not when `$TMUX`, `-L`, or the usual path leads there.

A user with `-r` at server-access sees the session and can leave it, switch to another one, and list clients, as [Limits](#limits) says. What a user asks for is judged when it runs, and not when it was sent.

`Control mode.` A notification that would say the same twice at once is said once, but for a window that goes from two places. Errors of a file that source-file reads stand within the answer to it. A pipe that nobody writes to or reads keeps only the command waiting that has it, and not the server. A client that gets no thread says so and ends. Prompts, menus, and popups do nothing in such a client. The end of a line in %message is \\012, and control characters in the name of a buffer are written so too.

`Screens.` Lines drawn with the VT100 set are captured as line characters, and not as letters between shifts. The history stays in reach while a full-screen program covers it. A wide character that a narrower screen cuts off goes away whole. After a picture character whose width terminals disagree about, the cursor is set again, so that the rest of the line is in its place. In a tree, a mark shows at once. The place in the history stays in the corner after a new size.

`Keys.` Several keys that arrive at once in a prompt all count. Clicks on different places or panes are no double click. C-BSpace is a key. list-keys writes Shift-Tab as BTab, control characters in small letters, as in C-a, and `--` before a text that begins with a dash. The style of a pane is worked out anew each time that it is drawn, where the original goes on with an old one after some changes.

`Commands.` A new window has the name of its program from the start. kill-window `-a` spares a window also where it is linked a second time. After a mistake, the exit status is 1 also when a later command ends the server. The variables of buffers are not among those that display-message `-a` prints, and `#{copy_cursor_line}` does not have the place in the corner in it. When save-buffer or load-buffer cannot use its file, the commands after it do not run, so that a buffer that was not saved is not deleted. In customize-mode, an option of your own shows once and with the place that it is set at, and the selection stays where it was when something goes away. A command of pipe-pane gets everything that the pane wrote, also when the pipe is turned off right after. When a window in a group of sessions gets another number, the other sessions stay with the window that they show, and not with its number.

`Unchanged.` The option xterm-keys and the flag `-q` are taken and do nothing, as in the original. The features margins and rectfill say what this tmux has no use for.

## Limits

A user with `-r` at server-access can do less than in the original. The commands are attach-session, detach-client, switch-client, and list-clients, for the client of that user alone, in control mode too. They cannot move the current window or pane of the owner, have no use for the mouse in menus and popups, and get no variables of the environment, options, buffers, or output of programs from a format, but only the names, numbers, and sizes of clients, sessions, windows, and panes.

When a client is killed with SIGKILL, the server puts its terminal right. A terminal that takes nothing for 5 seconds then keeps what was on it, and so does the terminal of a client of another user, and that of tmux `-CC` with its output in a pipe or a file, as the server never had those.

A character can have up to 6 marks on it. A program that does not read its input gets no more once 64 MiB wait for it, and neither does a command of pipe-pane. A client whose terminal is more than 16 MiB behind misses what programs put on the clipboard or pass through to it. A file that is no plain file, such as a pipe, gives at most 64 MiB, and the standard input of a client at most 256 MiB. Titles, names, and folders that a program sets are cut at 65,536 bytes. A width or a precision in a format is at most 10,000.

## Where it works

On macOS and FreeBSD, tmux works as on Linux. On Breenix, the name and the folder of the program that runs in a pane come from `/proc`, and stay as they were when it does not tell.

## Related

[ssh(1)](ssh.md), [nohup(1)](nohup.md), [setsid(1)](setsid.md), [bash(1)](bash.md), [vi(1)](vi.md), regex(7), glob(7), pty(7)

[Manual page](../../userland/man/pages/man1/tmux.1) · [All commands](README.md)
