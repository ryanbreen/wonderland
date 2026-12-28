<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/telnet.1. Do not edit it by hand. -->

# telnet

Open a network terminal.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in all of its [17 test cases](../../userland/telnet/suite).

> [!NOTE]
> See [Limits](#limits) and [Differences](#differences) for what is missing or different.

**On this page:** [Usage](#usage) · [Options](#options) · [Commands](#commands) · [The file ~/.telnetrc](#the-file-telnetrc) · [Text that no longer matters](#text-that-no-longer-matters) · [Environment](#environment) · [Exit status](#exit-status) · [Limits](#limits) · [Differences](#differences)

## Usage

```
telnet [-468acdEKLr] [-b ADDRESS] [-e CHAR] [-l USER] [-n FILE] [-X TYPE] [HOST [PORT]]
```

Connect to a telnet server, or to any service that talks in lines of text, and pass on what both sides type. PORT is a number or the name of a service, and 23 if it is absent. Without HOST, telnet asks for commands.

Everything goes over the network in clear text, passwords included. Use telnet for a login only on a network you trust.

With PORT, telnet starts no conversation about telnet's own options, so that a mail or web server gets only what you type. A minus sign ahead of the port asks for that conversation all the same, as in `telnet -- HOST -2323`.

At first, the terminal shows what you type, and the server gets a line when you press Enter. A server that wants single keys, as one with a login does, asks for them, and then shows the keys itself. With the option LINEMODE, the server says which keys the terminal handles.

The key Control-] leads to the prompt "telnet> ". The commands are below. An empty line goes back to the session, and so does a command that had an effect. Text that comes with the key, in a paste or from a file, is the start of the command. When a command goes back to the session, the lines after it go to the server. The same key twice, in one paste, goes to the server once.

When the input is a file or a pipe, the connection ends with it. Text that the server has already sent still shows. Control-C ends telnet then. While telnet passes on lines, one in a file can end with CR LF as well as with LF, and the server gets CR LF for both.

When nobody reads the output any more, as after [head(1)](head.md) in a pipeline, telnet sets the terminal back and ends.

## Options

- **`-4`**, **`--ipv4`**\
  Connect to IPv4 addresses only.

- **`-6`**, **`--ipv6`**\
  Connect to IPv6 addresses only.

- **`-8`**, **`--binary`**\
  Ask the server for all 8 bits, and for no change to the ends of lines, in both directions.

- **`-a`**, **`--login`**\
  Send the name of the user to a server that asks for the variable USER. It is the value of USER, or the name for the user ID.

- **`-b ADDRESS`**, **`--bind=ADDRESS`**\
  Connect from this address of this machine, or from the one of this name.

- **`-c`**, **`--no-rc`**\
  Do not read `~/.telnetrc`.

- **`-d`**, **`--debug`**\
  Set the debugging flag of the connection, so that the system can record its packets. Not every user can, and a message says so.

- **`-e CHAR`**, **`--escape=CHAR`**\
  Use CHAR in place of Control-]. CHAR is a character, or ^ and a letter for a control character. Nothing means no such key. After `-r`, this is the key for `-r`.

- **`-E`**, **`--no-escape`**\
  Have no such key.

- **`-K`**, **`--no-login`**\
  Undo `-a` ahead of this. The name of `-l` goes to the server all the same.

- **`-l USER`**, **`--user=USER`**\
  Send this name, as `-a` does with the own one.

- **`-L`**, **`--binary-output`**\
  Ask the server for all 8 bits on the way out only.

- **`-n FILE`**, **`--trace=FILE`**\
  Write there what the toggles netdata, options, and termdata record.

- **`-r`**, **`--rlogin`**\
  Have the key \~ at the start of a line in place of Control-]. With a dot after it, it ends the session. With Control-Z, it stops telnet. With Control-], it leads to the prompt. Twice, it goes to the server once. This includes `-a`.

- **`-X TYPE`**, **`--disable-auth=TYPE`**\
  Do not use this type of authentication. This telnet has none but NULL, which sends no proof, so nothing is left to turn off.

- **`-?`**, **`--help`**; **`--usage`**; **`-V`**, **`--version`**\
  Show the options, show them in short, or show the version.

The options `-4`, `-6`, `-b`, and `-l` also count for each connection that the command open makes, unless it has one of its own in their place.

Two options of other versions are refused: `-x`, `--encrypt` and `-k`, `--realm`. See [Differences](#differences).

## Commands

A name can be cut short as long as only one begins with it. This goes for commands and for most of their words. Quotation marks of either kind hold a word with spaces together. With ? as its word, a command that takes words lists them.

### Connections

- **`open [-4] [-6] [-a] [-l USER] [-b ADDRESS] HOST [PORT]`**\
  Connect. The options are those of the command line. Without a word, telnet asks for them. They are for this connection only, except for `-a`, which turns autologin on. With ? or help in place of HOST or PORT, telnet looks up no host and shows how to use open.

- **`close`**\
  End the connection. When telnet began with HOST, it ends as well.

- **`logout`**\
  Ask the server to end the session. A server that cannot do that goes on.

- **`quit`**\
  End the connection and telnet. The end of the input does the same.

- **`status`**\
  Show the server and the way in which the session works.

- **`z`**\
  Stop telnet, for the shell to go on.

- **`! [COMMAND]`**\
  Run a command, or a shell, on this machine. The shell is the value of SHELL, or `/bin/sh`. The command goes to it as it is, quotation marks included. Control-C is for the command alone, and Control-Z stops telnet with it.

- **`? [COMMAND]...`**, **`help [COMMAND]...`**\
  List the commands, or say what some do.

### Special sequences

`send` *WORD*... sends the sequences of the protocol: `abort`, `ao` (lose the output), `ayt` (are you there), `brk`, `ec` (erase a character), `el` (erase the line), `eof`, `eor` (end of a record), `escape` (the key for the prompt), `ga` (go ahead), `ip` (interrupt), `nop`, and `susp`. `break` is another name for brk, and `interrupt`, `intp`, and `intr` are for ip.

- **`synch`**\
  Tell the server to throw away what it has not read. The mark for that goes as urgent data.

- **`getstatus`**\
  Ask the server which options it has. Use "toggle options" to see the answer.

- **`do`**, **`dont`**, **`will`**, **`wont OPTION`**\
  Ask for an option, or for its end. OPTION is a number, or a name in the list that "send do ?" shows.

### The mode of the session

`mode` *MODE* asks the server for another mode:

- **`character`**, **`line`**\
  Send single keys, or whole lines.

- **`isig`**, **`edit`**, **`softtabs`**, **`litecho`**\
  Turn on what the option LINEMODE has: the terminal takes the keys that interrupt, it handles the keys that correct a line, it makes spaces from tabs, or it shows control characters as they are. A minus sign ahead of the name turns it off.

### Keys

`set` *NAME CHAR* sets a key and `unset` *NAME* removes one. CHAR is a character, ^ and a letter, or off.

- **`escape`**\
  The key for the prompt, at first Control-].

- **`rlogin`**\
  The key at the start of a line that `-r` has.

- **`echo`**\
  The key that turns the echo of the terminal off and on, at first Control-E. It works while whole lines go out without LINEMODE. Use it before a password that the server does not hide. With a key for forw1 or forw2, it works only after Enter.

- **`interrupt`**, **`quit`**, **`susp`**, **`flushoutput`**, **`eof`**, **`ayt`**\
  The keys that become the sequences ip, brk, susp, ao, eof, and ayt while the terminal handles lines. With LINEMODE, quit is abort. The key for eof counts at the start of a line. The key for ayt works once "set ayt" has set it.

- **`erase`**, **`kill`**, **`lnext`**, **`reprint`**, **`worderase`**, **`start`**, **`stop`**, **`forw1`**, **`forw2`**\
  The keys that the terminal has while it handles lines. The last two end a line as Enter does, and are at first the keys eol and eol2 of the terminal.

`set` *tracefile FILE* does what `-n` does. A minus sign means standard output.

- **`slc export`**, **`slc import`**, **`slc check`**\
  With LINEMODE, tell the server about our keys, take the server's first ones, or take those that it has now.

### Toggles

`toggle` *NAME*... changes a setting to the opposite, and `set` and `unset` turn it on and off.

- **`autoflush`**\
  After a key that interrupts, show nothing until the server has seen it. This is on, unless the terminal has noflsh.

- **`autosynch`**\
  Send synch after ip, brk, and abort.

- **`autologin`**\
  Send the name of the user at the next connection, as `-a` does.

- **`skiprc`**\
  Do not read `~/.telnetrc`.

- **`binary`**, **`inbinary`**, **`outbinary`**\
  Ask for all 8 bits in both directions, from the server, or to it.

- **`crlf`**\
  Send a carriage return as CR LF, not as CR NUL. This matters while single keys go out. A line always ends with CR LF.

- **`crmod`**\
  Show a carriage return from the server as the end of a line.

- **`localchars`**\
  Shown by display. See [Differences](#differences).

- **`debug`**\
  Do what `-d` does.

- **`netdata`**, **`prettydump`**, **`termdata`**\
  Record the bytes of the network, in a form that is easier to read, or the bytes of the terminal. This includes passwords.

- **`options`**\
  Record which options the two sides ask for and refuse.

`display` \[*NAME*]... shows keys and toggles, and with a connection also the state of each option.

### Variables for the server

A server can ask for variables. It gets the values of the exported ones only: at first DISPLAY and PRINTER, and USER with `-a`, `-l`, or `-r`. For another one that it names, it hears that the variable has no value.

- **`environ define NAME VALUE`**\
  Set and export a variable.

- **`environ undefine NAME`**\
  Forget it.

- **`environ export NAME`**, **`environ unexport NAME`**\
  Let the server have the value, or not.

- **`environ send NAME`**\
  Send one now, to a server that takes variables.

- **`environ list`**\
  Show all. A star marks the exported ones.

### Authentication and encryption

- **`auth status`**, **`auth enable TYPE`**, **`auth disable TYPE`**\
  Show or change the types of authentication. The only one is NULL.

- **`encrypt`**\
  No type of encryption is here, so its subcommands say that, and nothing is ever encrypted.

## The file \~/.telnetrc

After a connection opens, telnet runs the commands for its host. A line that begins with a name has commands for that host, and the lines after it that begin with a space or a tab belong to it. The name counts as you gave it to telnet, in any case, and `DEFAULT` stands for all. A line that begins with # is a comment. What the commands do to variables is for this connection only. Keys and toggles stay as they are for the next one. A file that everybody can write, or that belongs to somebody other than you and root, is not used. For example:

```
mail.example toggle crlf
DEFAULT set escape ^P
        environ export LANG
```

## Text that no longer matters

A server can mark a place in its text and hurry the mark, as it does when an interrupt ends a program. telnet drops the text ahead of the mark that it has not shown yet, and still acts on the options in it.

## Environment

HOME has the file above, SHELL runs the command !, and TERM is the type of the terminal for the server. DISPLAY, PRINTER, and USER can go to the server.

## Exit status

0 at the end of the session, whichever side ended it, 1 when HOST on the command line got no connection or an option is refused, and 64 after a wrong option.

## Limits

The old form of the option for variables (RFC 1408) is refused. The current one is RFC 1572.

A list of variables or keys from a server can have 64 KiB. The rest of a longer one is lost.

The prompt takes plain lines, with no editing beyond the keys of the terminal.

While 64 KiB wait for a server that does not read, telnet reads nothing from it. The key for the prompt still works. After the end of the input, at most about 8 MiB more from the server show, and a server that takes nothing for a second gets no more.

## Differences

These are from the telnet of GNU Inetutils in Debian.

- That one takes `-x` and `-k` and goes on in clear text, since it has no type of encryption. Here they are errors. It also offers encryption at the start of a session, which no server can use, and has toggles for debugging encryption and authentication, which this one does not have.
- It knows Kerberos as a type of authentication. This one does not.
- The key for echo has no effect there until something else changes the mode, so a password can show. Here it works at once, without Enter. While the echo is off, "status" says so.
- The key for ayt goes to the server as it is there, whatever "set ayt" says.
- forw1 and forw2 are one key there, and two here.
- At the end of the input, and at Control-] in the middle of it, text ahead of that is lost there. Here it goes to the server first. Lines in a file after the command open, or after another one that goes back to the session, are lost there too, and go to the server here.
- A line of a file that ends with CR LF arrives as CR NUL CR LF there.
- A second connection of the same telnet begins afresh here. There, options of the last one stay.
- `-4`, `-6`, `-b`, and the name of `-l` on the command line have no effect there on a connection that the command open makes.
- Control-C at the prompt gives a new prompt. There, it also interrupts the program on the server. Control-C in a command that ! runs does the same there, and without a connection it ends telnet.
- A server cannot give the key for the prompt another meaning here. A variable that it names several times in one request goes to it once.
- "send do 3" asks for option 3 here. There it asks for option 29, whose name begins with 3.
- The words of ! keep their quotation marks here.
- That one uses a `~/.telnetrc` whoever it belongs to and whoever can write it.
- In both, whether the terminal takes the keys that interrupt depends on the mode alone, and each command turns localchars on again.

[Manual page](../../userland/man/pages/man1/telnet.1) · [All commands](README.md)
