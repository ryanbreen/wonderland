# ssh-agent cases

The options are those of
[ssh-agent(1)](https://manpages.debian.org/trixie/openssh-client/ssh-agent.1.en.html).

The case `keys` starts an agent and uses it with `ssh-add`, which breplay takes from the folder of
the `ssh-agent` that it tests. OpenSSH 10.0 made the keys of the fixture, for this case alone.
The messages have the reference's own form. A unit test holds the limits of keys and the lock.

## The programs of both, side by side

`side_by_side.py` runs `ssh-keygen`, `ssh-agent`, `ssh-add`, `ssh`, and `sshd` together, by
hand and in a container. It goes through its three scenes with Debian's five programs, then with one of
ours in the place of Debian's, for each of them, and then with ours alone. The transcripts are to be the same.

- `keys` makes a key in each form, and lets both `ssh-keygen` programs read it.
- `agents` gives an agent keys, with limits, questions, and a lock.
- `sessions` logs in with those keys, from files and from the agent, at a server whose
  own keys were made there.

It needs [bcrypt-pbkdf](https://github.com/ryanbreen/bcrypt-pbkdf) in `/usr/local/bin`, owned by root.
