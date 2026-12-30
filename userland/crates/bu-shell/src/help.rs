//! `help`: short texts about the built-ins and the words of the language.
use crate::{
    ast::Bytes,
    builtins::{letters, write_out},
    expand::Text,
    pattern::{self, Pattern},
    shell::{Flow, Shell},
};

pub struct Topic {
    pub name: &'static str,
    /// The command line. An empty one is only the name.
    line: &'static str,
    /// What it does, in one sentence.
    short: &'static str,
    /// The options and the rest, in lines.
    text: &'static str,
}

pub const fn topic(
    name: &'static str,
    line: &'static str,
    short: &'static str,
    text: &'static str,
) -> Topic {
    Topic {
        name,
        line,
        short,
        text,
    }
}

const ZERO: &str = "The status is 0.";
const LAST: &str = "The status is that of the last command that ran, or 0 if none did.";
const VALID: &str = "The status is 0, or 1 after a name or a value that is not valid.";
const DECLARE: &str = "\
Without a name, show the variables. A plus sign in place of the hyphen takes an
attribute off. In a function the variable is local.

  -a\tan indexed array
  -A\tan associative array
  -f\tthe names are functions, whose text is shown
  -F\tthe same, with only the names of the functions
  -g\tthe global variable, also in a function
  -i\tan integer, whose assignments are arithmetic
  -I\ta local variable that starts with the outer value and attributes
  -l\tlowercase letters
  -n\ta reference to the variable that the value names
  -p\tshow the variables as commands that make them
  -r\tread only
  -t\ttrace: a function takes over the traps for DEBUG and RETURN
  -u\tuppercase letters
  -x\texported

The status is 0, or 1 after a name or a value that is not valid.";
const MAPFILE: &str = "\
The array is MAPFILE unless ARRAY names another one.

  -d DELIM\tend a line at DELIM in place of a newline
  -n COUNT\tread at most COUNT lines, or all with 0
  -O ORIGIN\tstart at this index, and keep the array as it is
  -s COUNT\tskip the first COUNT lines
  -t\tleave the delimiter out
  -u FD\tread from this file descriptor
  -C CALLBACK\trun this each time that QUANTUM lines came
  -c QUANTUM\tthe number of lines for -C, 5000 without it

The status is 0, or 1 if ARRAY is read only or not an indexed array.";
const SOURCE: &str = "\
A name without a slash comes from PATH, and then from the working directory. The
arguments are $1, $2, and so on while the file runs.

The status is that of the last command in the file, or 1 if it cannot be read.";
const TEST: &str = "\
Files: -e exists, -f regular file, -d directory, -L or -h symbolic link, -b block
device, -c character device, -p pipe, -S socket, -s not empty, -r can be read, -w can
be written, -x can be run, -u, -g, and -k have those mode bits, -O and -G belong to
the user and the group, -N was changed since it was read, and -t is a terminal by its
descriptor. A -nt B and A -ot B compare the times, and A -ef B is the same file.

Text: -z is empty, -n is not. A = B, A != B, A < B, and A > B compare.

Shell: -v NAME is set, -R NAME is a reference, and -o OPTION is on.

Numbers: A -eq B, -ne, -lt, -le, -gt, and -ge.

! negates, and -a, -o, and parentheses join expressions.

The status is 0 if the expression is true, 1 if it is false, and 2 after an error.";

const COMPLETE_KINDS: &str = "\
  -a\taliases, -b built-ins, -c commands, -d directories, -e exported variables
  -f\tfiles, -g groups, -j jobs, -k keywords, -s services, -u users
  -v\tvariables
  -o OPTION\tbashdefault, default, dirnames, filenames, noquote, nosort, nospace,
\tor plusdirs
  -A ACTION\tthe words of a kind, by its name
  -G GLOBPAT\tthe files that match a pattern
  -W WORDLIST\tthe words of this text, after its expansions
  -F FUNCTION\tthe words that a function leaves in COMPREPLY
  -C COMMAND\tthe lines that a command writes
  -X FILTERPAT\ttake the words out that match, or with ! those that do not
  -P PREFIX\tput this before each word
  -S SUFFIX\tput this after each word
";

/// The subjects in the order in which they are listed.
static TOPICS: [Topic; 76] = [
    topic("%", "job_spec [&]", "Bring a job to the front.", "\
A job by its number, as %1, or by the start of its command, as %vi. With & at the
end it goes on in the background. It is the same as fg or bg with the job.

The status is that of the job."),
    topic("(( ... ))", "(( expression ))", "Calculate.", "\
The expression is one of arithmetic, as for let, and needs no quotes.

The status is 0 if the result is not 0, and otherwise 1."),
    topic(".", ". filename [arguments]", "Run the commands of a file in this shell.", SOURCE),
    topic(":", "", "Do nothing.", "The words after it are still expanded.\n\nThe status is 0."),
    topic("[", "[ arg... ]", "Test files, text, and numbers.",
        "The same as test, with ] as its last word. See `help test'."),
    topic("[[ ... ]]", "[[ expression ]]", "Test without splitting words.", "\
The expressions of test, with these besides:

  ( EXPR )\tthe same as EXPR
  ! EXPR\ttrue if EXPR is false
  A && B\tboth, where B is only read if A is true
  A || B\tone of them, where B is only read if A is false

After = and != an unquoted word is a pattern. After =~ it is an extended regular
expression, and BASH_REMATCH gets the text of its groups.

The status is 0 if the expression is true, 1 if it is false, and 2 after an error."),
    topic("alias", "alias [-p] [name[=value] ... ]", "Set or show aliases.", "\
An alias replaces the first word of a command as it is read. Without a value,
show the alias. Without a name, show them all.

  -p\tshow all aliases

The status is 0, or 1 if a name has no alias."),
    topic("bg", "bg [job_spec ...]", "Continue stopped jobs in the background.", "\
Without a job, take the current one.

The status is 0, or 1 without job control or without such a job."),
    topic("bind", "bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]",
        "Set or show the keys and the variables of the line editor.", "\
An operand is a line as in .inputrc.

  -m KEYMAP\tthe keymap: emacs, emacs-standard, emacs-meta, emacs-ctlx, vi,
\tvi-move, vi-command, or vi-insert
  -l\tthe names of all functions
  -P\tthe functions and their keys
  -p\tthe same as lines for .inputrc
  -S\tthe macros and their keys
  -s\tthe same as lines for .inputrc
  -V\tthe variables and their values
  -v\tthe same as lines for .inputrc
  -X\tthe keys that run shell commands
  -q NAME\tthe keys of a function
  -u NAME\ttake all keys from a function
  -r KEYSEQ\ttake what these keys do away
  -f FILENAME\tread this file
  -x KEYSEQ:COMMAND\trun a shell command, which can change READLINE_LINE,
\tREADLINE_POINT, and READLINE_MARK

The status is 0, or 1 after an error."),
    topic("break", "break [n]", "Leave a loop.", "\
With N, leave that many loops, from the innermost out.

The status is 0, or 1 if N is less than 1."),
    topic("builtin", "builtin [shell-builtin [arg ...]]",
        "Run a built-in, also if a function has its name.",
        "The status is that of the built-in, or 1 if there is none of that name."),
    topic("caller", "caller [expr]", "Show where the function that runs was called.", "\
Without EXPR, show the line and the file. With a number, show the line, the
function, and the file of that call, where 0 is the last one.

The status is 0, or 1 outside a function."),
    topic("case", "case WORD in [PATTERN [| PATTERN]...) COMMANDS ;;]... esac",
        "Run the commands of the first pattern that matches.", "\
The patterns are those of file names. With ;& at the end the next commands run as
well, and with ;;& the other patterns are still tried.

The status is that of the last command that ran, or 0 if none did."),
    topic("cd", "cd [-L|[-P [-e]] [-@]] [dir]", "Change the working directory.", "\
Without DIR go to HOME, and with - to OLDPWD. A name without a slash in front is
looked for in the directories of CDPATH as well.

  -L\tkeep symbolic links in PWD, which is the default
  -P\tshow the physical directory in PWD
  -e\twith -P, fail if PWD cannot be found
  -@\tnot on this system, and an error

The status is 0, or 1 if the directory did not change."),
    topic("command", "command [-pVv] command [arg ...]",
        "Run a command, but not a function with its name.", "\
  -p\tlook for it in the directories of the standard utilities
  -v\tshow the path or the name that would run
  -V\ttell more about it

The status is that of the command, or for -v and -V 1 if it is not there."),
    topic("compgen", "compgen [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]",
        "Show the possible completions of a word.", ""),
    topic("complete", "complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]",
        "Say how the arguments of a command are completed.", ""),
    topic("compopt", "compopt [-o|+o option] [-DEI] [name ...]",
        "Change the options of a completion.", "\
Without a name, change them for the completion that runs now.

  -o OPTION\tturn it on, and with +o off
  -D\tfor the commands without a completion of their own
  -E\tfor an empty line
  -I\tfor the first word of a line

The status is 0, or 1 without such a completion."),
    topic("continue", "continue [n]", "Go on with the next turn of a loop.", "\
With N, go on with the loop that is N loops out.

The status is 0, or 1 if N is less than 1."),
    topic("coproc", "coproc [NAME] command [redirections]",
        "Run a command in the background with pipes to and from it.", "\
The array NAME, or COPROC, gets the descriptor to read from and the one to write
to. NAME_PID gets the number of the process.

The status is 0."),
    topic("declare", "declare [-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...]",
        "Set the values and the attributes of variables.", DECLARE),
    topic("dirs", "dirs [-clpv] [+N] [-N]", "Show the directories that pushd keeps.", "\
The first one is the working directory.

  -c\tforget them all
  -l\tdo not write a tilde for HOME
  -p\tone in each line
  -v\tthe same with numbers
  +N\tonly the one with this number, from 0 at the start
  -N\tonly the one with this number, from 0 at the end

The status is 0, or 1 without such a directory."),
    topic("disown", "disown [-h] [-ar] [jobspec ... | pid ...]", "Forget jobs.", "\
Without a job, take the current one. The shell does not tell of it any more, and
does not end it with the session.

  -a\tall jobs
  -h\tkeep the job in the list, but do not send it SIGHUP
  -r\tonly those that run

The status is 0, or 1 without such a job."),
    topic("echo", "echo [-neE] [arg ...]", "Write the arguments.", "\
  -n\tno newline at the end
  -e\tread backslash escapes
  -E\tdo not read them, which is the default

With -e: \\a bell, \\b backspace, \\c write no more, \\e escape, \\f form feed,
\\n newline, \\r carriage return, \\t tab, \\v vertical tab, \\\\ backslash, \\0NNN
octal, \\xHH hexadecimal, and \\uHHHH and \\UHHHHHHHH a character.

The status is 0, or 1 if the text cannot be written."),
    topic("enable", "enable [-a] [-dnps] [-f filename] [name ...]",
        "Turn built-ins on and off.", "\
Without a name, show the built-ins that are on. While one is off, its name runs the
command of PATH.

  -a\tshow all, and whether they are on
  -n\tturn off, or show those that are off
  -p\tshow the built-ins as commands
  -s\tonly those that POSIX calls special
  -f FILENAME\tan error, because this shell loads no built-ins from files
  -d\tan error, for the same reason

The status is 0, or 1 if a name is not that of a built-in."),
    topic("eval", "eval [arg ...]", "Run the arguments as a command.", "\
They become one line, with spaces between them.

The status is that of the command, or 0 without one."),
    topic("exec", "exec [-cl] [-a name] [command [argument ...]] [redirection ...]",
        "Put a command in the place of the shell.", "\
Without a command, the redirections stay for the shell.

  -a NAME\tthe name that the command gets as its own
  -c\tan empty environment
  -l\ta hyphen before the name, as for a login shell

The status is 0 without a command. A command that cannot run ends a script, unless
the shell option execfail is on."),
    topic("exit", "exit [n]", "End the shell.",
        "The status is N, or that of the last command."),
    topic("export", "export [-fn] [name[=value] ...] or export -p",
        "Give variables to the commands that run from now on.", "\
  -f\tthe names are functions
  -n\ttake the variables back
  -p\tshow what is exported

The status is 0, or 1 after a name or a value that is not valid."),
    topic("false", "", "Fail.", "The status is 1."),
    topic("fc", "fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]",
        "Show, edit, or run commands of the history.", "\
FIRST and LAST are numbers, or the start of a command. A negative number counts
back from the last one.

  -e ENAME\tthe editor, in place of FCEDIT, EDITOR, or vi
  -l\tshow the commands
  -n\twithout their numbers
  -r\tthe last one first
  -s\trun the command at once, with REP in place of PAT

The status is that of the command, or 1 after an error."),
    topic("fg", "fg [job_spec]", "Bring a job to the front.", "\
Without a job, take the current one.

The status is that of the job, or 1 without job control or without such a job."),
    topic("for", "for NAME [in WORDS ... ] ; do COMMANDS; done",
        "Run commands once for each word.", "\
NAME has the word. Without WORDS they are the arguments of the shell.

The status is that of the last command that ran, or 0 if none did."),
    topic("for ((", "for (( exp1; exp2; exp3 )); do COMMANDS; done",
        "Run commands as long as an expression is not 0.", "\
EXP1 is calculated first, EXP2 before each turn, and EXP3 after each one. An
expression that is not there counts as 1.

The status is that of the last command that ran."),
    topic("function", "function name { COMMANDS ; } or name () { COMMANDS ; }",
        "Give a name to commands.", "\
The words after the name are $1, $2, and so on while it runs, and FUNCNAME has the
name.

The status is 0, or 1 if a function of that name is read only."),
    topic("getopts", "getopts optstring name [arg ...]", "Read the options of a script.", "\
NAME gets the next letter, OPTARG its argument, and OPTIND the place of the next
word. A colon after a letter of OPTSTRING means that it takes an argument. NAME is
? after a letter that is not there. A colon at the start of OPTSTRING, or
OPTERR=0, turns the messages off.

The status is 0, and 1 at the end of the options."),
    topic("hash", "hash [-lr] [-p pathname] [-dt] [name ...]",
        "Show or remember where commands are.", "\
  -d\tforget the names
  -l\tshow them as commands
  -p PATHNAME\tremember this path for the name
  -r\tforget all
  -t\tshow the path of each name

The status is 0, or 1 if a name is not found."),
    topic("help", "help [-dms] [pattern ...]", "Show texts like this one.", "\
A pattern can match several names. Without one, list the names.

  -d\tone line about each
  -m\tin the form of a manual page
  -s\tonly the command line

The status is 0, or 1 if nothing matches."),
    topic("history", "history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]",
        "Show or change the history.", "\
With N, show the last N commands.

  -c\tforget them all
  -d OFFSET\tforget the one with this number, or a range as in 5-9
  -a\tadd the new commands of this session to the file
  -n\tread the commands that came to the file
  -r\tread the file
  -w\twrite the file
  -p\tshow the arguments after the expansion of !, and do not keep them
  -s\tkeep the arguments as one command

The file is FILENAME or HISTFILE. With HISTTIMEFORMAT each command has its time.

The status is 0, or 1 after an error."),
    topic("if", "if COMMANDS; then COMMANDS; [ elif COMMANDS; then COMMANDS; ]... [ else COMMANDS; ] fi",
        "Run commands if others work.", "\
The commands after the first if or elif whose status is 0 run, or those after else.

The status is that of the last command that ran, or 0 if none did."),
    topic("jobs", "jobs [-lnprs] [jobspec ...] or jobs -x command [args]", "Show the jobs.", "\
  -l\twith the numbers of the processes
  -n\tonly what is new
  -p\tonly the numbers of the processes
  -r\tonly those that run
  -s\tonly those that are stopped
  -x\trun COMMAND, with a process number in place of each job

The status is 0, or 1 without such a job. For -x it is that of COMMAND."),
    topic("kill", "kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]",
        "Send a signal to processes or jobs.", "\
The signal is TERM unless another one is named.

  -s SIGSPEC\tthe name of the signal
  -n SIGNUM\tits number
  -l\tlist the signals, or give the name for a number
  -L\tthe same as -l

The status is 0, or 1 if no signal was sent."),
    topic("let", "let arg [arg ...]", "Calculate.", "\
Each argument is an expression. From the operators that bind most:

  id++ id--\tadd or subtract 1 after the value is read
  ++id --id\tthe same before
  - + ! ~\tsigns, not, and the other bits
  **\tpower
  * / %\tmultiply, divide, and the remainder
  + -\tadd and subtract
  << >>\tshift the bits
  <= >= < >\tcompare
  == !=\tequal or not
  & ^ |\tbits: and, exclusive or, and or
  && ||\tand, or
  A ? B : C\tB if A is not 0, and otherwise C
  = *= /= %= += -= <<= >>= &= ^= |=\tassign

The status is 0 if the last result is not 0, and otherwise 1."),
    topic("local", "local [option] name[=value] ...", "Make variables of a function.", "\
The options are those of declare. The variables are there until the function ends,
also for the functions that it calls.

The status is 0, or 1 outside a function."),
    topic("logout", "logout [n]", "End a login shell.",
        "The status is N, or that of the last command."),
    topic("mapfile", "mapfile [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]",
        "Read lines into an array.", MAPFILE),
    topic("popd", "popd [-n] [+N | -N]", "Go back to the directory before pushd.", "\
  -n\tonly forget the directory, and stay
  +N\tforget the one with this number of dirs, from 0 at the start
  -N\tthe same, from 0 at the end

The status is 0, or 1 if there is none."),
    topic("printf", "printf [-v var] format [arguments]", "Write arguments in a format.", "\
  -v VAR\tput the text into a variable in place of writing it

Besides the conversions of printf(1), %b reads the escapes of echo -e, %q quotes
the argument for the shell, %Q does so after it applies the precision, and
%(FORMAT)T is a time in seconds, with -1 for now and -2 for the start of the shell.
%n writes nothing, and sets the variable that the argument names to the number of
bytes so far.
The format is used again until no argument is left.

The status is 0, or 1 after an error."),
    topic("pushd", "pushd [-n] [+N | -N | dir]", "Go to a directory, and keep the old one.", "\
Without an argument, trade places with the directory before.

  -n\tonly change the list, and stay
  +N\tturn the list, so that this number of dirs is first, from 0 at the start
  -N\tthe same, from 0 at the end

The status is 0, or 1 if the directory did not change."),
    topic("pwd", "pwd [-LP]", "Show the working directory.", "\
  -L\tas PWD has it, which is the default
  -P\twithout symbolic links

The status is 0, or 1 if it cannot be found."),
    topic("read", "read [-ers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]",
        "Read a line into variables.", "\
IFS splits the line. Each name gets a word, and the last one gets the rest. Without
a name, REPLY gets the line. A backslash protects the next character.

  -a ARRAY\tthe words become the elements of an array
  -d DELIM\tend at DELIM in place of a newline
  -e\tuse the line editor at a terminal
  -i TEXT\tstart the editor with this text
  -n NCHARS\tend after so many characters
  -N NCHARS\tthe same, also past a delimiter
  -p PROMPT\twrite this first, at a terminal
  -r\tbackslashes are like other characters
  -s\tdo not show what is typed
  -t TIMEOUT\tgive up after so many seconds
  -u FD\tread from this file descriptor

The status is 0, 1 at the end of the input, and more than 128 after a timeout."),
    topic("readarray", "readarray [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]",
        "Read lines into an array.", MAPFILE),
    topic("readonly", "readonly [-aAf] [name[=value] ...] or readonly -p",
        "Protect variables from changes.", "\
  -a\tindexed arrays
  -A\tassociative arrays
  -f\tfunctions
  -p\tshow what is read only

The status is 0, or 1 after a name or a value that is not valid."),
    topic("return", "return [n]", "Leave a function or a file that . runs.",
        "The status is N, or that of the last command."),
    topic("select", "select NAME [in WORDS ... ;] do COMMANDS; done",
        "Ask for one of several words.", "\
The words come as a list with numbers, and PS3 is the prompt. NAME gets the word,
and REPLY what was typed. It goes on until break or the end of the input.

The status is that of the last command that ran, or 0 if none did."),
    topic("set", "set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]",
        "Set options and the arguments of the shell.", "\
Without an argument, show the variables. A plus sign turns an option off.

  -a\texport each variable that changes (allexport)
  -b\ttell of jobs at once (notify)
  -e\tend after a command that fails (errexit)
  -f\tno file names for patterns (noglob)
  -h\tremember where commands are (hashall)
  -k\teach NAME=VALUE of a command is an assignment (keyword)
  -m\tjob control (monitor)
  -n\tread commands, but do not run them (noexec)
  -p\tno use of CDPATH and of a new GLOBIGNORE. +p gives up another user
\t(privileged)
  -r\tthe restrictions of bash -r, which last
  -t\tend after one command (onecmd)
  -u\tan unset variable is an error (nounset)
  -v\tshow the input (verbose)
  -x\tshow the commands (xtrace)
  -B\tbraces (braceexpand)
  -C\t> does not replace a file (noclobber)
  -E\tfunctions have the trap for ERR (errtrace)
  -H\texpansion of ! at a prompt (histexpand)
  -P\tno symbolic links in PWD (physical)
  -T\tfunctions have the traps for DEBUG and RETURN (functrace)
  -o NAME\tby name, which are those above and emacs, history, ignoreeof,
\tinteractive-comments, nolog, pipefail, posix, and vi
  --\tthe other words are arguments, also if there are none
  -\tthe same, and turn -v and -x off

The status is 0, or more after an option that is not valid."),
    topic("shift", "shift [n]", "Drop the first arguments.", "\
$2 becomes $1, and so on, or $N+1 becomes $1.

The status is 0, or 1 if there are not so many."),
    topic("shopt", "shopt [-pqsu] [-o] [optname ...]", "Set the options of bash.", "\
Without -s or -u, show the options.

  -o\tthe options of set -o
  -p\tshow them as commands
  -q\tshow nothing, and give only the status
  -s\tturn on
  -u\tturn off

The status is 0 if the options are on, and otherwise 1."),
    topic("source", "source filename [arguments]",
        "Run the commands of a file in this shell.", SOURCE),
    topic("suspend", "suspend [-f]", "Stop the shell until SIGCONT comes.", "\
  -f\talso a login shell, or one without job control

The status is 0, or 1 if it cannot stop."),
    topic("test", "test [expr]", "Test files, text, and numbers.", TEST),
    topic("time", "time [-p] pipeline", "Tell how long commands take.", "\
The real time, the time of the user, and that of the system. TIMEFORMAT is the
format.

  -p\tthe format of POSIX

The status is that of the pipeline."),
    topic("times", "", "Show the time that the shell and its commands used.", ZERO),
    topic("trap", "trap [-lp] [[arg] signal_spec ...]", "Run a command when a signal comes.", "\
An empty ARG ignores the signal. With - in its place, or without ARG, the signal
does again what it did before. Besides signals there are EXIT, DEBUG, RETURN, and
ERR. Without an argument, show the traps.

  -l\tlist the signals
  -p\tshow the traps for these signals, as commands

The status is 0, or 1 after a signal that is not valid."),
    topic("true", "", "Work.", ZERO),
    topic("type", "type [-afptP] name [name ...]", "Tell what a name would run.", "\
  -a\tall that it could be
  -f\twithout functions
  -p\tonly the path of a file
  -P\tthe path in PATH, also if it would run something else
  -t\tone word: alias, keyword, function, builtin, or file

The status is 0, or 1 if a name is not found."),
    topic("typeset", "typeset [-aAfFgiIlnrtux] name[=value] ... or typeset -p [-aAfFilnrtux] [name ...]",
        "Set the values and the attributes of variables.", DECLARE),
    topic("ulimit", "ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]", "Show or set what a process can use.", "\
LIMIT is a number, soft, hard, or unlimited. Without an option it is that of -f.

  -S\tthe soft limit
  -H\tthe hard limit
  -a\tall of them
  -c\tthe size of core files
  -d\tthe size of the data
  -e\tthe priority that nice can give
  -f\tthe size of the files that it writes
  -i\tsignals that wait
  -l\tthe memory that it can lock
  -m\tthe memory that it has in use
  -n\topen files
  -p\tthe size of a pipe, which cannot be set
  -q\tthe bytes in message queues
  -r\tthe real-time priority
  -s\tthe size of the stack
  -t\tprocessor time in seconds
  -u\tprocesses of the user
  -v\tvirtual memory
  -x\tlocks on files
  -R\tthe time that a real-time process runs before it waits

A system has only some of these. No system here has -b, -k, -P, or -T.

The status is 0, or 1 after an error."),
    topic("umask", "umask [-p] [-S] [mode]", "Show or set the mode bits that new files lose.", "\
  -p\tshow it as a command
  -S\tshow it with letters

The status is 0, or 1 if MODE is not valid."),
    topic("unalias", "unalias [-a] name [name ...]", "Remove aliases.", "\
  -a\tall of them

The status is 0, or 1 if a name has no alias."),
    topic("unset", "unset [-f] [-v] [-n] [name ...]", "Remove variables and functions.", "\
Without an option it is a variable, or if there is none, a function.

  -f\tfunctions
  -v\tvariables
  -n\ta reference itself, and not the variable that it names

The status is 0, or 1 if a name is read only or not valid."),
    topic("until", "until COMMANDS; do COMMANDS-2; done",
        "Run commands as long as others fail.", LAST),
    topic("variables", "variables - Names and meanings of some shell variables",
        "Some variables of the shell.", "\
  BASH_VERSION\tthe version of bash
  CDPATH\twhere cd looks for a directory
  GLOBIGNORE\tpatterns for names that no pattern finds
  HISTFILE\tthe file of the history
  HISTSIZE\tthe number of its commands
  HISTFILESIZE\tthe number of lines of the file
  HISTIGNORE\tpatterns for commands that are not kept
  HOME\tthe home directory
  HOSTNAME\tthe name of this machine
  IGNOREEOF\thow often Ctrl-D does not end the shell
  MAILCHECK\tthe seconds between looks for mail
  MAILPATH\tthe files of the mail
  PATH\twhere commands are
  PROMPT_COMMAND\tcommands before each prompt
  PS1\tthe prompt, and PS2 for the lines after the first
  PWD\tthe working directory
  SHELLOPTS\tthe options that are on
  TERM\tthe terminal
  TIMEFORMAT\tthe format of time
  DIRSTACK\tthe directories of dirs"),
    topic("wait", "wait [-fn] [-p var] [id ...]", "Wait for jobs to end.", "\
Without an ID, wait for all of them.

  -f\talso after a job stops
  -n\tuntil the next one ends
  -p VAR\tthe variable gets the number of the process whose status it is

The status is that of the last ID, 0 without one, and 127 if there is no such job."),
    topic("while", "while COMMANDS; do COMMANDS-2; done",
        "Run commands as long as others work.", LAST),
    topic("{ ... }", "{ COMMANDS ; }", "Put commands together.", "\
A redirection after it is for all of them. No subshell runs them.

The status is that of the last command."),
];

/// The topics of this shell in order, with those of the built-ins that `enable -f` turned on.
pub fn topics(shell: &Shell) -> Vec<&'static Topic> {
    let mut all: Vec<_> = TOPICS.iter().collect();
    for (own, _) in shell.loaded.values() {
        let name = own.builtin.name;
        all.retain(|topic| topic.name != name);
        let place = all.iter().position(|topic| topic.name > name);
        all.insert(place.unwrap_or(all.len()), &own.topic);
    }
    all
}

impl Topic {
    fn line(&self) -> &str {
        if self.line.is_empty() {
            self.name
        } else {
            self.line
        }
    }

    fn body(&self) -> String {
        let text = match self.name {
            "compgen" => format!("{COMPLETE_KINDS}\nThe status is 0, or 1 without a completion."),
            "complete" => format!(
                "Without a name, show the completions that are set.\n\n{COMPLETE_KINDS}\
                 \x20 -p\tshow the completions as commands\n\
                 \x20 -r\tremove them\n\
                 \x20 -D\tfor the commands without a completion of their own\n\
                 \x20 -E\tfor an empty line\n\
                 \x20 -I\tfor the first word of a line\n\n{VALID}"
            ),
            _ => self.text.to_string(),
        };
        let lines = [self.short, ""].into_iter().chain(text.lines());
        lines.map(|line| format!("    {line}\n")).collect()
    }

    fn page(&self) -> String {
        let Self { name, short, .. } = self;
        let (line, body) = (self.line(), self.body());
        format!(
            "NAME\n    {name} - {short}\n\nSYNOPSIS\n    {line}\n\nDESCRIPTION\n{body}\n\
             SEE ALSO\n    bash(1)\n"
        )
    }
}

/// What a built-in writes for `--help`. Some take it as an operand.
pub fn for_builtin(shell: &Shell, name: &[u8]) -> Option<Flow<i32>> {
    if [
        &b":"[..],
        b"[",
        b"bind",
        b"echo",
        b"false",
        b"test",
        b"true",
    ]
    .contains(&name)
    {
        return None;
    }
    let loaded = std::str::from_utf8(name).ok();
    let loaded = loaded.and_then(|name| shell.loaded.get(name));
    let topic = match loaded {
        Some((own, _)) => Some(&own.topic).filter(|_| own.explains),
        None => TOPICS.iter().find(|topic| topic.name.as_bytes() == name),
    }?;
    let text = format!("{}: {}\n{}", topic.name, topic.line(), topic.body());
    // It is not what was asked of the command, so the status is that of usage.
    Some(write_out(shell, name, text.as_bytes()).map(|status| status.max(2)))
}

/// All topics in two columns.
fn list(shell: &Shell) -> String {
    let mut text = String::from(
        "These commands are a part of the shell. `help NAME' tells about one of them, and\n\
         `man bash' about the shell. A star stands before a command that enable turned off.\n\n",
    );
    let width = shell
        .value(b"COLUMNS")
        .and_then(|n| String::from_utf8(n).ok()?.parse().ok());
    let half = width.filter(|width| *width >= 40).unwrap_or(80) / 2;
    let cell = |topic: &Topic| {
        let star = if shell.disabled.contains(topic.name.as_bytes()) {
            '*'
        } else {
            ' '
        };
        let line = topic.line();
        if line.len() > half - 3 {
            format!("{star}{}>", &line[..half - 3])
        } else {
            format!("{star}{line}")
        }
    };
    let topics = topics(shell);
    let (left, right) = topics.split_at(topics.len().div_ceil(2));
    for (i, topic) in left.iter().enumerate() {
        let second = right.get(i).map(|topic| cell(topic)).unwrap_or_default();
        text += format!("{:<half$}{second}", cell(topic)).trim_end();
        text.push('\n');
    }
    text
}

pub fn help(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, patterns) = match letters(shell, args, b"dms", "[-dms] [pattern ...]") {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    if patterns.is_empty() {
        let text = list(shell);
        return write_out(shell, b"help", text.as_bytes());
    }
    let has = |letter| letters.contains(&letter);
    let mut text = String::new();
    if patterns.iter().any(|word| {
        let text = Text::pattern(word);
        pattern::is_active(text.bytes(), text.flags(), false)
    }) {
        let words: Vec<_> = patterns
            .iter()
            .map(|word| String::from_utf8_lossy(word))
            .collect();
        text = format!("Subjects like `{}':\n\n", words.join("' or `"));
    }
    let mut found = false;
    let topics = topics(shell);
    for word in patterns {
        let exact = |topic: &&Topic| topic.name.as_bytes() == &word[..];
        let pattern = Pattern::plain(word, shell.charset());
        let matches = |topic: &&Topic| pattern.matches(topic.name.as_bytes());
        let begins = |topic: &&Topic| topic.name.as_bytes().starts_with(word);
        let own = || topics.iter().copied();
        let mut chosen: Vec<_> = own().filter(exact).collect();
        if chosen.is_empty() {
            chosen = own().filter(matches).collect();
        }
        if chosen.is_empty() {
            chosen = own().filter(begins).collect();
        }
        found |= !chosen.is_empty();
        for topic in chosen {
            let (name, line) = (topic.name, topic.line());
            text += &if has(b'd') {
                format!("{name} - {}\n", topic.short)
            } else if has(b'm') {
                topic.page()
            } else if has(b's') {
                format!("{name}: {line}\n")
            } else {
                format!("{name}: {line}\n{}", topic.body())
            };
        }
    }
    if !found {
        let last = patterns.last().map_or(&b""[..], |word| word);
        shell.error(
            &[
                b"help: no help topics match `",
                last,
                b"'.  Try `help' for a list.",
            ]
            .concat(),
        );
        return Ok(1);
    }
    write_out(shell, b"help", text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_has_a_topic() {
        for name in crate::builtins::table().keys() {
            assert!(TOPICS.iter().any(|topic| topic.name == *name), "{name}");
        }
    }
}
