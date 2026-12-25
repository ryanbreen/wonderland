<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/inetd.conf.5. Do not edit it by hand. -->

# inetd.conf

Network service definitions.

## Description

Each record uses whitespace between fields. A line beginning with whitespace continues the previous service. A number sign starts a comment.

```
[address:]service type protocol mode identity program argv0 [args ...]
```

Give a service name from `/etc/services` or a decimal port. Addresses may be a comma-separated list. A line containing only an address and a trailing colon sets the default for subsequent services in the file. An omitted address initially binds all local interfaces.

Use stream with tcp or dgram with udp. A protocol suffix of 4 or 6 selects the family where available. Datagram services require wait. Stream services accept wait or nowait. Append a period and a positive integer to the mode to change the launch limit per minute from 40.

The identity is a login name or numeric ID, optionally followed by a colon or period and a group. Supply the program path, its argument zero, and further arguments. The service receives the arguments without shell expansion.

For echo, discard, daytime, chargen, and time on their standard ports, use internal as the program and omit the arguments or give internal again. Raw sockets, sequenced packets, and TCP multiplexing are unsupported.

## Related

[inetd(8)](inetd.md)

[Manual page](../../userland/man/pages/man5/inetd.conf.5) · [All commands](README.md)
