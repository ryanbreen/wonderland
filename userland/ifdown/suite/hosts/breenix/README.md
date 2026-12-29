# ifdown on Breenix

The shared goldens come from a Debian without a DHCP client, where ifdown says so. Breenix's
kernel is the DHCP client there, and interfaces(5) tells which commands ask it. These are the same
goldens with those commands in place of Debian's messages.
