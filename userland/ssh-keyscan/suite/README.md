# ssh-keyscan cases

The options are those of
[ssh-keyscan(1)](https://manpages.debian.org/trixie/openssh-client/ssh-keyscan.1.en.html).

A case has no server, so the one here holds what ssh-keyscan says about a wrong option. The script
`side_by_side.py` of [sftp](../../sftp/suite/README.md) runs it against Debian's `sshd` and ours,
next to Debian's `ssh-keyscan`.
