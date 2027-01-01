<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ntpd.8. Do not edit it by hand. -->

# ntpd

Keep the system clock right with NTP servers, and give the time to others.

Compared with **NTPsec 1.2.3**, the version in Debian 13, in 3 of its [6 test cases](../../userland/ntpd/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Configuration](#configuration) · [Signals](#signals) · [Files](#files-1) · [Exit status](#exit-status) · [Limits](#limits) · [References](#references) · [Related](#related)

## Examples

Show how far the clock is off from a server. Without the right to set it, nothing changes:

```
$ ntpd -gq -c /dev/null 192.0.2.1
```

Ask a server with NTS, and read a GPS receiver on USB:

```
server time.example.com nts iburst
refclock nmea unit 0 path /dev/ttyACM0 baud 9600 time2 0.15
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
  Make DIR the root directory once the files are read. The `driftfile` and the statistics are inside it.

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
  Run as this user, who keeps the right to set the clock and to listen on port 123. Linux and Breenix have such a right. The log and the file of `-p` are opened before that, and so they are not reached through a symbolic link that this user made, in their own place or in that of a folder above them. Those that ntpd makes belong to this user. The statistics and the `driftfile` are opened as this user.

- **`-U`**, **`--updateinterval SECONDS`**\
  No effect: ntpd finds new addresses of this host within 5 seconds.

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
  Do not ask this server any more. HOST can also be a number that ntpq shows. In a file, this line counts after all others, so it also removes a server of a later line. When several servers have this name, as with `server -4` and `server -6`, each `unpeer` line removes the last one that is left. A `-4` or `-6` before the name does not change that. An address that a `pool` line has removes that pool first. The servers that a pool has given stay when the pool is removed.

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

- **`nts`**\
  Get keys from HOST with Network Time Security (NTS, RFC 8915) and take only answers that have them. HOST is then the server that gives the keys, and HOST:PORT names another port than 4460. The server for the time can be another one, which HOST names. Its certificate has to be good for HOST. For a pool, HOST is asked for one server after the other. When another line has the same address without `nts`, this one gets it, and the other one looks for another address. An answer without these keys changes nothing. Only the one that says that the server has lost them leads to new keys, when the next question has no good answer either. A server that says, with its keys, that it serves nobody here is asked again at the usual interval. After eight intervals without an answer that is of use, whatever the cause is, ntpd asks HOST for new keys and another address.

- **`ca FILE`**, **`aead NAME`**, **`noval`**\
  Words for `nts`: check the certificate with those in FILE instead of the ones of this system, ask for the cipher `AES_SIV_CMAC_256`, `AES_SIV_CMAC_384`, or `AES_SIV_CMAC_512`, or take any certificate, which is for tests alone.

When the file and the command line name no server, ntpd uses those that DHCP offered (option 42), which Linux and Breenix list in `/proc/net/pnp`. It does not when any line of the file was skipped or had no effect at all, and the log names that line. This is an addition of ours.

### Network Time Security

A line that starts with `nts` has one or more of these words. What is wrong with it stops the start.

- **`enable`**, **`disable`**\
  Give keys to others on port 4460, and answer those who have them. It needs `cert` and `key`. The `restrict` lines are about port 123, so a firewall has to close this one to whom it should not serve.

- **`cert FILE`**, **`key FILE`**\
  The certificate chain and its private key in the format PEM. They are `/etc/ntpsec/cert-chain.pem` and `/etc/ntpsec/key.pem` without these words. SIGHUP and each hour read them again.

- **`cookie FILE`**\
  Where the keys of the cookies are kept, which is `/var/lib/ntpsec/nts-keys`. A new one is made each day.

- **`ca FILE`**, **`aead NAME`**\
  As the words of a server line, for all servers without words of their own. ntpq can change these two while ntpd runs.

- **`tlsciphersuites LIST`**, **`tlsecdhcurves LIST`**\
  The ciphers and the groups to offer and to take, with colons between them.

- **`mintls VERSION`**, **`maxtls VERSION`**\
  Only TLS1.3 is there, as RFC 8915 asks for.

When a server does not give keys, or none of its answers is of use, ntpd asks again after 10 seconds, and then after longer and longer times, up to five days, or up to an hour while no other source answers. It asks at once when the last source is lost, and when the network is back. When the name of the server has several addresses, up to four that have a route are tried each time, from another one on. When another line with `nts` has the address that came with the keys, both lines stay, and this one asks again every 1024 seconds. The commands nts and ntsinfo of ntpq show how it goes.

Certificates have dates, and a host without a battery for its clock can start in 1970. When a certificate is not valid yet by the clock, ntpd tries the later one of two other times: when ntpd was built, and when it last wrote the `driftfile`. So it can get keys and set the clock. Neither of them ends a certificate. When the clock is ahead, or the certificate began after both times, the clock has to be set with [date(1)](date.md), and the log says so. On macOS, the other times are for servers with `ca` alone, because the system itself checks the other ones.

### Reference clocks

- **`refclock DRIVER [unit N] [word]...`**\
  Read the time from a clock that is connected to this host. DRIVER is one of the list below, and N, from 0 to 255, tells several clocks of one kind apart. ntpq shows it as DRIVER(N). The older form is `server` `127.127.TYPE.N` with the number of the driver. `prefer, noselect, true, bias, minpoll,` and `maxpoll` are as for a server, and both intervals are 6 without them.

- **`fudge 127.127.TYPE.N [word]...`**\
  More words for this clock: flag1 to flag4, time1, time2, stratum, and refid.

- **`unpeer refclock DRIVER [unit N]`**\
  Do not read it any more.

Words after the driver:

- **`path FILE`**, **`ppspath FILE`**, **`baud N`**\
  The device of the clock, the one that notes its pulses, and the speed of the port, where they are not those of the list.

- **`subtype N`**, **`mode N`**\
  The receiver, or what the driver says a number stands for.

- **`time1 SECONDS`**, **`time2 SECONDS`**\
  What to add to its time. `g` after the number adds 1024 weeks, and `G` 8192 weeks, for a GPS receiver whose weeks began again. ntpd itself does so when a receiver names a date before December 2026.

- **`stratum N`**, **`refid TEXT`**\
  How good it is, from 0 to 15, and the one to four characters by which others know it.

- **`flag1`**, **`flag2`**, **`flag3`**, **`flag4 0 | 1`**\
  Switches of the driver.

The drivers, their numbers, and their devices, where U is the unit:

- **`local (1)`**\
  The clock of this host itself, at stratum 5. It counts only when nothing else is there, so that a network without another source stays together.

- **`spectracom (4)`**, **`/dev/spectracomU`**\
  Spectracom's receivers with the formats 0 and 2, at 9600 baud. With flag1, pulses of `/dev/ppsU` count.

- **`generic (8)`**, **`/dev/refclock-U`**\
  Receivers of DCF77, MSF, and GPS, by their subtype: 0 to 2 and 22 are Meinberg's for DCF77, with 22 for one that is right from its start, 3 is the ELV DCF7000, 4 the WS/DCF, 5, 6, 8, 14, 16, and 19 to 21 are receivers that give the bare pulses of DCF77, with 14 and 20 powered by DTR and 16 and 21 by RTS, 7, 18, and 23 are Meinberg's for GPS, 9 and 10 are Trimble's with TAIP and TSIP, 12 is the HOPF 6021, 13 the Computime, and 15 the WHARTON 400A. time1 has the usual delay of each. 128 more takes pulses from `/dev/refclockpps-U`. One that loses its signal is used for 30 minutes more, or for time2 seconds with flag1.

- **`arbiter (11)`**, **`/dev/gpsU`**\
  The Arbiter 1088A and 1088B, at 9600 baud. With flag4, clockstats can have the place too.

- **`nmea (20)`**, **`/dev/gpsU`**\
  GPS receivers that write NMEA 0183: the sentences RMC, GGA, GLL, ZDA, PGRMF, and ZDG. The mode is a sum: 1 for RMC, 2 for GGA, 4 for GLL, 8 for ZDA and ZDG, 256 for PGRMF, 16 to 80 for 9600, 19200, 38400, 57600, and 115200 baud instead of 4800, and 65536 for counters in clockstats. With flag1, pulses of `/dev/gpsppsU` count, and flag2 takes their falling edge. time1 is for the pulses, and time2 for the sentences. flag4 hides the place. A sentence without its checksum, or with another one, does not count.

- **`pps (22)`**, **`/dev/ppsU`**\
  Pulses that begin each second. They do not say which one, so they count when a server with the word `prefer` is followed and off by less than 0.4 seconds, or when the pps line has that word itself. flag2 takes the falling edge.

- **`hpgps (26)`**, **`/dev/hpgpsU`**\
  The HP 58503A at 9600 baud, and with subtype 1 the Z3801A at 19200 baud.

- **`shm (28)`**\
  What another program, such as gpsd, writes to the shared memory with the key 0x4e545030 + U. Only the superuser can write to those of the units 0 and 1, and all users to the others and to one of mode 1. With flag1, a difference of more than time2 seconds, or 4 hours, is not believed. flag4 writes counters to clockstats.

- **`trimble (29)`**, **`/dev/trimbleU`**\
  Trimble's receivers with TSIP, by their subtype: 0 Palisade, 1 Praecis, 2 Thunderbolt, 3 Acutime, 5 Resolution SMT, 6 ACE III, and 7 Copernicus II. The first two and the Acutime are asked with a pulse of RTS, or of the data line with flag3. time2 is for how many seconds a Thunderbolt without satellites is used.

- **`jjy (40)`**, **`/dev/jjyU`**\
  Receivers of the Japanese JJY, by their subtype: 1 Tristate TS-JJY01, 2 C-DEX JST2000, 3 Echo Keisokuki LT-2000, 4 Citizen JJY-200, 5 Tristate TS-GPSclock-01, and 6 Seiko TDC-300. With flag1, 1 and 5 write their state to clockstats.

- **`zyfer (42)`**, **`/dev/zyferU`**\
  The Zyfer GPStarplus at 9600 baud.

A device that is not there, or that is pulled out, is tried again every 5 seconds, and the log says once why it cannot be opened. With `-u`, this is done by that user, who needs the right to read and write the device, and with `-i`, the device has to be in the new root directory too. The command clockvar of ntpq shows what a clock said last.

### Files

- **`driftfile FILE`**\
  Keep the rate of the clock in FILE, in parts per million. It is read at the start and written every hour, and at the end. `nonvolatile` sets how much it has to change. While the clock is right, the file is written once a day also without a change, because its date tells ntpd at the next start how late it is at least.

- **`leapfile FILE`**\
  Read the leap seconds from FILE, as `/usr/share/zoneinfo/leap-seconds.list`. Without it, most of the servers have to say that there is one.

- **`logfile FILE`**, **`pidfile FILE`**, **`statsdir DIR/`**, **`keys FILE`**\
  As the options `-l`, `-p`, `-s`, and `-k`.

- **`statistics KIND...`**\
  Write loopstats, peerstats, rawstats, sysstats, protostats, clockstats, ntsstats, or ntskestats to the `statsdir`. clockstats has what reference clocks said, and ntsstats and ntskestats have the hourly counts of packets and of talks about keys with NTS.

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
  `ntp` sets the clock, `monitor` keeps the list of hosts, and `stats` writes statistics. `calibrate` slowly moves time1 of the reference clocks until they agree with the server that is followed. `auth` and `kernel` have no effect here: only the servers that you name are followed, and ntpd itself controls the clock.

- **`setvar`**, **`dscp`**, **`rlimit filenum`**, **`reset`**\
  A variable for ntpq, the class of the packets that are sent, the number of open files, and counters to set to 0. `rlimit memlock` and `rlimit stacksize` are ignored with a message.

These words are of older versions and have no effect, as in the original: autokey, bclient, broadcastclient, broadcastdelay, calldelay, crypto, discard, manycastserver, mdnstries, requestkey, ttl, and the restrict flags nopeer and notrap.

## Signals

SIGHUP opens the log and the statistics again and reads the leapfile and the certificate of `nts cert`. SIGINT, SIGQUIT, and SIGTERM end ntpd.

## Files

`/etc/ntpsec/ntp.conf`, `/etc/ntp.conf`, `/etc/ntpsec/ntp.d/*.conf`

## Exit status

0 when a signal ended ntpd, or for `-q`, also when it found no server and when the system refused to set the clock. It says which one it was. 1 for a wrong option or file, and when the clock is off by too much. 110 when `-w` waited in vain, and 60 on macOS and FreeBSD.

## Limits

Without NTS or a symmetric key, whoever controls the network can give a wrong time.

Clocks that are called by telephone are not supported: phone, and the subtypes from 100 on of the driver jjy. Neither are the Radiocode RCC 8000, the VARITEXT, and the SEL 240x, which are the subtypes 11, 17, and 24 of the driver generic. The words of a refclock line, such as path and flag1, are refused for other servers. Pulses do not go to the kernel, so flag3 of pps and nmea has no effect. Linux notes them with the driver `pps_ldisc` or pps-gpio, and macOS and Breenix have no such devices.

Also refused: leapsmearinterval, restrict mssntp, usestats, tinker huffpuff, tinker dispersion, tinker tick, and the option `--assert`. Keys have none of OpenSSL's other digests, such as SHA3 and BLAKE2.

ntpd does not start when it cannot read a restrict or interface line, a file, or the number of a key, or find the host that a restrict line names. With `restrict source notrust`, it believes no server without a key. A key of over 20 characters that is not base 16 is not used.

ntpd does not lock itself into memory, so it can be swapped out.

ntpq cannot read the variable headway of a server.

Of the servers that the name of a pool stands for, no more than `maxclock` are asked, also at first. With `-q`, ntpd ends when the servers that answer have no time to give.

`-u` and `-i` are refused on macOS and FreeBSD, where only the superuser may set the clock. On macOS without the superuser, ntpd listens on all addresses at once, and `interface` lines do not close any. The correction for a leap second comes after it there: macOS has no way to announce one.

The configuration can be up to 64 KiB, and files can be included up to five levels deep.

## References

RFC 5905 (NTP version 4), RFC 9327 (control messages for ntpq), RFC 8573 (keys with AES-CMAC), RFC 7822, RFC 8633, RFC 8915 (NTS), RFC 2783 (pulses), and NMEA 0183.

## Related

[adjtimex(8)](adjtimex.md), [rdate(8)](rdate.md)

[Manual page](../../userland/man/pages/man8/ntpd.8) · [All commands](README.md)
