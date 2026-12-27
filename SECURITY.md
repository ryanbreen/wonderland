# Security

Wonderland is pre-release, so fixes go to `main` only.

Nobody outside the project has audited it. Until someone has:

- Do not install any of its commands set-user-ID or set-group-ID. That includes `sudo`, `su`,
  `passwd`, `newgrp`, and `mount`. `bu`, which holds every command in one file, refuses
  to run that way. A command built on its own does not check.
- Do not put them in place of your system's own tools.
- Do not rely on their TLS or SSH code (`curl`, `wget`, `teapot`, `waxseal`, `ssh`, and
  `sshd`) to protect secrets.

## Password hashes

`su`, `sudo`, `login`, `sshd`, `passwd`, and the other commands that check a typed password use our
own code for SHA-256 and SHA-512 hashes. On Linux, a build that is not static asks the
system's libcrypt about every other method, such as Debian's yescrypt. It loads that library
by name, from the directories of the system's dynamic linker, and never while
`LD_LIBRARY_PATH` applies. This happens for such a hash, and after a refused password, so
that the time does not tell which accounts exist. A static build, and a build for another
system, refuses such a password. So does every build when the library is not there, or gives
no whole hash. Which old and weak methods are accepted is up to the library. Our commands
write SHA-512 only.

## Reporting a vulnerability

Please report a vulnerability privately, through GitHub's private vulnerability
reporting: open this repository's **Security** tab and choose **Report a
vulnerability**. Do not open a public issue or pull request for it. Include the
command, the host, the input or invocation that shows the problem, and what you
expected instead.

A fix carries a case in the affected command's suite that shows the safe outcome.
