# sftp-server cases

The options are those of
[sftp-server(8)](https://manpages.debian.org/trixie/openssh-sftp-server/sftp-server.8.en.html).

Requests and their answers are binary, and unit tests hold them. What each program makes of the other
side's requests is a matter for the script `side_by_side.py` of sftp, which runs by hand in a container.
