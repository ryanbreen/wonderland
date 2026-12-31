<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mail.1. Do not edit it by hand. -->

# mail

Send messages, and read the ones that came.

Compared with **bsd-mailx 8.1.2-0.20220412cvs**, the version in Debian 13, in 39 of its [54 test cases](../../userland/mail/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> mail has no right of its own and needs none. Do not install it set-user-ID or set-group-ID. The system lets it read only the mailbox of the caller.
>
> On a terminal, the control characters of a message are shown as text, such as `^[` for Escape, so a message cannot move the cursor, change the title, or answer for you. In a file or a pipe they stay as they are.
>
> While mail writes the mailbox, it holds the lock file and the lock that [sendmail(8)](sendmail.md) takes. A message that comes while you read stays. Where the folder allows no lock file, only the second lock is held. The files that mail makes for this work are yours, and nobody else can read them.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Sending](#sending) · [Reading](#reading) · [Files and other parts](#files-and-other-parts) · [Settings](#settings) · [Environment](#environment) · [Exit status](#exit-status) · [Files](#files) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Send the output of a command.

```sh
df -h | mail -s 'disks today' ann
```

Read your mail, print message 2, delete it, and leave.

```sh
mail
2
d
q
```

Look into a file of old messages.

```sh
mail -f ~/mbox
```

Do something only when there is mail.

```sh
mail -e && echo 'You have mail.'
```

## Usage

```
mail [-dEIinv] [-A FILE] [-a FIELD] [-b NAMES] [-c NAMES] [-r FROM] [-s SUBJECT]
     NAME...
mail [-deHIiNnv] [-u USER]
mail [-deHIiNnv] -f [FILE]
```

With names, send a message to them. The text is standard input until its end. Without names, read your mail: mail lists the messages in `/var/mail/USER`, and then waits for commands after the prompt &. The name mailx is the same program.

A name is an account of this system, an address, or an alias of yours. [sendmail(8)](sendmail.md) delivers the message, so mail for an account of this system arrives without any mail server.

## Options

- **`-s SUBJECT`**\
  Give the subject.

- **`-c NAMES`**, **`-b NAMES`**\
  Send copies, or blind copies, to these names, with commas or blanks between them.

- **`-A FILE`**\
  Attach a file. Give the option again for each other one.

- **`-a FIELD`**\
  Add a line to the header, such as "X-Loop: yes".

- **`-r FROM`**\
  Give the sender's address.

- **`-E`**\
  Send nothing if the message is empty.

- **`-f [FILE]`**\
  Read this file, or your mbox. The option ends the options, and the file comes after all of them.

- **`-u USER`**\
  Read the mail of USER, which the system allows only to USER and root.

- **`-e`**\
  Print nothing. The exit status is 0 if there is mail.

- **`-H`**\
  List the messages and end.

- **`-N`**\
  Do not list the messages first.

- **`-I`**\
  Work as on a terminal, with prompts and escapes, whatever the input is.

- **`-i`**\
  Ignore `Ctrl-C` while you write.

- **`-n`**\
  Do not read `/etc/mail.rc`.

- **`-v`**\
  Show how the message is delivered.

- **`-d`**\
  Show what would be sent, written, or run, and do none of it.

- **`--help`**, **`--version`**\
  Show the usage, or the version.

## Sending

On a terminal, mail asks for the subject if `-s` does not give it. `Ctrl-D` on an empty line ends the message and sends it. The first `Ctrl-C` is a question, and the second gives the message up and adds it to `~/dead.letter`. So does every other way in which a message that you began is not sent, except \~x: an error, the end of the terminal, or a signal that ends mail.

A line that begins with \~ is an escape. Outside a terminal there are none, unless `-I` asks for them.

- **`~t NAME...`**, **`~c NAME...`**, **`~b NAME...`**\
  Add recipients, ones for copies, or ones for blind copies.

- **`~s SUBJECT`**, **`~R ADDRESS`**\
  Set the subject, or the address for replies.

- **`~h`**\
  Ask for the recipients and the subject again.

- **`~r FILE`**, **`~< FILE`**, **`~d`**\
  Put in a file, or dead.letter.

- **`~f LIST`**, **`~m LIST`**\
  Put in messages that you read, with \~m behind the text of indentprefix. \~F and \~M put them in with every header field.

- **`~@ FILE...`**\
  Attach files. Without a name, list the files that are attached.

- **`~e`**, **`~v`**\
  Change the message with EDITOR, or with VISUAL.

- **`~p`**, **`~w FILE`**\
  Show the message, or write it to a new file.

- **`~! COMMAND`**, **`~| COMMAND`**\
  Run a command of the shell, or give it the message and take what it prints.

- **`~: COMMAND`**, **`~_ COMMAND`**\
  Give a command of mail that needs no mailbox.

- **`~q`**, **`~x`**, **`~.`**\
  Give the message up and keep it in dead.letter, give it up, or end it and send it. The end asks for copies when askcc or askbcc is on.

- **`~~`**\
  Begin a line with \~.

## Reading

The list shows a screen of messages, with > at the current one. N is a new message, U an unread one, P one that you keep, M one that goes to your mbox, and \* one that you saved.

A command can be cut short: p is print. An empty line prints the next message. LIST stands for one message or several, and without it the command is for the current one.

- **`NUMBER`**, **`p LIST`**, **`P LIST`**\
  Print messages. P shows the header fields too that ignore hides. type is the same.

- **`Show LIST`**\
  Print messages as they came, with nothing decoded.

- **`parts LIST`**\
  List the parts of messages: the number of each, the name of its file, its type, and its size.

- **`detach LIST FOLDER`**\
  Save the files that are attached to messages in a folder. See [Files and other parts](#files-and-other-parts).

- **`n`**, **`+`**, **`-`**\
  Go to the next message, or to the one before, and print it.

- **`more LIST`**, **`top LIST`**, **`size LIST`**\
  Read messages with PAGER, print their first lines, or print how large they are.

- **`h`**, **`z`**, **`z-`**, **`f LIST`**\
  List the screen of the current message, the next one, or the one before, or list these messages.

- **`d LIST`**, **`dp`**, **`u LIST`**\
  Delete messages, delete one and print the next, or take that back.

- **`s LIST FILE`**, **`c LIST FILE`**, **`w LIST FILE`**\
  Add messages to a file. s marks them as saved, so they leave your mailbox at the end, and c does not. w writes only their text, decoded as p shows it.

- **`r LIST`**, **`R LIST`**\
  Reply to the sender and all recipients, or only to the sender.

- **`m NAME...`**\
  Write a new message.

- **`hold LIST`**, **`mbox LIST`**, **`unread LIST`**\
  Keep messages in the mailbox, move them to your mbox at the end, or count them as unread.

- **`e LIST`**, **`v LIST`**\
  Change messages with EDITOR, or with VISUAL. When the editor fails, or what you wrote is no message any more, it is kept in a file, which mail names.

- **`| LIST COMMAND`**\
  Give messages to a command of the shell. pipe is the same.

- **`file FILE`**, **`folders`**\
  Go to another file. % is your incoming mail, %USER that of a user, # the last file, & your mbox, and +NAME a file in your folder of folders, which folders lists. Without FILE, tell which file this is.

- **`inc`**\
  Look for new messages. They also stay safe without it. New text at the end of the file that is no message stays where it is, and mail says how much there is.

- **`! COMMAND`**, **`cd FOLDER`**, **`shell`**, **`echo WORD...`**\
  Run a command of the shell, change the folder, start a shell, or print words.

- **`q`**\
  Leave. What you read goes to `~/mbox`, what you deleted or saved goes away, and the rest stays. `Ctrl-D` does the same.

- **`x`**\
  Leave, and change nothing.

- **`?`**, **`list`**, **`version`**\
  Show the commands, their names, or the version.

A LIST has numbers, ranges such as 2-5, \* for all, \$ for the last, ^ for the first, . for the current one, the sender's address, /TEXT for a part of the subject, and `:n`, `:o`, `:r`, `:u`, or `:d` for new, old, read, unread, or deleted messages.

## Files and other parts

mail knows MIME, which messages use for files, for pictures, and for text that is more than ASCII. p, more, \~f, and \~m show the text of every part, decoded and in the character set of your terminal. A character that this set does not have becomes a question mark. Subjects and names in the header are decoded as well, in the list of messages too, and /TEXT looks in the decoded subject.

When a message has the same text in several forms, mail shows the plain one. HTML alone is shown as text, with the address of each link behind it. A message in the message is shown with its own header. Everything else is one line, such as \[Part 2: plan.pdf, application/pdf, 1234 bytes].

detach saves these files byte for byte as they were sent. It never writes over a file: a second plan.pdf becomes plan-1.pdf. Folders in the name of a file do not count, and a dot or a hyphen at its start becomes an underscore. A part without a name is called part-2 or message-2.eml, with its number. Who can read the file depends on the umask, as for every new file, so run `umask 077` before mail to keep it to yourself.

`-A` and `~@` send files as attachments, with a type that comes from the end of their names. What is more than ASCII in a subject, in the names of people, or in a field of `-a` is encoded on its way out.

The character set is the one that the locale names (`LC_ALL`, `LC_CTYPE`, or LANG), or else UTF-8.

## Settings

mail reads the commands in `/etc/mail.rc` and then those in `~/.mailrc`, or in the file that MAILRC names. Without `/etc/mail.rc`, it asks for the subject, appends to mbox, and hides fields such as Received, Message-Id, and References.

- **`set NAME`**, **`set NAME=VALUE`**, **`unset NAME`**\
  Turn a setting on or off. set alone shows all. noNAME turns NAME off.

- **`alias NAME ADDRESS...`**, **`unalias NAME`**\
  Give several addresses one name, or forget it. group is the same as alias.

- **`alternates NAME...`**\
  Tell which other addresses are yours, so that no reply goes to them.

- **`ignore FIELD...`**, **`retain FIELD...`**\
  Hide header fields, or show only these. saveignore and saveretain do so for messages that are saved.

- **`source FILE`**\
  Read commands from a file.

- **`if s`**, **`if r`**, **`else`**, **`endif`**\
  Read commands only while mail sends, or while it reads.

Settings that are on or off: append, ask and asksub, askcc, askbcc, autoinc, autoprint, debug, dot, expandaddr, hold, ignore, ignoreeof, keepsave, metoo, noheader, nosave, quiet, Replyall, searchheaders, skipempty, and verbose.

Settings with a value:

- **`EDITOR`**, **`VISUAL`**, **`PAGER`**, **`LISTER`**, **`SHELL`**\
  The programs that commands use. The environment can give them too.

- **`MBOX`**, **`folder`**, **`record`**\
  Where read messages go, the folder of folders, and a file that gets a copy of each message that you send.

- **`crt`**\
  Messages with more lines than this go through PAGER. Without a value it is the height of the terminal.

- **`screen`**, **`toplines`**, **`indentprefix`**, **`escape`**\
  The lines of the list, the lines of top, the text before each line of \~m, and the character in place of \~.

- **`REPLYTO`**, **`sendmail`**\
  The address for replies, and the program that sends.

## Environment

MAIL names your mailbox in place of `/var/mail/USER`, and DEAD the file in place of dead.letter. HOME, MAILRC, and the programs above count too.

## Exit status

0 when all went well, and 1 for an error, a command that failed, or no mail. A command that failed marks no message as saved or read.

## Files

- **`/var/mail/USER`**\
  Your incoming mail.

- **`~/mbox`**, **`~/dead.letter`**\
  The messages that you read, and what was not sent.

- **`~/.mail-saved-...`**\
  What your mailbox is about to hold, while mail writes it. If mail or the system ends in the middle, the next mail finishes the work from this file and says so.

- **`~/mail-saved-NAME-N`**\
  The same, when the mailbox has changed in the meantime so that it does not fit any more. mail names the file and leaves it to you.

## Limits

Signatures are not verified, and encrypted parts are not decrypted. They can be saved with detach. HTML is shown without its layout: the cells of a table follow each other. \~f puts the text of a message into a letter, and not its files. No part is opened with another program.

A message can have 1000 parts, up to 20 deep in one another. What holds more than that is one part, which can be saved.

top, |, e, and v take a message as it came.

A file name can have \~, `$NAME`, and + for the folder of folders. Patterns such as `*.txt` are not expanded.

The setting prompt has no effect, as in the original. metoo is accepted, and you stay in your aliases without it. keep is always on: an empty mailbox is not removed.

A name with a / or | is a file or a command only with the setting expandaddr, and only when you typed it. One that stands in a message is always an address.

mail does not go on without an account: the user ID needs a line in `/etc/passwd`.

Debian has the name Mail for it too. It is missing here, because a folder of macOS cannot hold both mail and Mail.

These differ from the original on purpose. An empty line comes before a message that is added to a file, so that it does not become a part of the last one there. A failed command changes no message and counts for the exit status. Names after `-c` and `-b` are split at commas before aliases are looked up. With `-d`, no file is written and no command runs, and \~. asks for copies as a period does.

If mail ends while it moves messages to your mbox, they can be in both files afterward, but never in none.

If the system stops in the middle of the rewrite of a mailbox, a letter can be lost only if another one that is the same byte for byte arrives before that user's next mail.

When root changes the mailbox of another user with `-u` and is cut off, it is root's next mail `-u` for that user that finishes the change, and not the user's own mail.

## Where it works

On macOS and FreeBSD, mail sends through the system's own `/usr/sbin/sendmail`, and reads `/var/mail/USER`, where that delivers.

## Related

[at(1)](at.md), [sendmail(8)](sendmail.md), [cron(8)](cron.md), [wall(1)](wall.md), [write(1)](write.md)

[Manual page](../../userland/man/pages/man1/mail.1) · [All commands](README.md)
