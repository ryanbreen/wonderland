# gpg-agent cases

The reference is gpg-agent 2.4.7 from Debian 13. The keys are those of [gpg's suite](../../gpg/suite/README.md),
which were made for these cases alone: they are no secrets, and the passphrase of the one that has one is "horse".

An agent says its process number, and its socket has a place that depends on the machine. So most cases start
the agent with a script, in which `gpg-connect-agent` asks it, and only the answers are kept:

    gpg-agent --daemon /bin/sh -c "gpg-connect-agent 'KEYINFO --list' /bye"

breplay takes `gpg-connect-agent`, `ssh-add`, and the shell from the folder of the agent that it tests.

| Cases | What they hold |
| --- | --- |
| `list*`, `test*`, `no-options`, `no-number`, `bogus`, `no-value`, `nobody` | The options, from the command line and from a file, and an agent that is not there |
| `status`, `shell`, `ends` | A command that the agent runs, and its end |
| `version-asked`, `mistakes`, `values`, `trust` | What programs ask an agent about itself, and commands that are wrong |
| `keys`, `public`, `delete` | What the agent says of keys, for gpg and for ssh |
| `sign*`, `opens` | Signatures, and what opens a message, byte for byte where no random number is in them |
| `word`, `new-word`, `other-words`, `preset*`, `no-loopback`, `nobody-asks` | Passphrases: given by the program that asks, remembered, forgotten, changed, and refused |
| `ssh`, `no-ssh` | Keys that `ssh-add` lists |

What changes with time, several programs at once, hostile input, and keys that go from one form to another are in the
unit tests of `src` and in `../../gpg/tests/agent.rs`, which has `gpg` and the agent work together.

`golden/ORACLE` gives the reason for each case that is written by hand.

## The programs of both, side by side

`side_by_side.py` runs `gpg`, `gpg-agent`, `gpg-connect-agent`, and `gpgconf` together, by hand and in a container that has
Debian's as well. It goes through its scenes with Debian's programs, then with ours in the place of one after the other, and then with ours alone. What they
say, and what is in the files afterwards, is to be the same.
