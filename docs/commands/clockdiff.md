<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/clockdiff.8. Do not edit it by hand. -->

# clockdiff

Measure clock offset with ICMP.

Compared with **iputils 20240905**, the version in Debian 13, in 1 of its [2 test cases](../../userland/clockdiff/suite).

> [!NOTE]
> **Limits:** One exchange supplies the estimate. IP timestamp options require kernel and peer support.

## Usage

```
clockdiff [-o | -o1] [-I | -T FORMAT] DESTINATION
```

Send an IPv4 timestamp request and compare the remote receive and transmit times with the local endpoints. Positive values mean the remote clock leads. A raw socket requires permission. A pipe receives epoch seconds and two offsets in milliseconds, using both remote timestamps and then the receive timestamp alone.

## Options

- **`-o`**\
  Request four prespecified IPv4 timestamps on an echo exchange.

- **`-o1`**\
  Use one remote timestamp between two local stamps.

- **`-T`**, **`--time-format FORMAT`**\
  Choose ctime or iso for terminal dates.

- **`-I`**\
  Select iso.

[Manual page](../../userland/man/pages/man8/clockdiff.8) · [All commands](README.md)
