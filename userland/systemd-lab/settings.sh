#!/bin/sh
# The files that hostnamectl and localectl change, as in a system that is not a container, and a
# rule of the bus that lets the locale be set, which Debian's own rules refuse.
umount /etc/hostname 2>/dev/null && echo lab > /etc/hostname
cat > /etc/dbus-1/system.d/lab-locale.conf <<'E'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <policy context="mandatory">
    <allow send_destination="org.freedesktop.locale1"/>
  </policy>
</busconfig>
E
systemctl reload dbus
mkdir -p /usr/share/keymaps/i386/include /usr/share/keymaps/i386/sub
for map in us.map.gz de.map include/no.map.gz sub/fr.map.gz x.kmap.gz .hidden.map; do
  : > "/usr/share/keymaps/i386/$map"
done
hostnamectl hostname lab
: > /etc/locale.conf
systemctl stop systemd-localed
localectl set-x11-keymap ''
timedatectl set-timezone Etc/UTC
