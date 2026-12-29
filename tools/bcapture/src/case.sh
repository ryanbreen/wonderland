# PID 1 of a case, in its own namespaces and control group. It makes what a new container has, and becomes the case's
# command, which holds none of the capabilities that this took. The directory is the case's own, below /mnt.
set -eu
trap 'exit 125' EXIT
# bcapture wrote the values: ids, caps, home, host, bits, loop, and the words of the command.
. ./case

umount -l /sys /proc
mount -n -t proc -o nosuid,nodev,noexec,relatime proc /proc
# The devices, made in the empty /work.
mount -n -t tmpfs -o nosuid,strictatime,size=65536k,mode=755 tmpfs /work
cp -ax /dev/null /dev/zero /dev/full /dev/random /dev/urandom /dev/tty /dev/core /dev/fd /dev/ptmx /dev/std* \
    /dev/pts /dev/shm /dev/mqueue /work
umount -l /dev
mount -n --move /work /dev
[ -z "$loop" ] || mknod -m 660 /dev/$loop b 7 0
if [ -n "$host" ]; then
    echo "$host" > /proc/sys/kernel/hostname
    echo "$host" > hostname
    mount -n -o bind,ro "$PWD/hostname" /etc/hostname
fi
# Docker lets every user of a container do these two.
echo 0 > /proc/sys/net/ipv4/ip_unprivileged_port_start
echo 0 2147483647 > /proc/sys/net/ipv4/ping_group_range
# Docker brings the loopback interface up. This needs no program that an image may lack.
mount -n -t sysfs sysfs /sys
echo 0x9 > /sys/class/net/lo/flags
umount /sys
read -r name < /proc/sys/kernel/hostname
exec 3> /proc/sys/kernel/ns_last_pid  # The mounts below make /proc/sys read-only.
mount -n -a -T /mnt/fstab
mount -n -a -T fstab
# This directory stays the current one without a name, until env leaves it.
umount -l /mnt
[ ! -s late ] || mount -n -a -T late
: > ready
# The commands above took process IDs. Count on from where a new container usually does: runc takes a few.
echo 6 >&3
exec 3>&-
# Loading the filter sets no-new-privileges too.
[ -n "$bits" ] || FILTER=
exec setsid setpriv $ids --inh-caps=-all --bounding-set="$caps" $bits $FILTER \
    env -i --chdir=/work HOME="$home" HOSTNAME="$name" \
    PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin "$@"
