<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gpg-agent.1. Do not edit it by hand. -->

# gpg-agent

Keep private keys for gpg and ssh, and remember their passphrases for a while.

Compared with **GnuPG 2.4.7**, the version in Debian 13, in 25 of its [33 test cases](../../userland/gpg-agent/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This program has had no outside audit. Do not rely on it to protect secrets.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Signals](#signals) · [Environment](#environment) · [Files](#files) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Remember passphrases for an hour after their last use, and at most for eight.

```sh
echo default-cache-ttl 3600 >> ~/.gnupg/gpg-agent.conf
echo max-cache-ttl 28800 >> ~/.gnupg/gpg-agent.conf
gpgconf --reload gpg-agent
```

Forget everything before you leave the desk.

```sh
gpg-connect-agent reloadagent /bye
```

Sign on a server with the keys of this computer, which stay here.

```
socket=$(gpgconf --list-dirs agent-extra-socket)
ssh -R "/run/user/1000/gnupg/S.gpg-agent:$socket" build.example.org
```

## Usage

```
gpg-agent [option]... --daemon [command [word]...]
gpg-agent [option]... --server
gpg-agent
```

gpg-agent has the private keys of [gpg(1)](gpg.md) in its care. gpg asks it for a signature or for what opens a message, and the agent asks you for the passphrase of the key. It then remembers the passphrase for some minutes, so that you type it once and not for each file.

You need not start it: gpg, [gpgconf(1)](gpgconf.md), and [gpg-connect-agent(1)](gpg-connect-agent.md) do so when none runs for the folder with the keys, and each such folder has an agent of its own. It ends by itself when that folder or its socket is gone. `gpgconf --kill gpg-agent` ends it, and `gpgconf --reload gpg-agent` makes it read its options again and forget all passphrases.

Without `--daemon` and `--server` it only tells whether an agent runs. With `--daemon` it goes to the background. If a *command* follows, that is run, and the agent ends when the command does.

### Who can use the keys

The sockets are in a folder that only you can enter. The agent also asks the system who is at the other end, and answers only you and root.

Private keys are in files, each locked with a passphrase, and the agent unlocks one for the moment in which it is used. It gives a key to gpg to be written out only after the passphrase was typed, and packs it for the way.

A passphrase that it remembers is in memory that the system never writes to its swap space, where the system can promise that. It is in no message, no argument, and no file, and it is overwritten when its time is over. The agent writes no core dump, and does not let another process of yours read its memory, on Linux and Breenix. The time that the computer sleeps counts.

### Questions

[pinentry(1)](pinentry.md) asks for a passphrase, on the terminal that gpg runs on. Set this in the start file of your shell, because gpg cannot always find the terminal itself:

```
export GPG_TTY=$(tty)
```

The question names the key and what it is for. After a wrong passphrase it comes again, three times in all. A new passphrase is asked for twice, and the agent warns of one that is short or has letters alone. If gpg ends before you answer, the question goes away, and the terminal is as it was. The agent puts that back itself where pinentry was killed.

One question is asked at a time. A program whose question has to wait for another one is told so after three seconds, and gpg shows on which terminal that one is. The log has it as well, for ssh too, which shows nothing.

A key can ask for more than its passphrase. With the line `Confirm: yes` in its file, the agent asks you to allow each signature and each message that it opens, also while it remembers the passphrase, and also for a key without one. With `Confirm: restricted`, it does so for programs on other computers alone. The word confirm in *sshcontrol* does the same as yes, for ssh and gpg alike. This sets the line:

```sh
gpg-connect-agent 'KEYATTR KEYGRIP Confirm: yes' /bye
```

Only you take it away, with such a command or in the file. A new passphrase leaves it there. In doubt the agent asks, and the question says why: for each key if *sshcontrol* is there and cannot be read, and for a key whose line in it has something that is not described here.

### Keys for ssh

[ssh(1)](ssh.md) can use the agent in place of [ssh-agent(1)](ssh-agent.md). It finds it by the variable `SSH_AUTH_SOCK`:

```sh
gpg-connect-agent /bye
export SSH_AUTH_SOCK=$(gpgconf --list-dirs agent-ssh-socket)
```

The agent always answers ssh there, also without `--enable-ssh-support`, which only sets the variable.

[ssh-add(1)](ssh-add.md) gives it keys, which it keeps in files, locked with a passphrase that it asks for. So they are there after a restart as well. With `-c`, you have to allow each use of the key, and no later ssh-add takes that back. A key of gpg that may be used for logins works too, once its keygrip is a line in *sshcontrol*. `gpg --export-ssh-key` writes its public part for the other computer.

ssh does not tell the agent which terminal it runs on. This says that it is the present one:

```sh
gpg-connect-agent updatestartuptty /bye
```

### Smart cards

The agent also speaks with cards for OpenPGP, which keep private keys and never give them away. `gpg --card-status` shows the card and takes notice of its keys, and `gpg --edit-card` makes keys in it. A key in a card works for gpg and for ssh as one in a file does, and the question names the card if another one is in the reader.

On Linux and Breenix, the agent finds a reader on USB by itself, if it speaks the protocol of the standard for them (CCID) and your user may write to its device file, or it asks pcscd where that has the reader. On macOS it asks the service of the system, and other programs can use the card at the same time in both of these. The first reader with a card in it counts. On Breenix, root and whoever is logged in at the desktop may use a reader, and nobody else.

The agent asks for the PIN when the card wants it, and says how many tries are left. A wrong PIN goes to the card once, and ends the command, because a card locks after a few of them. What you type for pinentry always goes to the card, and counts. With `--pinentry-mode loopback`, where gpg gives the PIN, the agent does not send the card one that it refused before, also if you typed it at the prompt of gpg. It does so again once the card has more tries left than after that, which means that somebody gave the right PIN, changed it, unblocked it, or reset the card, and it does so after `gpgconf --reload gpg-agent`.

A PIN is for one card: if another one is in the reader by the time you have typed it, that one does not get it. The agent keeps no PIN: the card remembers that it was right until it is taken out or `card-timeout` is over.

The login key of a card is for ssh without a line in *sshcontrol*. If it has one, that counts for it as for any other key.

While you think about a PIN, a second ssh still gets the list of your keys, with those of the card. Those of a card that was taken out by then are not in it. If it wants the card itself, it waits up to two minutes. A card that another program uses is waited for as well, for up to 20 seconds. The agent cannot ask then whether the card is still there, and lists the keys that it had last. SIGHUP does not wait: the card is let go of after the command that has it.

A new key replaces one in a card only if the command names the old one, by its fingerprint, or by its keygrip where the card has no fingerprint. gpg does so with the one that it showed you in its question. In a command for the agent, such as SCD GENKEY, it is `--replaces=FINGERPRINT`. If the card has another key there by then, nothing changes. `--force` alone replaces no key.

## Options

All but the commands can stand in `gpg-agent.conf`, without their hyphens, one on each line.

### What it does

- **`--daemon [command [word]...]`**\
  Listen at the sockets, in the background.

- **`--server`**\
  Answer the commands on standard input, on standard output.

- **`--supervised`**\
  Listen at the sockets that whoever started this made, as `LISTEN_FDS` and `LISTEN_PID` say. `LISTEN_FDNAMES` can call them std, extra, browser, and ssh.

- **`--no-detach`**\
  With `--daemon`, stay in the foreground.

- **`--steal-socket`**\
  Take over from an agent that runs. That one ends when it sees this.

- **`-s`**, **`--sh`**, **`-c`**, **`--csh`**\
  Write the line with `SSH_AUTH_SOCK` for sh, or for csh, and not for the shell that SHELL names.

- **`--homedir folder`**\
  The folder with the keys, in place of `~/.gnupg`.

- **`--options file`**\
  Read options from *file*, and not from `gpg-agent.conf`.

- **`--no-options`**\
  Read none.

- **`--log-file file`**\
  Add what happens to *file*, which only you can read. There are no secrets in it.

- **`-v`**, **`--verbose`**, **`-q`**, **`--quiet`**\
  Write more there, or less.

### How long it remembers

- **`--default-cache-ttl seconds`**\
  Forget a passphrase so long after its last use. 600 is usual, and 0 remembers nothing.

- **`--max-cache-ttl seconds`**\
  Forget it so long after it was typed, however often it is used, and also if it was typed for another key that has the same one. 7200 is usual.

- **`--default-cache-ttl-ssh seconds`**, **`--max-cache-ttl-ssh seconds`**\
  The same for the keys of ssh, with 1800 and 7200.

- **`--ignore-cache-for-signing`**\
  Ask for each signature.

- **`--allow-preset-passphrase`**\
  Take a passphrase that a program gives with `PRESET_PASSPHRASE` before it is needed.

### New passphrases

- **`--min-passphrase-len n`**\
  Warn of one with fewer characters. 8 is usual.

- **`--min-passphrase-nonalpha n`**\
  Warn of one with fewer digits and signs. 1 is usual.

- **`--check-passphrase-pattern file`**\
  Warn of one that *file* has on a line, in small or large letters, or that a pattern there describes. A pattern begins with a slash and can end with one.

- **`--check-sym-passphrase-pattern file`**\
  The same for the passphrase of a message.

- **`--enforce-passphrase-constraints`**\
  Refuse such a passphrase, where otherwise you can take it after a warning.

- **`--s2k-count n`**, **`--s2k-calibration milliseconds`**\
  How much work each guess at the passphrase of a key file is, as a number of bytes or as a time on this computer. A tenth of a second is usual.

### Questions

- **`--pinentry-program file`**\
  Ask with this program, and not with [pinentry(1)](pinentry.md).

- **`--pinentry-timeout seconds`**\
  Give up after this time without an answer.

- **`--keep-tty`**, **`--keep-display`**\
  Ask on the terminal or display on which the agent was started, and not on that of the program that needs the answer.

- **`--no-allow-loopback-pinentry`**\
  Do not let gpg answer in your place, as it does with `--pinentry-mode loopback`.

- **`--no-allow-external-cache`**\
  Tell the program that asks not to give the passphrase to another store.

- **`--no-allow-mark-trusted`**\
  Do not add certificates of authorities to `trustlist.txt`.

- **`--batch`**\
  Ask nothing.

- **`--disable-scdaemon`**\
  Use no smart cards.

### Sockets

- **`--enable-ssh-support`**\
  Write the line that sets `SSH_AUTH_SOCK`, or set it for *command*. The agent answers ssh at its socket without this as well.

- **`--ssh-fingerprint-digest name`**\
  The hash of the fingerprints in questions: sha256, which is usual, sha1, or md5.

- **`--extra-socket name`**\
  The socket to forward to other computers, or none for no such socket. Who comes by it can sign and open with your keys, but cannot see their list, export, change, or delete one, or end the agent. Each question for such a program says that it comes from a remote site and names the key. It shows no text of that program, which cannot ask you for anything else either.

- **`--browser-socket name`**\
  The same for a browser.

- **`--help`**, **`--version`**, **`--dump-options`**\
  Show a summary, the version, or the names of all options.

These are accepted and have no effect here: `--scdaemon-program`, since the agent speaks with cards itself, `--tpm2daemon-program`, for keys in a chip of the computer, `--max-passphrase-days`, `--enable-passphrase-history`, `--grab`, `--debug` and its kind, and those for Emacs, PuTTY, and Windows.

## Signals

SIGHUP reads the options again, and forgets all passphrases and which PINs a card refused. SIGTERM ends the agent once the commands in progress are done, and at once the third time. SIGINT ends it at once.

## Environment

- **`GNUPGHOME`**\
  The folder with the keys.

- **`GPG_TTY`**, **`TERM`**, **`DISPLAY`**\
  Where questions are asked. gpg passes its own on.

- **`SHELL`**\
  Whether the line with `SSH_AUTH_SOCK` is for csh.

## Files

- **`~/.gnupg/gpg-agent.conf`**\
  The options. A number sign begins a comment.

- **`~/.gnupg/scdaemon.conf`**\
  The options for smart cards, in the same form: `reader-port` *name* takes the reader whose name begins so, or the program at this socket that acts as a reader, `card-timeout` *seconds* gives the card free after this time without use, and `deny-admin` refuses all commands that need the Admin PIN. The others are read and change nothing.

- **`~/.gnupg/private-keys-v1.d`**\
  A file for each private key, named by its keygrip. The original reads and writes the same files.

- **`~/.gnupg/sshcontrol`**\
  The keygrips of keys for ssh, with the seconds for which their passphrases stay, and the word confirm for a question before each use, by gpg as well. An exclamation mark in front turns a line off for ssh, and a number sign begins a comment.

- **`~/.gnupg/trustlist.txt`**\
  The fingerprints of authorities that you trust, which gpgsm asks for. The line include-default takes those of `/etc/gnupg/trustlist.txt` as well, which count alone where your file is missing.

- **`/run/user/UID/gnupg`**\
  The sockets S.gpg-agent, S.gpg-agent.extra, S.gpg-agent.browser, and S.gpg-agent.ssh. For another folder of keys they are in a folder below this one, and without `/run/user/UID` they are in the folder of the keys.

## Exit status

0 when all went well, or that of *command*, 1 when the command cannot be run, and 2 after another error, or when no agent runs.

## Limits

This is missing:

- Keys in a chip of the computer.
- Smart cards for other things than OpenPGP. Those for identities (PIV) are for [ssh(1)](ssh.md) and its programs, which read them themselves.
- The keys of a reader with a display and a keypad. The PIN is typed on the computer.
- Readers on FreeBSD that no pcscd has. A socket works on each system.
- New keys of DSA, ElGamal, secp256k1, Ed448, and X448. Such a key that is there is refused by name.
- A button that suggests a passphrase, an age after which one has to be changed, and a list of old ones that may not be used again.

These differ from the original:

- The agent remembers at most 512 passphrases, with at most 1024 bytes each, and one that is older makes room for a new one.
- A log file is for you alone, and only messages with a time are in it.
- `ssh-add -d` and `ssh-add -D` make the agent forget the passphrases of these keys as well.
- Whoever comes by the socket for other computers gets no list of the keys, and no passphrase of a message with `GET_PASSPHRASE`. gpg on that computer asks for one itself.
- The word confirm in *sshcontrol* counts for gpg as well, and a use for which both this and the file of the key want a question has one.
- A key in a card goes only for a new one if the command names it, as described above. The original takes `--force` for that.
- The words of the questions are our own.
- A new passphrase is refused if somebody else changed the key while you typed it.
- If pinentry is killed on a terminal that the agent cannot open, that stays without echo. The command `stty sane` helps there.
- On macOS and FreeBSD, root and a debugger of yours can read the memory of the agent. It writes no core dump there either.

## Related

[gpg(1)](gpg.md), [gpgconf(1)](gpgconf.md), [gpg-connect-agent(1)](gpg-connect-agent.md), [pinentry(1)](pinentry.md), [ssh-agent(1)](ssh-agent.md), [ssh-add(1)](ssh-add.md)

The protocol is that of the manuals "Developing with Assuan" and "Using the GNU Privacy Guard".

[Manual page](../../userland/man/pages/man1/gpg-agent.1) · [All commands](README.md)
