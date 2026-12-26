# USB inventory

The daily and full sets are the options of
[lsusb(8)](https://man7.org/linux/man-pages/man8/lsusb.8.html).

On Linux the devices come from `/sys/bus/usb/devices`, and what only the
device can answer (strings, reports, capabilities, hub ports, and status)
from control requests through its file under `/dev/bus/usb`. Names come from
udev's hardware database, or from a usb.ids list.

Breenix publishes USB device and configuration descriptors under
`/dev/bus/usb`. The text inventory at `/proc/bus/usb/devices` supplies
strings, speed, ports, and interface drivers. It has direct attachments
and no root hub record, so the tree starts with a bus heading. Breenix
ships no names, so device strings take their place, and it has no control
requests.

## Reference

The suite sets `BREENIX_BUS_ROOT=.` to read the fixture under its
scratch directory. The normal root is `/`. The manual cases use the
following observations of usbutils 1:018-2. Image IDs are in
`golden/ORACLE`.

* For `tree` and `detail`, the reference ran `lsusb -t` and `lsusb -tv`
  with an empty hardware database, an empty usb.ids, and read-only USB
  sysfs records. The reference root hub had four ports. The child on
  port three used the keyboard fixture, with interface 0 bound to
  `keyboard`. Keep the child rows byte for byte. Replace the reference
  root hub and its ID with our bus heading.
* Regular files alone did not enumerate through the reference USB library.
  For `bare`, `plain`, and `verbose`, a private image added the binary
  umockdev package to the reference image and kept usbutils 1:018-2.
  Both udev hardware database locations were empty and usb.ids was empty.
  The capture binary was `umockdev-run`, with arguments
  `-d device -- /usr/bin/lsusb` and an additional `-v` for verbose output.
  Supply the fixture bytes as both the USB node and the descriptors
  attribute, with matching bus, address, speed, and device attributes.
  The strings fixture also supplies manufacturer, product, and serial.
  Additional speed probes used 1.5, 480, 5000, 10000, and 20000 Mb/s.
* Stdout preserves the reference's spaces, including empty string fields.
  The reference container also reported unavailable database and device
  ioctls on stderr. Breenix reads its own snapshots and expects empty
  stderr for well-formed devices.
* `decode`, `paths`, `chosen`, and `node` use the `linux` fixture: a root
  hub, a keyboard, a hub with a disk and a serial adapter, a sound
  adapter, and a camera. The reference ran over the same records in
  umockdev, with Debian's own names, and the fixture's usb.ids holds the
  few that these devices need. For `decode` the mock devices had no files
  under `/dev`, which gives the line on stderr for each device. For `node`
  the disk had one, and the reference reported requests that the mock
  cannot answer. The case keeps our line about a device that cannot be
  opened.

The unit tests in `src/tests.rs`, `src/hub.rs`, and `src/hid.rs` hold what
the reference printed when a stand-in answered its control requests. Only a
real bus shows a real device's answers. The root hubs of a Linux virtual
host controller were read that way in both versions: the listings differ
only in `wHubDelay`, which usbutils 018 adds up from the wrong bytes.

usbutils 018 was also run on two malformed configurations. In `broken`, the interface length is 0. Verbose output
retains the device descriptor and warns about configuration 0. In `mixed`,
device 002 has a six-byte endpoint descriptor. The plain listing includes
both 002 and 005 without a warning. Both commands exit successfully.
The invalid option case checks the original byte in the diagnostic.
