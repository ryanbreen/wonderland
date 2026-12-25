<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/logsave.8. Do not edit it by hand. -->

# logsave

Copy command output to a timestamped log.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [5 test cases](../../userland/logsave/suite).

## Usage

```
logsave [-asv] LOG COMMAND [ARG ...]
```

Run COMMAND with its arguments, combining standard output and standard error into one stream. Write that stream to standard output and to LOG. Use a single dash as COMMAND to read standard input instead.

The log contains a heading identifying the input, the time at which recording began, the output, and the finishing time. A command that fails adds a line about its status to both.

The command runs whether LOG can be opened or not. If it cannot, the output stays in memory until the command finishes. If LOG still cannot be opened then, a process stays in the background, tries every second, and ends when it has saved the log. That process keeps none of the caller's other open files, such as a lock. A failure to write to an open LOG is reported at the end.

A named pipe as LOG waits in the same way while nobody reads it. The original does not start the command before there is a reader.

When nobody reads the output on the console any more, as in logsave LOG make | head `-1`, the command goes on, and LOG gets all of its output. The original ends there, and the command with it at its next write.

A symbolic link as LOG is not followed, with `-a` or without, because the file that it leads to could lose its contents. The command still runs, and the end reports that nothing was saved. The original follows the link. Links among the folders of LOG are followed.

## Options

- **`-a`**\
  Keep existing log contents and append the new record.

- **`-s`**\
  Hide progress messages in the log. A control-A begins a hidden region and a control-B ends it. The console still receives every byte.

- **`-v`**\
  Include the heading and the closing timestamp on standard output, and say when the log is to be saved later.

## Exit status

Return the command's exit status, zero after copying standard input, or one for a command that a signal ended or that could not be run. The log does not change the status.

[Manual page](../../userland/man/pages/man8/logsave.8) · [All commands](README.md)
