<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ntpd.8. Do not edit it by hand. -->

# ntpd

Keep the system clock right with NTP servers, and give the time to others.

Compared with **NTPsec 1.2.3**, the version in Debian 13, in 3 of its [6 test cases](../../userland/ntpd/suite).

> [!NOTE]
> **What's missing:** Reference clocks, such as a GPS receiver, and Network Time Security (NTS). [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Configuration](#configuration) · [Signals](#signals) · [Files](#files-1) · [Exit status](#exit-status) · [Limits](#limits) · [References](#references) · [Related](#related)

## Examples

Show how far the clock is off from a server. Without the right to set it, nothing changes:

```
$ ntpd -gq -c /dev/null 192.0.2.1
```

A file for a host that gives the time to its network:

```
driftfile /var/lib/ntpsec/ntp.drift
leapfile /usr/share/zoneinfo/leap-seconds.list
pool 0.debian.pool.ntp.org iburst
restrict default kod nomodify noquery limited
restrict 127.0.0.1
restrict ::1
```

## Usage

```
ntpd [option]... [server]...
```

ntpd asks time servers with NTP version 4 (RFC 5905), and corrects the clock and its rate from their answers. It also gives the time to other hosts, and tells ntpq how it is doing. Without `-n` or `-q` it goes to the background and writes to the system log.

Of the last eight answers of a server, the one that took the shortest way counts. Servers whose times do not agree with the majority are left out, and the best of the others are combined.

A difference of up to 128 milliseconds is corrected slowly, by letting the clock run a little faster or slower. A bigger one makes the clock jump: at once after the start, and later only when it has lasted for 900 seconds. A difference of more than 1000 seconds ends ntpd, unless `-g` is given and it is the first one.

Setting the clock needs the superuser, or `CAP_SYS_TIME` on Linux. When the system refuses, ntpd says so and goes on without setting it. After a jump, and every 11 minutes, it also writes the time to the battery clock, `/dev/rtc0`, in UTC.

## Options

Each *server* is asked like one of a `server` line with `iburst`. The lines of the file come after the options, and win.

- **`-4`**, **`--ipv4`**\
  Use IPv4 alone.

- **`-6`**, **`--ipv6`**\
  Use IPv6 alone.

- **`-c`**, **`--configfile FILE`**\
  Read FILE instead of `/etc/ntpsec/ntp.conf`, or of `/etc/ntp.conf` when there is no `/etc/ntpsec/ntp.conf`. FILE has to be there.

- **`-d`**, **`--debug-level`**\
  Show more of what happens. It can be repeated.

- **`-D`**, **`--set-debug-level N`**\
  The same as `-d` N times.

- **`-f`**, **`--driftfile FILE`**\
  Keep the rate of the clock in FILE. See `driftfile`.

- **`-g`**, **`--panicgate`**\
  Let the first correction be of more than 1000 seconds.

- **`-G`**\
  Make the first correction a jump, however small it is.

- **`-i`**, **`--jaildir DIR`**\
  Make DIR the root directory once the files are read.

- **`-I`**, **`--interface IFACE`**\
  Listen on this interface, address, or network alone, and on localhost. It can be repeated, and the `interface` lines of the file then have no effect.

- **`-k`**, **`--keyfile FILE`**\
  Read the symmetric keys from FILE.

- **`-l`**, **`--logfile FILE`**\
  Write messages to FILE. SIGHUP opens it again.

- **`-L`**, **`--novirtualips`**\
  Do not listen on interfaces with a colon in their names.

- **`-m`**, **`--mdns`**\
  No effect, as in Debian.

- **`-n`**, **`--nofork`**\
  Stay in the foreground, and write messages to standard output.

- **`-N`**, **`--nice`**\
  Run at the highest priority.

- **`-p`**, **`--pidfile FILE`**\
  Write the process ID to FILE.

- **`-P`**, **`--priority N`**\
  Run at the real-time priority N.

- **`-q`**, **`--quit`**\
  Set the clock once in the foreground, and exit.

- **`-s`**, **`--statsdir DIR`**\
  Write the files of statistics to DIR.

- **`-t`**, **`--trustedkey KEY`**\
  Trust the key with this number. It can be repeated.

- **`-u`**, **`--user USER[:GROUP]`**\
  Run as this user, who keeps the right to set the clock and to listen on port 123. Linux and Breenix have such a right. The log, the file of `-p`, and the statistics are then not written through a symbolic link, because this user could have made it.

- **`-U`**, **`--updateinterval SECONDS`**\
  No effect: ntpd finds new addresses of this host within 5 seconds. The original hears of them from the kernel, whatever this option says.

- **`-w`**, **`--wait-sync SECONDS`**\
  Go to the background, but exit only when ntpd follows a server. A jump is over then. A slow correction is not, and may not have begun: with `-x`, the clock can still be off by up to 600 seconds. With `disable ntp`, nothing corrects it. After SECONDS, exit with an error and leave the daemon running. It cannot be used with `-n` or `-q`.

- **`-x`**, **`--slew`**\
  Correct differences of up to 600 seconds slowly. That takes 2000 seconds for each second.

- **`-z`**, **`--var NAME=VALUE`**\
  Add a variable for ntpq.

- **`-Z`**, **`--dvar NAME=VALUE`**\
  The same, and list it with the others.

- **`-h`**, **`--help`**\
  Show the usage.

- **`-V`**, **`--version`**\
  Show the version.

## Configuration

A line of the file has a word and its values, and `#` starts a comment. After the file, ntpd reads the files whose names end in `.conf` in the folder ntp.d next to it, in the order of their names.

A line with an error in it is reported and skipped. A line about access, interfaces, or keys that cannot be carried out, one that asks for something that is not here, and a file that cannot be read stop the start. Only the usual file may be missing.

- **`includefile FILE`**\
  Read FILE at this point. A relative name starts at the folder of the file that has this line. A folder stands for its files whose names end in `.conf`.

### Servers

- **`server HOST`**\
  Ask this server. A `-4` or `-6` before the name chooses the kind of its address. `peer` means the same.

- **`pool HOST`**\
  Ask the servers that this name stands for, up to `tos maxclock` of all. One that stops answering is replaced.

- **`unpeer HOST`**\
  Do not ask this server any more. HOST can also be a number that ntpq shows. In a file, this line counts after all others, so it also removes a server of a later line. When several servers have this name, as with `server -4` and `server -6`, each `unpeer` line removes the last one that is left. A `-4` or `-6` before the name does not change that. The servers that a pool has given stay when the pool is removed.

Words after the name:

- **`iburst`**\
  Ask six times in the first seconds, so that the clock is right soon.

- **`burst`**\
  Do so each time.

- **`minpoll N`**, **`maxpoll N`**\
  The shortest and the longest time between two requests, as a power of two seconds. They are 6 and 10, for 64 and 1024 seconds.

- **`prefer`**\
  Follow this server when it agrees with the others.

- **`true`**\
  Take this server for right in any case.

- **`noselect`**\
  Ask it and show it in ntpq, but do not use it.

- **`key N`**\
  Take only answers that have the symmetric key N.

- **`bias SECONDS`**, **`port N`**, **`version N`**\
  Add SECONDS to its time, ask another port than 123, or speak an older version of the protocol. `port` is an addition of ours.

When the file and the command line name no server, ntpd uses those that DHCP offered (option 42), which Linux and Breenix list in `/proc/net/pnp`. This is an addition of ours.

### Files

- **`driftfile FILE`**\
  Keep the rate of the clock in FILE, in parts per million. It is read at the start and written every hour, and at the end. `nonvolatile` sets how much it has to change.

- **`leapfile FILE`**\
  Read the leap seconds from FILE, as `/usr/share/zoneinfo/leap-seconds.list`. Without it, most of the servers have to say that there is one.

- **`logfile FILE`**, **`pidfile FILE`**, **`statsdir DIR/`**, **`keys FILE`**\
  As the options `-l`, `-p`, `-s`, and `-k`.

- **`statistics KIND...`**\
  Write loopstats, peerstats, rawstats, sysstats, or protostats to the `statsdir`. clockstats stays empty: it is of reference clocks.

- **`filegen KIND [file NAME] [type TYPE] [link | nolink] [enable | disable]`**\
  When to start a new file: none, pid, day, week, month, year, or age.

- **`logconfig [=|+|-]CLASS...`**\
  Which messages to write, such as =syncall or +clockall.

### Access

- **`restrict HOST [mask MASK] [flag]...`**\
  What a host may do. HOST is an address, a network such as 192.0.2.0/24, a name, `default` for all others, or `source` for the servers that ntpd asks. The most exact line counts. No flags allow all.

  - **`ignore`**\
    Drop all packets.

  - **`noserve`**\
    Do not give it the time.

  - **`noquery`**, **`nomodify`**, **`nomrulist`**\
    Do not answer its ntpq, do not let it change anything, or do not show it the list of hosts.

  - **`limited`**, **`kod`**\
    Drop requests that come too often, and tell the host so. See `limit`.

  - **`notrust`**\
    Do not give it the time, and do not take its time, without a trusted key. Its ntpq needs none.

  - **`version`**\
    Drop packets of another version of the protocol.

  - **`flake`**\
    Drop one packet in ten, for tests.

  - **`ntpport`**\
    The line is only for packets from port 123.

- **`unrestrict HOST [flag]...`**\
  Take flags back, or the whole line.

- **`interface ACTION IFACE`**\
  Listen on, ignore, or drop what comes from IFACE: all, ipv4, ipv6, wildcard, a name, an address, or a network. The last line that fits counts.

- **`limit average N burst N kod N`**\
  What `limited` allows: requests in a second on average, how many at once, and how many packets that say so in a second.

- **`mru NAME VALUE...`**\
  How many hosts the list of hosts holds: maxdepth, maxmem in KiB, mindepth, maxage, and minage. initalloc, initmem, incalloc, and incmem have no effect: the list grows as it needs to.

Without a `restrict` line, all hosts may ask for the time, but not too often, and none may use ntpq.

### Keys

- **`trustedkey N...`**\
  Use these keys. `(1 ... 9)` is a range.

- **`controlkey N`**\
  The key with which ntpq may change the configuration.

A line of the file of keys has a number from 1 to 65535, a type, and the key: up to 20 characters, or more in base 16. The types are MD5, SHA1, SHA224, SHA256, SHA384, SHA512, SHA512-256, and AES or AES-128, AES-192, and AES-256 for AES-CMAC (RFC 8573). MD5 and SHA1 are weak.

### The clock

- **`tos NAME VALUE...`**\
  `minsane` and `minclock` are the fewest servers to set the clock by and to combine. `maxclock` is the most to ask, where a pool line itself does not count. `floor` and `ceiling` are the strata to accept, `maxdist` is the greatest uncertainty in seconds, and `mindist` is the least that is assumed. `orphan` gives the time to others by this host's own clock, as a server of that stratum, when no server has been there for `orphanwait` seconds.

- **`tinker NAME VALUE...`**\
  `step`, `stepback`, and `stepfwd` are the difference from which on the clock jumps, and 0 is never. `stepout` is how long it has to last, `panic` the difference that ends ntpd, with 0 for none, `freq` the rate at the start, and `allan` the poll interval from which on the rate counts more than the time.

- **`enable`**, **`disable`**\
  `ntp` sets the clock, `monitor` keeps the list of hosts, and `stats` writes statistics. `auth` and `kernel` have no effect here: only the servers that you name are followed, and ntpd itself controls the clock.

- **`setvar`**, **`dscp`**, **`rlimit filenum`**, **`reset`**\
  A variable for ntpq, the class of the packets that are sent, the number of open files, and counters to set to 0. `rlimit memlock` and `rlimit stacksize` are ignored with a message.

These words are of older versions and have no effect, as in the original: autokey, bclient, broadcastclient, broadcastdelay, calldelay, crypto, discard, manycastserver, mdnstries, requestkey, ttl, and the restrict flags nopeer and notrap.

## Signals

SIGHUP opens the log and the statistics again and reads the leapfile. SIGINT, SIGQUIT, and SIGTERM end ntpd.

## Files

`/etc/ntpsec/ntp.conf`, `/etc/ntp.conf`, `/etc/ntpsec/ntp.d/*.conf`

## Exit status

0 when a signal ended ntpd, or for `-q`, also when it found no server and when the system refused to set the clock. It says which one it was. 1 for a wrong option or file, and when the clock is off by too much. 110 when `-w` waited in vain, and 60 on macOS and FreeBSD.

## Limits

Reference clocks, such as a GPS receiver, are not supported: refclock, fudge, phone, servers with the address 127.127.x.y, enable calibrate, and these words of a server line: mode, path, ppspath, baud, flag1 to flag4, time1, time2, stratum, refid, holdover, and subtype. The original takes those words for other servers too. Neither is Network Time Security (NTS, RFC 8915): nts, ca, aead, noval, ntsstats, and ntskestats. Without it or a symmetric key, whoever controls the network can give a wrong time.

Also refused: leapsmearinterval, restrict mssntp, usestats, tinker huffpuff, tinker dispersion, tinker tick, and the option `--assert`. Keys have none of OpenSSL's other digests, such as SHA3 and BLAKE2.

The original goes on without protection when it cannot read a restrict or interface line, a file, or the number of a key, or find the host that a restrict line names. ntpd does not start then. The original also believes servers without a key when `restrict source notrust` asks for one, and ntpd does not. A key of over 20 characters that is not base 16 is not used.

The original locks itself into memory, so that it answers in time when memory is short. ntpd does not, and can be swapped out.

ntpq cannot read the variable headway of a server.

The original asks all servers that the name of a pool stands for at first, even when they are more than `maxclock`.

With `-q`, the original waits forever for servers that answer but have no time to give, and says that it set the clock when it could not.

`-u` and `-i` are refused on macOS and FreeBSD, where only the superuser may set the clock. On macOS without the superuser, ntpd listens on all addresses at once, and `interface` lines do not close any. The correction for a leap second comes after it there: macOS has no way to announce one.

The configuration can be up to 64 KiB, and files can be included up to five levels deep.

## References

RFC 5905 (NTP version 4), RFC 9327 (control messages for ntpq), RFC 8573 (keys with AES-CMAC), RFC 7822, and RFC 8633.

## Related

[adjtimex(8)](adjtimex.md), [rdate(8)](rdate.md)

[Manual page](../../userland/man/pages/man8/ntpd.8) · [All commands](README.md)
