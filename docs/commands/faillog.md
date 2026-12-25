<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/faillog.8. Do not edit it by hand. -->

# faillog

Inspect or change failed login records.

Compared with **shadow-utils 4.13.1** in all of its [5 test cases](../../userland/faillog/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
faillog [OPTIONS]
```

Records in `/var/log/faillog` are indexed by numeric user ID. With no selection, display users with failures. A range may omit either endpoint. Zero removes a failure limit.

## Options

- **`-a`**, **`--all`**\
  Include empty records and act on unassigned IDs.

- **`-l`**, **`--lock-secs SECONDS`**\
  Set the lock interval.

- **`-m`**, **`--maximum COUNT`**\
  Set the failure limit.

- **`-r`**, **`--reset`**\
  Clear the failure count.

- **`-t`**, **`--time DAYS`**\
  Select recent failures.

- **`-u`**, **`--user LOGIN`**\
  Select a name, ID, or ID range.

- **`-R`**, **`--root DIR`**\
  Select an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so faillog refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man8/faillog.8) · [All commands](README.md)
