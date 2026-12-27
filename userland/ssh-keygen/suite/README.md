# ssh-keygen cases

The options are those of
[ssh-keygen(1)](https://manpages.debian.org/trixie/openssh-client/ssh-keygen.1.en.html).

OpenSSH 10.0 made the keys of the fixture. They are for these cases alone, and open nothing.

A new key, a new salt, and a private file in OpenSSH's own form differ in each run, so no case can hold
them. The case `comment` records only the public file for this reason. Whether each program reads
what the other one writes is a matter for
[`side_by_side.py`](../../ssh-agent/suite/side_by_side.py) of ssh-agent, which runs by hand in a container.

After most errors ssh-keygen ends with status 255, which bcapture cannot record, so
their goldens come from runs of the reference by hand. `ORACLE` says so in each row. The errors
have the reference's own form, without the name of the command in front of most.

`no-answer` and `comment-lines` hold what is safe, and not what the reference does: it saves a key without
a lock when nobody answers, and prints the second line of a comment, which can be another key.
