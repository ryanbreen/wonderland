<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gawk.1. Do not edit it by hand. -->

# gawk

Apply pattern and action rules to input fields.

Compared with **GNU Awk 5.2.1** in 390 and with **GNU Awk 5.4.2** in 1 of its [391 test cases](../../userland/gawk/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Language](#language) · [Network](#network) · [Modules](#modules) · [Exact arithmetic](#exact-arithmetic) · [Editing in place](#editing-in-place) · [Debugging](#debugging) · [Instructions](#instructions) · [Environment](#environment) · [Limits](#limits) · [Related](#related)

## Examples

Print the names of the accounts.

```sh
gawk -F: '{print $1}' /etc/passwd
```

Replace a word in a file, and keep the old one as colors.old.

```sh
gawk -i inplace -v inplace::suffix=.old '{sub(/red/, "blue")} 1' colors
```

Count words, and keep the totals from one run to the next.

```sh
gawk -l rwarray '
    BEGIN {reada("totals", n)}
    {n[$1]++}
    END {writea("totals", n)}' log
```

Print the square root of two with 50 digits.

```sh
gawk -M -v PREC=200 'BEGIN {printf "%.50f\n", sqrt(2)}'
```

Stop at line 3 of a program for a record with a negative amount, and show the total before it. The commands are in find.gdb.

```sh
printf 'break 3 "$2 < 0"\nrun\nprint total $0\nquit\n' > find.gdb
gawk -Dfind.gdb -f sum.awk accounts
```

## Usage

```
gawk [OPTION]... PROGRAM [FILE | NAME=VALUE]...
```

Apply pattern and action pairs to records from files or standard input. `$0` holds the record and `$1` through `$NF` its fields. NR counts records. BEGIN runs before input, BEGINFILE at a file boundary, and END after input. A BEGINFILE rule finds an empty record.

Use print with OFS between values or printf for an explicit format. split fills an array, gsub replaces matches in a variable and gensub returns edited text. asort orders values and strftime formats a timestamp.

## Options

- **`-F SEP`**, **`-v NAME=VALUE`**\
  Set FS or another variable before BEGIN. Assignments among file operands take effect as input reaches them.

- **`-f FILE`**, **`-e SOURCE`**, **`-i LIB`**, **`-E FILE`**\
  Load a script, add inline rules, or include a library once through AWKPATH. With `-E` treat remaining words as file names.

- **`-i inplace`**\
  Edit the files in place: what the program prints while it reads a file becomes the new contents of that file. Nothing is printed for a line that no rule prints, so such a line is gone. `@include` "inplace" does the same. See [Editing in place](#editing-in-place).

- **`-k`**, **`--csv`**, **`-b`**\
  Use quoted CSV fields with `-k`. Select byte positions in strings with `-b`.

- **`-M`**, **`-n`**\
  Compute with whole numbers of any length and binary fractions of any precision, as under [Exact arithmetic](#exact-arithmetic), or allow octal and hexadecimal input. With `-n`, octal and hexadecimal input keeps its spelling when it is printed. With `-c` or `-P`, `-n` is ignored, and a warning says so.

- **`-P`**, **`--posix`**, **`-c`**, **`--traditional`**\
  Request POSIX or traditional rules. Either turns off what gawk adds to awk: the functions and variables of its own, switch, |&, arrays of arrays, the special file names, modules, namespaces, lines that start with @, the third argument of `match()`, and the fourth of `split()`. In a pattern, \\w, \\\<, and their kind are then the letter or sign itself, with a warning. `-P` also turns off \\x, \*\*, \*\*=, a line that ends after ? or :, `length()` of an array, and the size letters of printf. With `-c`, a character that \\x or an octal escape names in a pattern stands for itself.

- **`-S`**, **`--sandbox`**\
  Block external commands, redirections, and modules.

- **`-L[KIND]`**, **`-t`**\
  Warn about what is not portable or looks like a mistake, before the program runs and while it does: a variable, a field, or an element that was never set, an argument of the wrong type, a file that is never closed, and more. `-t` warns about what the first awk lacked. With fatal the first warning ends the program. With no-ext, nothing is said of what gawk added to awk, and with invalid, `substr()` may have a length of 0. A program can set LINT to turn the warnings that come while it runs on and off. See [Limits](#limits).

- **`-l MODULE`**, **`--load=MODULE`**\
  Load a module of functions, as `@load` "MODULE" does. See [Modules](#modules).

- **`-d[FILE]`**, **`--dump-variables[=FILE]`**\
  Write the global variables and their values to FILE at the end, or to awkvars.out. A FILE of `-` is standard output.

- **`-o[FILE]`**, **`--pretty-print[=FILE]`**\
  Write the program to FILE with one statement on a line, or to awkprof.out, and do not run it.

- **`-p[FILE]`**, **`--profile[=FILE]`**\
  Run the program, then write it to FILE or awkprof.out with a count in front of each part that ran. After a pattern or a condition comes the number of times it held. With `-o` as well, only the profile is written, to the file named last.

- **`-D[FILE]`**, **`--debug[=FILE]`**\
  Run a program that comes from `-f` under the debugger, which reads commands from the terminal, from standard input, or from FILE. See [Debugging](#debugging).

- **`-I`**, **`--trace`**\
  Write the name of each inner instruction to standard error before it runs, as in + print. See [Instructions](#instructions).

- **`-g`**, **`--gen-pot`**\
  Write a template with the strings marked for translation, `_"text"` and the arguments of dcgettext and dcngettext, and do not run the program.

## Language

A name after @ holds the name of the function to call: f = "tolower"; print `@f(x)`. @/re/ is a pattern to keep in a variable, and `typeof()` calls it regexp. SYMTAB holds the global variables by name, and FUNCTAB the functions. PROCINFO describes the process, with its groups as group1, group2, and so on. `PROCINFO["prec_min"]` and `PROCINFO["prec_max"]` are the bounds of PREC. PROCINFO\["errno"] is the system's number for the reason in ERRNO, or 0 for one that is gawk's own. `@namespace` "ns" puts the names that follow it in ns, and ns::name reaches them from elsewhere. Parameters and names in capitals stay outside. The functions that gawk adds to awk, such as `strftime()` and `gensub()`, are called `awk::strftime()` there, because strftime alone is a name of the program's own. In `_"text"` the quote must follow at once, or `_` is a variable.

ENVIRON is the environment of `system()`, pipes, and coprocesses, and its TZ is the time zone of `strftime()` and `mktime()`. With `--posix` a change to it stays in the program. `/dev/fd/N` is the descriptor N that the program was started with.

A file or command that cannot be written ends the program. If PROCINFO\["NONFATAL"] exists, or PROCINFO\[NAME, "NONFATAL"] for the file or command NAME alone, the program goes on, and ERRNO says what happened. `close()` and `fflush()` are `-1` then. `fflush()` without a name, `system()`, and a new pipe write out everything, and print a warning for what standard output lost. What is printed belongs to the name that it was printed under, and for a print without a name, NAME is "`-`" or `"/dev/stdout"`. Output is held back for a while, so a loss can show later than the print that caused it. It is kept until it has been told, whatever succeeds in between. If the last of what was printed without a name is lost at the end, there is a warning, and the exit status is 1 all the same. While a file is edited in place, what is lost of it always ends the program, and the file stays as it was. An example:

```sh
gawk 'BEGIN { f = "/mnt/log"; PROCINFO[f, "NONFATAL"]
print "started" > f; if (close(f) < 0) print "no log: " ERRNO }'
```

A getline from "`-`" or `/dev/stdin` and the main input each read ahead on their own, so after a getline from "`-`" the rules see what is behind the first 4 KiB. Read a heading with a plain getline instead.

A program can print to more files than a process may have open, which ulimit(1) of the shell tells. The file that was not used for the longest time is closed then, and the next print to it opens it again and goes on at its end. A FIFO or a device is closed only for another output file, and only when no regular file is left to close. The reader of a FIFO sees an end then, and the next print to it waits until somebody reads it again. Commands, connections, and files that are read keep their places. An example that makes one file for each name in the first column, however many there are:

```sh
gawk '{ print > ($1 ".txt") }' table
```

## Network

The coprocess /inet/tcp/LPORT/HOST/RPORT is a TCP connection to the port RPORT of HOST, and /inet/udp/LPORT/HOST/RPORT sends each print as one datagram. A port is a number, or a name from `/etc/services`. LPORT is the port on this side, and 0 lets the system choose. With 0 for HOST and RPORT, the program waits at LPORT for the other side to begin. /inet4 and /inet6 take only addresses of that kind. close(NAME, "to") says that nothing more is sent, and the answer can still be read. When a connection cannot be made, getline returns `-1`, print ends the program unless PROCINFO has NONFATAL, and ERRNO says why. The names also work behind \< and >, and as an input file. With `--posix` or `--traditional` they are the names of files. An example that prints a web page:

```sh
gawk 'BEGIN { RS = ORS = "\r\n"; web = "/inet/tcp/0/example.org/80"
print "GET / HTTP/1.0\r\nHost: example.org\r\n" |& web
while ((web |& getline line) > 0) print line; close(web) }'
```

PROCINFO\[NAME, `"READ_TIMEOUT"`] is how many milliseconds a read from the file, command, or connection NAME may wait, and "`-`" is standard input. After that getline returns `-1`, and nothing more is read from NAME. If PROCINFO\[NAME, "RETRY"] exists, it returns `-2`, and the next getline goes on. A main input that gives nothing in time ends the program. The time also holds for a getline that waits at LPORT for the other side to begin. A print there waits as long as that takes.

## Modules

- **`ordchr`**\
  ord(TEXT) gives the number of the first byte, and chr(N) the byte.

- **`readfile`**\
  readfile(FILE) gives a whole file. If PROCINFO\["readfile"] exists, each file is one record.

- **`time`**\
  `gettimeofday()` gives the time with a fraction, and sleep(SECONDS) waits.

- **`intdiv`**\
  intdiv(A, B, RESULT) fills RESULT\["quotient"] and RESULT\["remainder"]. If B is 0 it returns `-1` and leaves RESULT empty. With `-M`, it does so for an infinity and NaN too.

- **`filefuncs`**\
  chdir(DIR), stat(FILE, DATA \[, FOLLOW]), and statvfs(DIR, DATA), which fill DATA. They return `-1` on failure, and stat then leaves DATA empty. fts(PATHS, FLAGS, TREE) walks each path that is an element of PATHS, and returns 0, or `-1` after a mistake. TREE has an element for each path: an array with path, stat, and error for a file, and for a folder an array with an element for each name in it, where "." is the folder itself. FLAGS is the sum of `FTS_PHYSICAL` or `FTS_LOGICAL`, which describe a symbolic link or what it names, and of `FTS_COMFOLLOW`, `FTS_XDEV`, `FTS_SEEDOT`, `FTS_NOCHDIR`, and `FTS_SKIP`, which describes only the paths themselves, and lists nothing inside a folder. Devices, pipes, and sockets get no element, as in the original. For an empty path `fts()` returns `-1`, and TREE stays as it was.

- **`readdir`**\
  A directory among the files is read as INODE/NAME/TYPE records.

- **`fnmatch`**\
  fnmatch(PATTERN, TEXT, FLAGS) is 0 when a shell pattern matches the whole text, and `FNM_NOMATCH` when it does not. FLAGS is 0, or a sum of FNM\["CASEFOLD"], `FNM["FILE_NAME"]`, `FNM["LEADING_DIR"]`, FNM\["NOESCAPE"], FNM\["PATHNAME"], and FNM\["PERIOD"].

- **`fork`**\
  `fork()` gives 0 in the new process, and the number of that process in the old one. waitpid(PID) and `wait()` give the number of a process that has ended, or `-1`. `wait()` waits, also for the commands of pipes. `waitpid()` does not wait, and gives 0 while the process runs, as in the original. Output that was not written before `fork()` is written by both, so call `fflush()` first. A TCP connection that is open during `fork()` belongs to both. It ends for the other side when the process that opened it calls `close()`, when either one calls close(NAME, "to"), or when both have ended.

- **`rwarray`**\
  writea(FILE, ARRAY) and reada(FILE, ARRAY) keep an array in a file, and writeall(FILE) and readall(FILE) all global variables. They return 1, or 0 with the reason in ERRNO. The original describes its files nowhere, so these have a form of our own, and neither reads the files of the other. An older FILE keeps its contents when a write fails, as on a full disk, so there must be room for both. A new file takes its place, without its access control lists and extended attributes. If it has more than one name, or no file can be made in its folder, it is changed where it is.

- **`revoutput`**\
  When REVOUT is true as an output file is opened, each piece that is printed to it is reversed, byte by byte. Standard output that is not named, and pipes, are left alone.

- **`revtwoway`**\
  print |& "/magic/mirror" keeps a line, and "/magic/mirror" |& getline gives all that was kept since the last read, reversed.

- **`inplace`**\
  inplace::begin(FILE, SUFFIX) sends standard output to a new file, and inplace::end(FILE, SUFFIX) puts that in the place of FILE. A SUFFIX that is not empty keeps the old file, with SUFFIX behind its name, and only inplace::end looks at it. inplace::begin returns `-1` for what is not a file to edit. Without inplace::end the new file is dropped. `-i` inplace calls both, so a program that uses it needs neither.

## Exact arithmetic

Under `-M`, a number written without a point and an exponent is a whole number, and so are the sum, the difference, the product, the remainder, and the power of whole numbers, and their quotient if nothing is left. They keep all their digits. Every other number is a binary fraction, rounded once from the exact result of each operation and function.

- **`PREC`**\
  The bits of a fraction, 53 at first, from 1 to 10,000,000. The names half, single, double, quad, and oct stand for the formats of IEEE 754 with 11, 24, 53, 113, and 237 bits, and have their largest and least numbers too. The fractions in the program itself are rounded as `-v` `PREC=...` and `-v` `ROUNDMODE=...` say, and what the program assigns does not change them.

- **`ROUNDMODE`**\
  Where a result goes that is between two numbers, and what printf and CONVFMT do with the last digit: N to the nearest one, and from the middle to the even one, Z toward zero, U up, D down, and A away from zero. N is the first value.

## Editing in place

With `-i` inplace, output goes to a new file in the folder of the old one, from the start of a file until the next one starts or the END rules run. This holds for print, for `/dev/stdout`, and for the commands that the program runs. Then the new file takes the name. BEGIN rules, and END rules behind the library, print to standard output.

The library has its place among the rules. A BEGINFILE rule in front of it, in an earlier `-e`, `-f`, or `-i`, prints to the file before, and an END rule in front of it prints to the last file. If such a BEGINFILE rule uses nextfile, the file is not edited. If such an END rule uses exit, the last file keeps its old contents.

- **`inplace::suffix`**\
  Keep each old file under its name with this text behind it. The text can have a folder in it. An older file of that name is replaced. `INPLACE_SUFFIX` is used when this is empty.

- **`inplace::enable`**\
  Set this to 0 to read the files that follow without editing them, and to 1 to edit again. Among the operands, `inplace::enable=0` does this for the files behind it.

The new file gets the permissions, the owner, and the group of the old one, as far as the user may give them. If the owner or the group cannot stay, the set-user-ID and set-group-ID bits go. Access control lists and extended attributes are not copied. A link is replaced by a file of its own: the file that a symbolic link leads to stays as it was, and so do the other names of a hard link. The folder must be writable, but the old file need not be.

exit in a rule ends the new contents there, and the rest of the old file is gone. After an error or a signal, the file that is being edited keeps its old contents, and the new file is removed. Files finished before that stay edited. Standard input, folders, and devices are read as usual, with a warning.

A process that `fork()` makes while a file is edited prints to the new file too, until the next file or the END rules. Only the old process puts the new file in its place, and edits the files behind it: the new process prints to standard output from there on, and inplace::end returns `-1` in it. If the new process cannot write all of its part, as on a full disk, the old one ends with an error, and the file keeps its old contents. This needs a `wait()` in the old process, because it does not know of what comes later.

The original can lose a file where this gawk does not:

- A file that cannot be read keeps its contents if a BEGINFILE rule skips it. The original leaves it empty.
- So does a file that a BEGINFILE rule leaves with nextfile or exit before anything is printed for it. What an ENDFILE rule prints then goes to standard output.
- If a file is named twice, the old file that is kept is the one from before the first edit. The original keeps the result of the first edit.
- A file is still kept under its suffix if an operand behind it empties inplace::suffix, and 0 is a suffix like any other. The original keeps no old file in either case.
- `inplace::enable=0` also works with `-v` and in a BEGIN rule in front of the library. The original edits the files all the same.
- The file that changes is the one that is read, even if a rule gives FILENAME another value or goes to another folder with `chdir()`. The original replaces the file with that name there.
- What the program printed to other files is written before the new file takes the name. If that fails, as on a full disk, the file keeps its old contents. The original has replaced it by then.
- A process that `fork()` makes leaves the file alone when it ends. In the original it replaces the file with what there is so far, and the old process cannot finish.

A file called inplace or inplace.awk in a folder of AWKPATH, which starts with the current folder, is read instead of this library. Use `-i` `/usr/share/awk/inplace.awk` where others can create files: that always means this library, and the file need not exist.

## Debugging

With `-D` the program waits for the command run. It stops before a line with a breakpoint, or when a value that is watched changes, and then takes commands until one of them lets it go on. A command can be cut short while no other one starts so. An empty line at the terminal repeats list, step, next, stepi, nexti, and continue. Behind # is a comment. PLACE is a line, as in 12 or lib.awk:12, or a function. A line without a file is one of the file shown last, which is the program itself before run, not a file that it includes. `-o` and `-p` do nothing with `-D`. ITEM is a variable, an element such as n\["a"], or a field such as `$1`, as the selected function sees it. A CONDITION is an expression in double quotes.

- **`break [PLACE] ["CONDITION"]`**, **`tbreak [PLACE] ["CONDITION"]`**\
  Stop at PLACE each time, or only once. Without PLACE, that is where the selected function goes on.

- **`clear [PLACE]`**, **`delete [N | N-M]...`**, **`disable [N | N-M]...`**\
  Delete the breakpoints at PLACE or those with these numbers, or keep them without use. delete and disable alone mean all.

- **`enable [once | del] [N | N-M]...`**\
  Use breakpoints again: with once for one stop, and with del until they are deleted at their next stop.

- **`condition N ["CONDITION"]`**, **`ignore N COUNT`**\
  Stop at breakpoint or watchpoint N only if CONDITION holds, or always without one. Pass breakpoint N COUNT times first.

- **`commands [N]`**\
  Run the commands on the next lines, up to one with end, when breakpoint or watchpoint N stops the program, or the last one that was made. If silent is among them, the stop itself is not shown.

- **`watch ITEM ["CONDITION"]`**, **`unwatch [N]...`**\
  Stop when the value of ITEM changes, or for an array when it has more or fewer elements. unwatch ends that.

- **`run`**, **`continue [N]`**\
  Start the program, or start it again, always in the folder where the session began. Go on to the next stop, and pass this breakpoint N times.

- **`step [N]`**, **`next [N]`**, **`until [PLACE]`**\
  Go on to the next line, N times. step goes into the functions that are called, and next runs them to their end. until goes on to a later line, or to PLACE, or until the function returns.

- **`stepi [N]`**, **`nexti [N]`**\
  Run the next inner instruction, or N of them, and show the one that comes then. stepi goes into the functions that are called, and nexti runs them to their end. See [Instructions](#instructions).

- **`dump [FILE]`**, **`trace on | off`**\
  Show all inner instructions of the program, or write them to FILE. With trace on, show each one before it runs, with the line of the source where that is another.

- **`finish`**, **`return [VALUE]`**\
  Go on until the selected function has returned, and show what it gives. Or leave it at once with VALUE.

- **`backtrace [N]`**, **`where [N]`**, **`frame [N]`**, **`up [N]`**, **`down [N]`**\
  Show the functions that are active, where a negative N means the outermost ones. Select one of them, where 0 is the innermost, and up goes to its caller.

- **`print ITEM...`**, **`printf FORMAT[,ITEM]...`**, **`set ITEM = VALUE`**\
  Show values, and with `@NAME` all the elements of an array. Print them with a format. Give ITEM a number, or a string in double quotes.

- **`display [ITEM]`**, **`undisplay [N]...`**\
  Show ITEM at every stop, or no longer.

- **`eval "STATEMENTS"`**, **`eval [NAME[,NAME]...]`**\
  Run statements of the language where the program stands. Without them, they are on the next lines, up to one with end, and each NAME is a variable of their own.

- **`list [- | + | PLACE | N-M]`**\
  Show lines of the program, with `:b` at a breakpoint and => at the line that comes next.

- **`info KIND`**\
  Tell of args, break, display, frame, functions, locals, source, sources, variables, or watch.

- **`option [NAME[=VALUE]]`**\
  Show or set `history_size`, listsize, which is how many lines list shows, outfile, where the program prints, prompt, `save_history`, `save_options`, and trace.

- **`save FILE`**, **`source FILE`**, **`help [COMMAND]`**, **`quit`**\
  Write the commands that were typed to a file, run the commands of a file, describe a command, or leave.

The status is that of the program if it ran to its end, and 0 after quit if it did not. It is 2 when standard input ends without quit. At a terminal, lines are edited as in bash, Tab completes the names of commands, functions, and variables, and quit leaves the lines in `.gawk_history` and the options in `.gawkrc` of the folder where the session began, for the next session there. Only the user can read these files.

## Instructions

Before a program runs, it is translated into small instructions for a machine with a stack: most of them take their values from the top of it, and leave a result there. `-I` and the debugger show them. This is one line of dump:

```sh
[    3:   26] print            : 1, stdout
```

It is the instruction at place 26, it comes from line 3 of the source, and it prints one value to standard output. Behind the colon stand names of variables, constants, regular expressions between slashes, how many values are taken, and the place where a jump goes on. A few instructions do the work of two or three, such as `jump_compare_num`, which compares with a number and jumps. The places have gaps, and an example is worth more than a list:

```sh
echo 'BEGIN { x = 1; print x + 2 }' > p.awk
echo dump | gawk -D -f p.awk
```

The instructions and their names belong to this program and its version. They are not those of the original, and they can change with every release, so a script must not depend on them.

## Environment

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names and formats of `strftime()`. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Under `-N` or `-P`, input and output have its decimal mark; the program text always has a point. The flag ' of printf, as in %'d, puts the marks of the locale between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

- **`GAWK_READ_TIMEOUT`**\
  The milliseconds that a read may wait where PROCINFO names no time.

- **`GAWK_SOCK_RETRIES`**, **`GAWK_MSEC_SLEEP`**\
  How many times a connection is tried, and the milliseconds between two of them. Without the first, it is tried 20 times, and without the second, there is no pause.

## Limits

After a connection that failed, ERRNO names the reason, such as Connection refused. The original often names another, such as Address family not supported by protocol, and prints a warning for a host or port that is not known. It heeds `GAWK_READ_TIMEOUT` only with `--posix` or `--traditional`, and waits at LPORT without a limit. There, a process that `fork()` made ends a TCP connection for the old one too when it ends. An empty datagram is the end of the input, but a server passes over one that comes first, where the original ends there too.

`-I`, dump, stepi, nexti, and trace show the instructions of this program, whose names and order are not the original's. Modules not listed here are refused. `-r`, `-O`, and `-s` do not change evaluation. There are no message catalogs, so a string marked for translation stands for itself. A program to print keeps comments, but not a line broken inside a statement, and a library read with `-i` appears as part of it. Inside a name space, the original prints `awk::gensub()` as `gensub()`, which is another function there.

In the debugger, a condition and the text of eval that have an error are refused with a message, and the session goes on. The original can end or crash there, and also at return from a function that a sort calls to compare, which ours refuses. In eval and in a condition, next, nextfile, and exit do nothing but say so, also in the functions called there, and getline without a file says so and gives 0. A return outside of a function is refused in the same way. A watch of NR, FNR, or NF stops when a record is read, which the original passes over. Of a `.gawkrc`, only the lines with option count, and not outfile, because the folder can be someone else's. For the same reason, `.gawk_history` and `.gawkrc` are not written where a symbolic link, a file with a second name, or a file of another user has that name, and a warning says so. The original writes through a link. A value from the input that looks like a number is shown as one, where the original shows its text until the program has used it as a number. With `-M`, a whole number that a command has without a point and an exponent keeps all its digits, as in the program, where the original rounds it to PREC. The words of help are ours.

A pattern of `fnmatch()` has accented letters in an equivalence class such as \[\[=e=]] only where the locale is installed as a compiled file, as on Linux.

`fts()` returns `-1` where an element of PATHS is an array, and the original gives 0. If PATHS is empty, it returns 0, and the original `-1` with a warning. For a dead link under `FTS_LOGICAL`, and for each link under `FTS_NOCHDIR`, the original warns that it is unable to read the link, and gives no linkval. Ours gives linkval without a warning. A folder that cannot be read is told as an error under its own ".", and what follows keeps its place, where the original puts it inside that folder.

The `writea()` of the original empties an older file first, and loses it on a full disk. Ours puts a new file in its place. Where that cannot be, as for a file with a second name, it first makes a full copy next to the file or in TMPDIR, and leaves the file alone if there is no room for one. The copy goes when the file is written. If gawk is killed before that, it stays, with a name that starts with `.gawk-`. Ours keeps empty arrays, and refuses one that is more than 1000 levels deep. The original writes no empty array. A fraction written under `-M` comes back with every digit it had. Without `-M`, a long number is read as the nearest that fits, where the original ends.

A read of "/magic/mirror" before anything was printed to it gives 0. The original crashes.

A number in ENVIRON reaches a command as its text, where the original gives an empty value.

Under `-N` or `-P`, the value of `-v` can have the decimal mark of the locale, as an input field can. The original reads such a value only up to the mark.

Under `-M`, a whole number has at most 2^30 bits, about 323 million digits. A longer result is infinite, and `lshift()` refuses to make one. A longer power is the largest fraction where ROUNDMODE asks for that. A PREC of more than 10,000,000 is refused, and so are `sin()` and `cos()` of 2^16777216 and more.

Under `-M`, text is read as a number at each use, with the PREC and ROUNDMODE of that moment. The original keeps what the first use of a field or a string made of it.

Between numbers, every comparison with NaN except != is false. Beside text, an infinity and NaN are compared as the text that they print, such as +nan. An empty field is text, and so is one that the record does not have. The original compares an infinity and NaN as empty text there, and takes a variable or an array element that was never set for less than NaN. Under `-M`, int("+inf") and int("+nan") are also less than every finite number in the original, and a whole number in the input that follows a NaN there is equal to nothing until a fraction has been read. The sign of a NaN from an operation can differ, and the warning about `log(-inf)` and `sqrt(-inf)` has no number there. With ROUNDMODE U or A, %.0a of the original raises a digit that is exact already, or prints none.

With `--posix`, where `/dev/stdout` is no special name, print > `"/dev/stdout"` adds to what is there already. The original opens the file anew, which empties a file that the shell made for the output, and loses what was printed before.

PROCINFO has no `api_major` and `api_minor`, because no library written in C can be loaded. Its `gmp_version` and `mpfr_version` name Wonderland, whose own arithmetic `-M` uses.

The flag ' groups digits in one way with and without `-M`. Under `-M`, the original puts marks between the spaces and zeros that fill a width in %d too, leaves out marks of more than one byte, and makes groups of three in %f and %g in every locale.

When too many files are open, an output file gives up its place also for a command or a file to read, where the original ends or getline returns `-1`. It is found again after `chdir()` of the module filefuncs, where the original goes on in another file, and `fflush()` of it is 0 and not `-1`. After `fork()`, both processes go on at the end of a file that one of them closed in this way, where the original writes over what the other one printed. The warning of `--lint` also comes when a command or a file to read needs the place, and `--lint=fatal` ends the program before that.

A FIFO stays open while there is a regular file to close. The original closes the one of them that was not used for the longest time. A program can have a few commands fewer open than in the original, because starting one needs more places. When there is no room for a command to print to, PROCINFO\["NONFATAL"] lets the program go on, where the original ends. When there is none for `system()`, that can be `-1` with the reason in ERRNO, where the original still runs the command.

With PROCINFO\["NONFATAL"], `close()` of a file is `-1` when the last of what was printed could not be written. The original gives 0 there, as if the file were complete, and `fflush("/dev/stdout")` is 1. The original also ends with status 0 and no word of lost output after a warning, after `fflush()` of a name that is not open, after an edit in place, and where `/dev/fd/1` has NONFATAL and the output was printed without a name. After a write to a coprocess that has ended, ERRNO is Broken pipe, where the original leaves it empty.

A setting changed through SYMTAB, as in SYMTAB\["FS"] = ":", takes effect. In the original only the text of the variable changes. In both, NR, FNR, and NF cannot be changed there.

`typeof()` of a parameter is unassigned once the global variable that was passed for it has a value. The original says untyped. In a format such as %\*1\$\$d a second \$ is an error here.

Some errors at the end of the source, as for print (1 without its closing sign, name the last line, and the original names the one after it. An error that the original repeats for each use of a name is told once.

A typed pattern such as @/10/ in a variable is 0 beside a number and beside another typed pattern, as in the original, so @/a/ and @/b/ are equal. Beside anything else it is its text. The original takes it for 0 beside a field too, once something has used that field as a number. As a subscript it is its text, where the original can take 0 for each of them.

`-L` does not say that SYMTAB is an extension where `isarray()` or `length()` has an element of it. It tells of a call with too many arguments before the program runs, and the original only when it gets there. Functions that are not called, or not defined, can be in another order. A new value for NF in END brings the warning about fields there also when no record was read. Of a number with a fraction that a wrong CONVFMT makes a text of, it warns each time, and the original once for a value that is used again. For a fourth argument of `fts()`, it has one warning fewer. In a function that was given a field that the record does not have, it can warn of the parameter too. In a function that was given an array by another function, it can name the array by the parameter of either.

%s of `strftime()` is the timestamp that it was given. When the third argument asks for UTC, the original gives one that is off by the distance of the local time from UTC.

`lshift()` and `rshift()` by 64 or more give 0. The original shifts by what a division by 64 leaves.

A for loop over an array visits text subscripts in byte order, and then integers from the lowest. The original's order depends on how the array was filled. Set `PROCINFO["sorted_in"]` when the order matters. Among equal values, the integers of an array whose first subscript was an integer then go up, in a descending order too. The original can have negative ones in another order.

The reference is GNU Awk 5.2.1, the version in Debian 13. `-k` is an extension from a later version. As in the reference, \\u in a string is a plain u, and a warning names an escape sequence that means nothing.

`rand()` has a sequence of its own, so a program that sets `srand()` gets other numbers than from the original. PROCINFO\["version"] is Wonderland's version.

Text that is not valid in the locale keeps its bytes. `toupper()`, `tolower()`, and a precision or width in printf can replace or drop such a byte in the original. In `gsub()`, `gensub()`, and `split()`, a pattern that matches an empty string matches between characters, and not inside one as in the original. An RS that can match an empty string separates records only where it matches some text. The original loses text there.

In UTF-8, no pattern matches the bytes of a surrogate (U+D800 to U+DFFF) or of a code above U+10FFFF. In the original an expression such as a\[^x]b matches the second kind.

With IGNORECASE, the nine old shapes of Cyrillic letters, U+1C80 to U+1C88, are letters without case. In the original each of them and the letter of today stand for one another.

An element of an array that has no value yet stays without one when it is printed, and is equal to 0 and to "" after that too.

After an empty last round of a repeated group, `match()` gives the text of the round before. match("one,two,two", /((\[^,]\*)\*,){2}/, z) sets z\[2] to two, and the original leaves it empty.

\\\<, \\>, \\y, and \\B take no operator such as +. The original accepts one, and then finds nothing.

Calls that wait for one another can hold 512 MiB of values and strings. A program that needs more stops with an error.

In a UTF-8 locale a byte such as \\251 in FS, RS, or a pattern matches only where it stands alone, and not inside a character. The original can match it inside one in a pattern.

## Related

[awk(1)](awk.md), [sed(1)](sed.md)

[Manual page](../../userland/man/pages/man1/gawk.1) · [All commands](README.md)
