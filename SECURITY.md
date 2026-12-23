# Security

Wonderland is pre-release, so fixes go to `main` only.

Nobody outside the project has audited it. Until someone has:

- Do not install any of it set-user-ID or set-group-ID. That includes `sudo`, `su`,
  `passwd`, `newgrp`, and `mount`. `bu`, which holds every command in one file, refuses
  to run that way. A command built on its own does not check.
- Do not put it in place of your system's own tools.
- Do not rely on its TLS or SSH code (`curl`, `wget`, and `sshd`) to protect secrets.

## Reporting a vulnerability

Please report a vulnerability privately, through GitHub's private vulnerability
reporting: open this repository's **Security** tab and choose **Report a
vulnerability**. Do not open a public issue or pull request for it. Include the
command, the host, the input or invocation that shows the problem, and what you
expected instead.

A fix carries a case in the affected command's suite that shows the safe outcome.
