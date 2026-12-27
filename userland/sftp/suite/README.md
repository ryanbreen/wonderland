# sftp cases

The options are those of [sftp(1)](https://manpages.debian.org/trixie/openssh-client/sftp.1.en.html).

The one case ends with status 255, which bcapture cannot record, so its golden comes from a run of
the reference by hand. `ORACLE` says so.

A case cannot reach a server. `side_by_side.py` runs `sftp`, `scp`, and `sftp-server` with whole
sessions, by hand and in a container: it makes an account, keys, and a server for the test, and
compares what the programs say and which files are there at the end, with Debian's programs, with one of ours among
them, and with ours alone. These differences are known:

- Debian's sftp writes its errors before the command that they belong to, when both go to a pipe.
- Debian's scp gives a new folder of a server the rights 0744, when it makes it for several files,
  and the times of the source without `-p`, when it copies from one server to another.
- Debian's scp says nothing about a file that is missing when it copies from one server to another with `-O`.
- Debian's scp refuses a folder whose path ends in `/.` with `-O`, and ours copies what is in it.
- The transcripts name the path of the server that `-D` starts.

`tests/sftp_scp_test.py`, which `scripts/check.py` runs, copies with `sftp-server` through `-D`, and
with a server that misbehaves: files onto themselves, writes that fail, folders that cannot be read,
the rights of folders, and the interrupt key.
