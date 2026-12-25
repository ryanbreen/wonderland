<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/chcpu.8. Do not edit it by hand. -->

# chcpu

Change the state of CPUs.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [23 test cases](../../userland/chcpu/suite).

## Examples

Take two processors out of use.

```sh
chcpu -d 2-3
```

Put two others into use.

```sh
chcpu --enable 1,4
```

## Usage

```
chcpu {-e | -d | -c | -g} cpu-list
chcpu -p mode
chcpu -r
```

Set CPUs online or offline through the files of `/sys/devices/system/cpu`, and on machines that have the means, configure them, set how they are dispatched, or look for new ones.

A *cpu-list* is numbers and ranges joined by commas, such as 1,3-5. A range may have a step, so 0-6:2 is 0, 2, 4, and 6. A CPU's number is at most 63.

## Options

- **`-e`**, **`--enable cpu-list`**\
  Set these CPUs online. A CPU must be configured first where the machine has that state.

- **`-d`**, **`--disable cpu-list`**\
  Set these CPUs offline.

- **`-c`**, **`--configure cpu-list`**\
  Configure these CPUs, which makes them available to this system.

- **`-g`**, **`--deconfigure cpu-list`**\
  Deconfigure these CPUs, which must be offline.

- **`-p`**, **`--dispatch mode`**\
  Set the dispatching mode to horizontal, which spreads the work over every CPU, or vertical, which gathers it on a few.

- **`-r`**, **`--rescan`**\
  Look for CPUs that were added or removed.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when every CPU is in the state asked for, 64 when some CPU in the list did not change, and 1 for any other failure.

## Notes

Changing a CPU needs root. Breenix keeps its CPUs online: it refuses a change to one with "Operation not supported", and the first CPU has no such file. It has nothing to configure, dispatch, or rescan.

## Related

[lscpu(1)](lscpu.md), [taskset(1)](taskset.md)

[Manual page](../../userland/man/pages/man8/chcpu.8) · [All commands](README.md)
