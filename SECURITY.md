# Security

Wonderland is pre-release, so fixes go to `main` only.

Nobody outside the project has audited it. Until someone has:

- Do not install any of its commands set-user-ID or set-group-ID. That includes `sudo`, `su`,
  `passwd`, `newgrp`, and `mount`. A command does not check for this.
- Do not put them in place of your system's own tools.
- Do not rely on their TLS or SSH code (`curl`, `wget`, `teapot`, `waxseal`, `ssh`, and
  `sshd`) to protect secrets.

## Password hashes

`su`, `sudo`, `login`, `sshd`, `passwd`, and the other commands that check a typed password use our
own code for the hashes of SHA-512, SHA-256, bcrypt, scrypt, MD5, DES, and NT, the last three
of which are weak. For Debian's yescrypt they run
[another program](https://github.com/ryanbreen/yescrypt-hash) at one fixed path,
`/usr/libexec/yescrypt-hash`. They do that only if nobody but root can change the program or a
directory above it. The password and the hash go through pipes. This happens for such a hash, and
after a refused password, so that the time does not tell which accounts exist. If the program
is missing, can be changed, or fails, the password is refused. On Linux our commands write
yescrypt, and SHA-512 where the program is not there. Elsewhere they write SHA-512.
[`passwd(5)`](docs/commands/passwd.5.md) has the details.

## Reporting a vulnerability

Please report a vulnerability privately, through GitHub's private vulnerability
reporting: open this repository's **Security** tab and choose **Report a
vulnerability**. Do not open a public issue or pull request for it. Include the
command, the host, the input or invocation that shows the problem, and what you
expected instead.

A fix carries a case in the affected command's suite that shows the safe outcome.
