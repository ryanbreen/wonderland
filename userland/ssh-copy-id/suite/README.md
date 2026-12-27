# ssh-copy-id cases

The options are those of
[ssh-copy-id(1)](https://manpages.debian.org/trixie/openssh-client/ssh-copy-id.1.en.html).

A case has no server, so the one here holds what ssh-copy-id says when the private key is missing.
A unit test runs the command that it gives to the other computer. The script `side_by_side.py` of
[sftp](../../sftp/suite/README.md) runs ssh-copy-id with Debian's `ssh`, `sftp`, and `sshd`, and
with ours, next to Debian's `ssh-copy-id`. That one is a script, and whoever wrote ours never looked at it:
what ours does comes from the manual page, and from runs with programs in the place of `ssh` and `sftp`
that wrote down their options. A checker of the finished program saw many steps of the script later:
[CLEAN-ROOM.md](../../../CLEAN-ROOM.md#where-the-rule-was-broken) has the case.
