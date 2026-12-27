# scp cases

The options are those of [scp(1)](https://manpages.debian.org/trixie/openssh-client/scp.1.en.html).

A case cannot reach a server, so the only one copies on this computer, which scp leaves to `cp`.
Copies to and from a server are in the script `side_by_side.py` of
[sftp](../../sftp/suite/README.md), and unit tests of `scp` and of `crates/bu-sftp` hold that no name
leads out of the folder of the target.
