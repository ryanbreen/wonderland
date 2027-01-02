#!/usr/bin/env python3
"""Make programs or sessions at random, run them with Debian's commands and with ours, and show what differs.

    run.py KIND SEED COUNT [--show N] [--jobs N] [--out FILE] [--self]
    run.py KIND SEED --only NUMBER [--short] [-v]     # one of them
    run.py KIND --try FILE [--folder SEED] [-v]       # one of your own

KIND is programs or one of pipe, script, awk, sed, and jq, or for sessions accounts, sudo, files, packs, etc, rotate,
net, proc, cron, and disks. README.md in this folder says what each needs.
"""
import sys

sys.dont_write_bytecode = True
import common  # noqa: E402

PROGRAMS = ("programs", "pipe", "script", "awk", "sed", "jq")
SESSIONS = ("accounts", "sudo", "files", "packs", "etc", "rotate", "net", "proc", "cron", "disks")

if __name__ == "__main__":
    args = common.Arguments(sys.argv[1:])
    if len(args.all) < 3 or args.all[0] not in PROGRAMS + SESSIONS:
        sys.exit(__doc__)
    if args.all[0] in PROGRAMS:
        import programs as generator
    else:
        import sessions as generator
    generator.main(args)
