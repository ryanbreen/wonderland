<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ex.1. Do not edit it by hand. -->

# ex

Edit text with line commands.

Compared with **Vim 9.1.1230**, the version in Debian 13, in all of its [86 test cases](../../userland/ex/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Lines](#lines) · [Commands](#commands) · [File names](#file-names) · [Patterns](#patterns) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Capitalize one word, remove the lines with another, and save the file.

```sh
printf '%s\n' '%s/one/ONE/g' 'g/two/d' wq | ex notes
```

## Usage

```
ex [-nNRZ] [-s | - | -v] [--clean | -u VIMRC] [--cmd COMMAND] [-c COMMAND | +COMMAND]
   [-S FILE] [-t TAG | -q [FILE]] [-w ROWS] [-w FILE | -W FILE] [FILE ...]
ex -r [FILE]
```

Read editing commands from a terminal, a script, or a pipe. They are the commands that [vi(1)](vi.md) takes after a colon, and a colon in front of one changes nothing. A command can take a range of lines, and several commands on a line are separated by |. On a terminal, ex prints the line that a change leaves, and visual starts vi on the same text.

A file starts at its last line. A range without a command prints its lines, and an empty line goes to the next line and prints it.

## Options

- **`-c COMMAND`**, **`+COMMAND`**\
  Run COMMAND once the first file is open. +LINE goes to that line, and + alone to the last one. Several of them run in the order in which they are given. One can have several lines, and the text for append comes from those, never from the input.

- **`--cmd COMMAND`**\
  Run COMMAND before the startup files are read, also with `-s`.

- **`-b`**, **`-m`**, **`-M`**\
  Read and write files as they are, write no file, or neither write a file nor change text. The options binary, write, and modifiable do so too.

- **`-r`**, **`-L`**\
  Recover the edits of FILE that were not saved when the editor or the system stopped, from the copy that [vi(1)](vi.md) describes under FILES. Without FILE, list the edits that can be recovered. A FILE without a copy gives status 2. On a terminal, ex adds each line that you type to the copy, also one for append before its end. The line goes to the disk at once if the last one did so more than a second before, or updatecount characters were typed since. With `-s`, ex keeps a copy only when the input ends with a change that was not saved. Vim leaves none then. A hangup ends ex with status 1, and the copy has the text that was not saved. If no folder for copies takes it, each unsaved text goes to ed.hup in the current folder, or else in the home directory, or to ed.hup.2 and so on if there is one.

- **`-R`**\
  Start read-only. Only w! writes the file.

- **`-s`**, **`-`**\
  Leave out prompts and notices, for a script. A lone `-` does so too. Input that is not a terminal does the same. Then only p, l, #, nu, z, set, and !COMMAND write something. What =, args, ls, reg, marks, f, messages, pwd, map, ver, and w !COMMAND would show is left out.

- **`-n`**, **`-N`**, **`-e`**, **`-E`**, **`-f`**, **`-h`**, **`-q`**, **`-U`**, **`-X`**, **`-Z`**, **`-i`**, **`--clean`**, **`--literal`**, **`--nofork`**, **`--noplugin`**, **`--not-a-term`**, **`--ttyfail`**\
  What they do in [vi(1)](vi.md).

- **`-S FILE`**\
  Run the commands in FILE once the first file is open, in the order in which it and those of `-c` are given.

- **`-t TAG`**\
  Open the file that defines TAG, and go to the definition.

- **`-u VIMRC`**\
  Read the settings in the file VIMRC instead of the files that [vi(1)](vi.md) names. NONE and NORC read none. With `-s` this is the only one that is read.

- **`-v`**\
  Start in vi.

- **`-w ROWS`**\
  Set the option window, which z uses, to a number of rows.

- **`-w FILE`**, **`-W FILE`**\
  Append what is typed to FILE, or replace FILE with it.

- **`--help`**, **`--version`**\
  Show a summary, or the version.

## Lines

A line is a number, `.` for the current one, `$` for the last, `'x` for a mark, `/PATTERN/` for the next match, or `?PATTERN?` for the one before. `+` and `-` with a number go further, and a pattern after a line searches from there, as in `$?END?`. `\/` and `\?` search for the last pattern, and `\&` for that of the last substitution. Two lines with a comma make a range, with a semicolon the first one becomes the current line, and `%` is the whole text.

## Commands

Names can be shortened to the letters before the brackets.

- **`a[ppend]`**, **`i[nsert]`**, **`c[hange]`**\
  Add the lines that follow after or before a line, or in place of some, up to a line with only a dot. The first of them can come after a bar, as in a|TEXT. With ! they turn autoindent the other way.

- **`d[elete]`**, **`y[ank]`**, **`pu[t]`**, **`co[py]`**, **`t`**, **`m[ove]`**, **`j[oin]`**, **`>`**, **`<`**\
  Delete lines, copy them to a register, put a register below a line or above it with !, copy and move lines to below another, join them, and shift them. After `:d`, `_` leaves the registers as they are, as in g/PATTERN/d `_`.

- **`s[ubstitute]/PATTERN/TEXT/FLAGS`**, **`&`**, **`~`**\
  Replace the first match on each line. The flags are g for all matches, c to ask before each, i and I to ignore or respect case, n to only count, e to accept that nothing matches, and p, l, or # to print the line. & repeats the last substitution, and \~ does so with the last pattern. In TEXT, & is the match, \\1 to \\9 are its groups, \\r splits the line, and \\u, \\l, \\U, \\L, and \\E change case. Each answer to c is a line that starts with y to replace the match, n to pass over it, a to replace it and the rest of them, l to replace it and stop, or q to stop, as an empty line does too. After any other line ex asks again.

- **`g[lobal]/PATTERN/COMMAND`**, **`v[global]/PATTERN/COMMAND`**\
  Run COMMAND on the lines that match, or on those that do not. g! is v.

- **`p[rint]`**, **`nu[mber]`**, **`#`**, **`l[ist]`**, **`=`**, **`z`**\
  Print lines, with their numbers, or with the characters that do not show. p, l, and # after another command print the line it leaves, in any order. Tabs become blanks, a control character shows as `^A`, and an empty line is one blank. = prints a line's number.

- **`z[!][#][+|-|^|.|=][COUNT]`**\
  Print COUNT lines from a line on, or twice as many as the option scroll says. z+ starts after the line, z- ends at it, z^ prints those before that, z. puts it in the middle, and z= does so and draws a rule above and below it on a terminal. More + or `-` go further. # numbers the lines, and ! prints as many as the terminal has.

- **`e[dit]`**, **`r[ead]`**, **`w[rite]`**, **`wq`**, **`x[it]`**, **`q[uit]`**, **`f[ile]`**\
  Open, read, and write files, and leave. ++ff=dos, ++ff=unix, or ++ff=mac in front of a name says how the lines of the file end, ++enc=NAME what its encoding is, and ++bin that nothing is to be converted, which LINE ENDS and ENCODINGS in [vi(1)](vi.md) explain. With `-s` or `-u` ex looks for no format until set nocompatible or set `ffs=unix,dos`. r !COMMAND reads from a command, and w !COMMAND writes to one, which saves nothing. w >>FILE adds to a file that exists, and w! >>FILE makes one too. wq and x do not leave while the file being edited lacks changes, such as after wq OTHER. With ! they all go on where changes would be lost, those that another program made to the file too. A text without a name takes the one of a file that it is written to, except with >>. With `-s` or `-u` it does so with >> too. Without ! a text replaces a file only if all of it was read from that file or written there, and the file has not changed since, not even by >>. On a terminal, ex asks when another program has changed the file: the key y writes over it, and n does not. A script fails there. checktime only says that a file changed, and Vim asks what to do.

- **`n[ext]`**, **`rew[ind]`**, **`ar[gs]`**\
  Go to the next file or the first one, and list them. N\[ext] and prev\[ious] go to the one before, la\[st] to the last one, and wn\[ext] saves first. n and ar with names make a new list of files.

- **`ls`**, **`b[uffer]`**, **`bn[ext]`**, **`bp[revious]`**, **`bad[d]`**, **`bd[elete]`**, **`bun[load]`**, **`bw[ipeout]`**\
  List the files that were read, go to one by its number or a part of its name, add one, and take one off the list. With the option hidden, or hid\[e] in front of a command, a text with changes waits while another file is edited.

- **`argdo`**, **`bufdo`**\
  Run a command for each file that was named, or for each buffer, or for those that a range names by their numbers. Where it fails, the next one still has its turn. Text for append comes from the lines after argdo, for each file from where the last one ended.

- **`k`**, **`ma[rk]`**\
  Name a line with a letter.

- **`u[ndo]`**, **`red[o]`**, **`ea[rlier]`**, **`lat[er]`**\
  Undo the last change, and take that back. A second u takes back the first one, as in the first editors. undo N goes to the text after change N, also if that was undone before another change was made, and undolist lists the last change of each such branch. earlier and later take a number of changes, a time such as 10m, or a number of writes such as 1f.

- **`ta[g] NAME`**, **`po[p]`**, **`tags`**, **`tn[ext]`**, **`tp[revious]`**, **`tf[irst]`**, **`tr[ewind]`**, **`tl[ast]`**\
  Go to the definition of a name that a file of the option tags has, or with ta /PATTERN of the first name that matches, and back to where the tag command was given, list the way back, and go through the definitions of a name that has several.

- **`ts[elect] NAME`**, **`tj[ump] NAME`**\
  List the definitions of a name or a pattern, and go to the one whose number the next line of the input has. With tj the only one of a name needs no question.

- **`if`**, **`elsei[f]`**, **`el[se]`**, **`en[dif]`**, **`for`**, **`endfo[r]`**, **`wh[ile]`**, **`endw[hile]`**, **`fu[nction]`**, **`endf[unction]`**, **`retu[rn]`**, **`try`**, **`cat[ch]`**, **`fina[lly]`**, **`endt[ry]`**, **`th[row]`**, **`let`**, **`cons[t]`**, **`unl[et]`**, **`ec[ho]`**, **`echom[sg]`**, **`exe[cute]`**, **`cal[l]`**, **`ev[al]`**, **`au[tocmd]`**, **`aug[roup]`**, **`com[mand]`**, **`filet[ype]`**, **`fini[sh]`**\
  Commands of scripts, which [vi(1)](vi.md) describes under COMMANDS OF STARTUP FILES.

- **`fin[d] NAME`**\
  Edit the first file of this name in the folders of the option path, or with a number before it a later one.

- **`norm[al] KEYS`**\
  Type KEYS as commands of vi, once or on each line of the range. With ! they are used without mappings.

- **`sor[t]`**\
  Sort lines. ! reverses the order, i ignores case, u keeps one of equal lines, n sorts by the first decimal number, f, x, o, and b by a floating-point, hexadecimal, octal, or binary one, and /PATTERN/ skips what matches, or sorts by it with r. l sorts as the locale has it.

- **`uni[q]`**\
  Delete lines that are like the one before them. i, l, r, and /PATTERN/ are as for sort, u keeps only lines that are not repeated, and ! only those that are.

- **`le[ft]`**, **`ce[nter]`**, **`ri[ght]`**, **`ret[ab]`**\
  Set the indent of lines, center them or align them on the right within textwidth or a width, and change tabs to blanks or back for a new tabstop.

- **`dig[raphs]`**\
  List the pairs of characters that stand for one after `Ctrl-K`, or with a pair and a number, as in dig ab 233, make one.

- **`reg[isters]`**, **`marks`**, **`delm[arks]`**, **`mes[sages]`**, **`pw[d]`**\
  List the registers, the marks, and the messages, delete marks, and show the directory.

- **`wa[ll]`**, **`qa[ll]`**, **`cq[uit]`**, **`wqa[ll]`**, **`xa[ll]`**, **`up[date]`**, **`sav[eas]`**, **`ene[w]`**\
  Save, leave, leave without saving with status 1 or with the number that comes before or after cq, save and leave, save if something changed, save under a new name, and start an empty text.

- **`sil[ent] COMMAND`**\
  Run a command without what it prints, and with ! without its errors too, after which the rest goes on.

- **`keepp[atterns]`**, **`keepj[umps]`**, **`lockm[arks]`**, **`keepalt`**, **`nos[wapfile]`**, **`filt[er] /PATTERN/`**, **`verb[ose]`**\
  Run the command that follows and keep the last pattern, note no jump, keep the marks in their rows, keep the file that # names, make no copy for `-r`, print only the lines that match, or with ! the others, and say where an option got its value. uns\[ilent] has a command speak after silent. keepma\[rks], noa\[utocmd], and leg\[acy] run it as it is.

- **`redi[r] >FILE`**, **`redir @a`**, **`redir END`**\
  Keep what the next commands print in a file or a register too, and stop that. >> and `@A` add to what is there, and redir! >FILE writes over a file. It has what ls and set print with `-s` too. When the file cannot be written, as on a full disk, ex says so, stops that, and with `-s` leaves with status 1. Vim says nothing. In a script on the input, the command lines are kept too, as in Vim. Vim also keeps some notes twice, such as that of w.

- **`sm[agic]`**, **`sno[magic]`**, **`sl[eep]`**\
  Replace with the option magic on or off, and wait some seconds, or thousandths as in sleep 500m.

- **`lc[d]`**, **`tc[d]`**, **`dr[op] FILE`**, **`checkt[ime]`**\
  Change the directory for this window or this tab page, edit a file, which becomes the argument list, and look whether another program changed a file.

- **`as[cii]`**, **`sw[apname]`**, **`cle[arjumps]`**, **`mod[e]`**\
  Show the number of the character at the cursor, name the copy that is kept for `-r`, forget the jumps, and draw the screen again, which matters only in vi.

- **`!`**, **`sh[ell]`**, **`su[spend]`**\
  Run a command, or pass a range of lines through it, start a shell, and stop the editor.

- **`se[t]`**, **`map`**, **`unm[ap]`**, **`ab[breviate]`**, **`una[bbreviate]`**\
  Show and change options, and define keys and abbreviations for vi, which describes them.

- **`mak[e]`**, **`gr[ep]`**, **`vim[grep]`**, **`cf[ile]`**, **`cex[pr]`**, **`cb[uffer]`**, **`cc`**, **`cn[ext]`**, **`cp[revious]`**, **`cl[ist]`**, **`cdo`**, **`cfdo`**\
  Collect errors from the output of a program or places from a search, go to them, list them, and run a command at each. [vi(1)](vi.md) describes them under LISTS OF ERRORS, with their relatives.

- **`so[urce]`**, **`@`**, **`cd`**, **`pre[serve]`**, **`rec[over]`**, **`ve[rsion]`**, **`vi[sual]`**, **`o[pen]`**\
  Run the commands in a file or in a register, change the directory, or with cd `-` go back to the one before, save the edits for `-r`, recover them, show the version, and start vi, with one line for open. A line of a file that starts with \\ continues the one before, but not with `-s` or `-u` until set nocompatible.

## File names

In a file name, \* stands for any text, ? for one character, \[abc] for one of those characters, and \*\* for any folders. e, r, w, and the other commands that take one file refuse a pattern that several files match, and take one that no file matches as it is. n and ar take them all. A \\ in front of one of these characters, a blank, %, #, or any other character makes it plain text.

% stands for the name of the file, # for the one before, and #3 for the file of buffer 3, also in ! commands. What follows can change the name: `:p` makes it a full path, `:h` keeps the folder, `:t` the last part, `:r` all but the ending, `:e` the ending, :\~ writes it from your home folder, and :. from the current one. So r %:h/list reads the file list beside this one. %\< is the name without its ending. `:s?OLD?NEW?` changes the first match of a pattern, and `:gs?OLD?NEW?` all of them, with any other character in place of ?, so w %:s?txt?bak? saves a copy with another ending. `:S` comes last, and puts the name in quotation marks for the shell. ## stands for all names of the argument list. \<cword>, \<cfile>, \<afile>, and the other names of this form stand for what [vi(1)](vi.md) says under COMMANDS OF STARTUP FILES. In a command for the shell, as after !, r !, w !, make, grep, and terminal, each name is one word of text, whatever characters are in it and with or without quotation marks around it, so `:S` is not needed. That holds where the option shell is sh, bash, dash, csh, or fish. The quotation marks and backslashes of the line are read as sh does. With csh, make and grep need the option shellpipe to be |& tee, and a name has no line break.

## Patterns

A pattern is a basic regular expression, as in [grep(1)](grep.md), with Vim's additions. With nomagic, . \* \[ and \~ are ordinary characters.

- **`\+`**, **`\=`**, **`\?`**, **`\{N,M}`**, **`\{-N,M}`**\
  One or more, none or one, and from N to M of what is before, as many as there can be, or as few with `-`.

- **`\|`**, **`\&`**, **`\(...\)`**, **`\%(...\)`**, **`\1`**\
  One or the other, both at the same place, a group, a group without a number, and the text of a group.

- **`\<`**, **`\>`**, **`\zs`**, **`\ze`**\
  The start and the end of a word, and where the match starts and ends within the pattern.

- **`\@=`**, **`\@!`**, **`\@<=`**, **`\@<!`**, **`\@>`**\
  What is before must match here or must not, must match before here or must not, and is matched as a whole.

- **`\a`**, **`\d`**, **`\h`**, **`\l`**, **`\o`**, **`\s`**, **`\u`**, **`\w`**, **`\x`**, **`\i`**, **`\k`**, **`\f`**, **`\p`**\
  Letters, digits, and other classes of characters, with their capitals for all others or, for the last four, without the digits. `\_` before a class, a dot, or a bracket adds the end of the line, and \\n is that end.

- **`\%d123`**, **`\%x2a`**, **`\%u20AC`**, **`\%[abc]`**, **`\%^`**, **`\%$`**, **`\%V`**, **`\%#`**\
  A character by its number, a sequence of which the end can be missing, the start and the end of the text, the last selection, and the cursor. \\%23l, \\%23c, and \\%23v are a line, a byte, and a column, with \< or > for those before or after it, and \\%'m is a mark.

- **`\v`**, **`\m`**, **`\M`**, **`\V`**, **`\c`**, **`\C`**\
  All punctuation is special after \\v, and only the backslash after \\V. \\c ignores case, and \\C respects it.

\\Z and \\z( are refused, and a pattern with \\1 that takes too long stops with an error. `Ctrl-C` ends a search.

## Exit status

0 if all went well, and 1 if a command failed or left a text without lines, also where >, center, or a filter that prints nothing finds the text empty, or if the input ended with a change that was not saved. 2 if a file for `-s`, `-w`, or `-W` cannot be opened, or one for `-r` has no copy. cq gives 1, and 3cq or cq 3 gives 3.

## Limits

Many of Vim's commands beyond these are missing, among them those that the [Limits](#limits) of [vi(1)](vi.md) name. The commands for windows and tab pages, history, and the options `-o`, `-O`, and `-p`, are refused until visual starts vi. A range that goes backwards is refused, as Vim does where it cannot ask, and silent swaps its lines. Input that ends with a change that was not saved gives status 1, and Vim gives 0. In a file name {a,b} is plain text. There is no line editing on a terminal, and the note of a write does not show when another command follows it on the line, as in w|1p. After redir, the note of u is worded in another way than Vim's. The option confirm and the command of this name ask nothing here: what would need an answer fails as without them. The [Limits](#limits) of [vi(1)](vi.md) apply too. On a terminal, ex shows U+0080 to U+009F and bytes that are not UTF-8 as codes such as \<9b>, where Vim sends them as they are. To a file or a pipe it writes them unchanged.

## Related

[ed(1)](ed.md), [vi(1)](vi.md), [sed(1)](sed.md)

[Manual page](../../userland/man/pages/man1/ex.1) · [All commands](README.md)
