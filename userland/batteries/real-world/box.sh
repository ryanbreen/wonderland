#!/bin/bash
# PID 1 of the one container that all runs of a comparison share (see README.md). run.py writes
# a line with the arguments of guest.sh for each run, the tar of its work folder to /mnt/in, and
# its filter of system calls to /mnt/filter. The answer is a line with the run's exit status,
# when its results are in /mnt/out. The container ends with its standard input.
#
# With arguments it is PID 1 of one run, in namespaces of its own. It gives the run what a new
# container has, and becomes guest.sh, as a user who holds no capability.
set -euf
cd /mnt
if [ $# -gt 0 ]; then
    umount -l /dev/shm /dev/mqueue /work /home/user /tmp /box /proc
    mount -n -t proc -o nosuid,nodev,noexec,relatime proc /proc
    mount -n -a -T fstab
    # This folder stays the current one without a name, until env leaves it.
    umount -l /mnt
    if [ "$1" = ours ]; then
        # Our programs are all that /usr/bin, /bin, and /usr/sbin hold. The runner keeps Debian's.
        mkdir /box/original
        mount -n --bind /usr/bin /box/original
        PATH=/box/original
        mount -n --bind /programs /usr/bin
        mount -n --bind /programs /usr/sbin
    fi
    exec setpriv --reuid=1000 --regid=1000 --groups=1000 --inh-caps=-all --bounding-set=-all \
        --seccomp-filter=filter env --chdir=/ bash /usr/local/lib/real-world/guest.sh "$@"
fi

# Docker's mounts that a run could change, and those that cover parts of /proc, as fstab(5) lines.
while read -r _ _ _ root target options rest; do
    case $target in /proc/* | /dev/shm | /dev/mqueue | /work | /home/user | /tmp | /box) ;; *) continue ;; esac
    read -r type source super <<< "${rest#*- }"
    case $root in
        /) echo "$source $target $type $super,$options" ;;
        /null) echo "/dev/null $target none bind" ;;
        *) echo "$target $target none bind,ro" ;;
    esac
done < /proc/self/mountinfo > fstab

while IFS=$'\t' read -r side mode seconds run absent names; do
    status=0
    unshare --mount --ipc --pid --fork bash /mnt/box.sh "$side" "$mode" "$seconds" "$run" "$absent" $names \
        < in > out || status=$?
    echo $status
done
