<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ntpd.8. Do not edit it by hand. -->

# ntpd

Synchronize the system clock with NTPv4 servers.

Compared with **NTPsec 1.2.3**, the version in Debian 13, in 3 of its [5 test cases](../../userland/ntpd/suite).

> [!NOTE]
> **What's missing:** Serving time to others, answers to `ntpq`, and authentication. It only sets this system's clock.
>
> **Limits:** This is a client alone: it answers no other host, and ntpq has nothing to ask. It has only the options above. The original's others, such as `-4`, `-6`, `-f`, `-l`, `-p`, `-u`, and `-x`, are refused.

## Usage

```
ntpd [-qgn] [-c file]
```

Query unicast time servers over UDP. Check the source of each reply, its timestamps, its synchronization status, and its distance from the reference clock. When several servers reply, require an overlapping majority of the valid samples and weight the survivors by inverse distance.

The client normally starts a new session and polls every 64 seconds. After the first update, corrections over 128 milliseconds must persist for 900 seconds before the clock changes. Each reply adds the time since the previous one, but at most 256 seconds. Lost replies delay the correction and do not restart the wait. A reply within 128 milliseconds ends it. The first update, and a correction that has waited, step the realtime clock using clock\_settime(2). After the first update, a correction within 128 milliseconds slews the clock instead: it moves gradually through a single-shot adjtimex(2) offset, or adjtime(2) on hosts without one, and never jumps. Both require permission to change system time. A step can move the clock backwards.

After each step, and at most every eleven minutes while slewing, the client waits for the next whole second and writes that time to the battery clock, `/dev/rtc0`, in UTC. A host without that device is skipped; another failure is reported on standard error and the client continues. Use trusted servers on a trusted network. The client accepts the basic 48-byte NTPv4 packet without authentication.

## Options

- **`-c`**, **`--configfile FILE`**\
  Read FILE instead of `/etc/ntpsec/ntp.conf`, or `/etc/ntp.conf` when the first does not exist. A first file that ntpd may not read is an error. Without either, the client stops. The original goes on with no servers.

- **`-g`**, **`--panicgate`**\
  Permit a correction larger than 1000 seconds on the first clock update. Otherwise such a correction causes an error and stops the client.

- **`-n`**, **`--nofork`**\
  Stay in the foreground.

- **`-q`**, **`--quit`**\
  Synchronize once in the foreground. Exit with an error if no suitable source replies in the initial poll.

- **`-h`**, **`--help`**\
  Show the usage.

- **`-V`**, **`--version`**\
  Show the version.

## Configuration

Use one `server` or `pool` directive per line followed by an address or name. Put `-4` or `-6` before it to select the address family. `peer` means the same as `server`, since this client never serves time. A server uses the first resolved address. A pool uses all resolved addresses. Address resolution occurs at startup. The client accepts up to 64 KiB of configuration, 16 of these directives, and 16 distinct server addresses. Pools fill the places that servers leave.

When the configuration names no server, pool, or peer, the client uses the NTP servers that DHCP offered (option 42), which the kernel lists in `/proc/net/pnp` as `ntpserver` *address* lines, with iburst at port 123. Without `-q`, it keeps waiting for an offer and reads the list again each poll; with `-q`, no offer is an error.

Append `iburst` to collect up to six initial samples at two-second intervals from a responsive server and use the closest sample. The optional extension `port` *number* selects a destination port other than 123. A server with `noselect` is not used, and neither is a reference clock address (127.127.x.y).

- **`includefile FILE`**\
  Read FILE at this point, up to five levels deep. A relative name starts at the directory of the including file. If FILE is a directory, read its files whose names end in `.conf`, in the order of their names.

- **`tos minsane NUMBER`**\
  Leave the clock alone in a poll with fewer usable replies than NUMBER.

### Ignored words

A configuration for a full NTP server also starts this client. Each word below has no effect here. The client names its line on standard error and continues.

- **`Options of server`**, **`pool`**, **`and peer`**\
  bias, burst, maxpoll, minpoll, mode, prefer, preempt, true, ttl, version, and xleave. The client always polls every 64 seconds, or less often when a server asks for that.

- **`Directives`**\
  broadcast, broadcastclient, broadcastdelay, calldelay, controlkey, discard, driftfile, dscp, extra, filegen, fudge, interface, keys, leapfile, leapsmearinterval, limit, logconfig, logfile, manycastclient, manycastserver, mdnstries, mru, multicastclient, nic, nonvolatile, phone, pidfile, refclock, requestkey, reset, rlimit, saveconfigdir, setvar, statistics, statsdir, tinker, trap, trustedkey, ttl, and unrestrict. The keys directives only name keys. A server that requires one is refused, as described below.

- **`tos`**\
  beacon, ceiling, cohort, floor, maxclock, maxdist, minclock, mindist, orphan, and orphanwait.

- **`enable and disable`**\
  auth, bclient, calibrate, kernel, mode7, monitor, ntp (with enable), and stats.

- **`restrict`**\
  Rules with epeer, flake, ippeerlimit, kod, limited, lowpriotrap, mask, mssntp, noepeer, nomodify, nomrulist, non-ntpport, nopeer, noquery, notrap, ntpport, and version. They limit requests to a server, and this client answers none.

### Refused words

The client does not start if ignoring a word would give less protection than the file asks for.

- **`Authentication`**\
  The nts and crypto directives, and the options aead, ask, autokey, ca, cert, key, noval, nts, and require.

- **`Choice of time servers`**\
  The restrict flags ignore, noserve, and notrust, which also cover replies.

- **`disable ntp`**\
  It asks to leave the clock alone.

An unknown word is an error too.

## Exit status

0 when `-q` has set the clock. 1 when no usable source replied, when fewer than `minsane` replied, when a correction is too large, when the system refuses to set the clock, or for a wrong option or file. The original's ntpd `-q` exits 0 also when it found no server, and when the system refused to set the clock.

## References

RFC 5905, sections 6, 7, 8, and 11, and appendix A.5.5.

## Related

[adjtimex(8)](adjtimex.md), [rdate(8)](rdate.md)

[Manual page](../../userland/man/pages/man8/ntpd.8) · [All commands](README.md)
