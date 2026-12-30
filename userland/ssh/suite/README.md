# ssh cases

The options are those of [ssh(1)](https://manpages.debian.org/trixie/openssh-client/ssh.1.en.html),
and the keywords those of
[ssh_config(5)](https://manpages.debian.org/trixie/openssh-client/ssh_config.5.en.html).

The `settings` cases compare what `-G` shows with OpenSSH 10.0's. Their files name the
lists of algorithms, because the usual lists of the two programs differ. The other cases
hold errors. ssh ends with status 255 after an error, which bcapture cannot record, so
their goldens come from runs of the reference by hand. `ORACLE` says so in each row.

A case cannot reach a server. `side_by_side.py` runs whole sessions, by hand and in a
container: it makes a server, accounts, and keys for the test, and prints what a user sees.
Its transcripts with Debian's ssh and with ours are to be the same. The scene `passphrases` needs
[bcrypt-pbkdf](https://github.com/ryanbreen/bcrypt-pbkdf) in `/usr/local/bin`, owned by root, and `displays`
needs Debian's xvfb, xauth, and x11-utils. The scene `tunnels` needs /dev/net/tun and iproute2, and the right to make
network devices, so it does nothing in most containers. The unit tests of
`ssh` hold the rules of trust in hosts, the configuration file, and the escape keys.
