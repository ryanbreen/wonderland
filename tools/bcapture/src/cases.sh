# PID 1 of the one container of a run. bcapture writes a line for each case: its directory below /mnt, its limit in
# seconds, and how much to keep of its two output streams. The answer is a line, when the case has left its results
# in that directory. It names the streams that could not be copied, and is empty if all were. The container ends with
# its standard input, which closes when bcapture ends, however it ends.
set -eu
groups=/sys/fs/cgroup

# Docker's own mounts below /proc, /sys, and /dev, as fstab(5) lines. Each case gets them anew.
while read -r _ _ _ root target options rest; do
    case $target in /proc/* | /sys | /sys/* | /dev/*) ;; *) continue ;; esac
    rest=${rest#*- }
    source=${rest#* }
    case $root in
        /) echo "${source%% *} $target ${rest%% *} ${source#* },$options" ;;
        /null) echo "/dev/null $target none bind" ;;
        *) echo "$target $target none bind,ro" ;;
    esac
done < /proc/self/mountinfo > /mnt/fstab

# The root directory is read-only for every case, so change it in a mount namespace of its own.
root() {
    unshare --mount /bin/sh -euc 'mount -n -o remount,bind,rw / && eval "$1"' sh "$1"
}
root 'mkdir -p /work /fixture'

# The filter of system calls needs a setpriv that knows it, which --debian's has not, and a program that is not
# emulated. setarch's cases have none, and so no file here.
FILTER=--seccomp-filter=filter
( cd /mnt && setpriv $FILTER true 2> /dev/null ) || FILTER=
export FILTER

# A control group for each case, which counts its processes.
mount -n -o remount,bind,rw $groups
mkdir $groups/run
echo 0 > $groups/run/cgroup.procs
sed 's/[^ ]*/+&/g' $groups/cgroup.controllers > $groups/cgroup.subtree_control

one() {
    mkdir $groups/case
    echo 16 > $groups/case/pids.max
    # Files that the case has at the root and the image does not.
    made=
    while read -r _ target _; do
        case $target in /work/*) ;; *) [ -e "$target" ] || made="$made $target" ;; esac
    done < fstab
    [ -z "$made" ] || root "for file in $made; do mkdir -p \"\${file%/*}/\"; : > \"\$file\"; done"
    status=0
    timeout -s KILL "$1" unshare --mount --uts --ipc --net --pid --fork /bin/sh -c \
        'echo 0 > /sys/fs/cgroup/case/cgroup.procs && exec unshare --cgroup /bin/sh /mnt/case.sh' || status=$?
    # At its limit, only the unshare above has ended.
    echo 1 > $groups/case/cgroup.kill
    [ -e ready ] || status=125
    echo $status > status
    rmdir $groups/case
    [ -z "$made" ] || root "rm $made; rmdir /encoder 2> /dev/null || :"
}

mkfifo /dev/cases
{
    trap 'kill -9 -1 2> /dev/null' EXIT
    while read -r name limit out err; do
        cd "/mnt/$name"
        # A pipeline hides what fails in it, so its ends name themselves. A case may leave input unread: SIGPIPE.
        failed=$({
            {
                { cat input || [ $? = 141 ] || echo input >&4; } |
                    one "$limit" 2>&3 3>&- 4>&- |
                    { head -c "$out" > out || echo out >&4; } 3>&-
            } 3>&1 | { head -c "$err" > err || echo err >&4; }
        } 4>&1)
        echo $failed
    done
} < /dev/cases &
cat > /dev/cases
