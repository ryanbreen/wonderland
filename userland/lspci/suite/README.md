# PCI inventory

The reference is [lspci(8)](https://man7.org/linux/man-pages/man8/lspci.8.html)
from pciutils.

## Made-up machines

`fixtures/dumps.json` holds dumps in the form that `-F` reads, and a short list
of names in the form of pci.ids. No machine or published list has these
functions, vendors, or devices. Nothing in them comes from the pci.ids project.

* `dump` has bridges two deep, and `domains` adds two more PCI domains.
* `odd` has three root buses, every kind of PCI Express port, closed windows, a
  CardBus bridge, a header of an unknown type, and cut-off capability lists.
* `rare` has every other capability number, the extended capabilities, a
  capability list that loops, and one that breaks.
* `more` has the HyperTransport capabilities, and a bridge with a gap in the
  buses behind it.
* `express` has a root port and a card with every PCI Express capability that
  `-vv` decodes.
* `bad` is not a dump.

Cases that use `-F` are captured as they stand. With `-k` or `-v`, the reference
also reports on stderr that the container has no kernel modules. Those cases are
marked `manual`, with that line taken out of their stderr.

## The kernel's files

Two fixtures stand for the kernel's own files, and the suite sets
`BREENIX_BUS_ROOT=.` to read them instead of the files below `/`.

`functions` is Breenix: `/proc/bus/pci`, and `/proc/breenix/pci-drivers`, which
names bound drivers only. It has no names. `plain`, `numbers`, `driver`, and
`verbose` were captured with an empty file mounted at
`/usr/share/misc/pci.ids`, and a PCI sysfs tree made from the same two
functions: their class, vendor, device, subsystem IDs, and IRQ from the headers,
a NUMA node of -1, a driver link to `virtio-net` for the first function, and
single-address resource ranges at c000, fed000, and 100001000 hex.

`linux` has the made-up functions as Linux shows them, with resource sizes,
NUMA nodes, IOMMU groups, a slot number, and a label. Its expected output came
from the reference with `-A linux-sysfs -O sysfs.path=DIR`, where DIR is the
fixture's `sys/bus/pci` with each function's bytes as `config`, and with `-i`
naming the fixture's list. The libkmod line is left out here too. The last
function has product data, and two modules can drive it. The reference reads the
modules of the running kernel, so the cases ran where that kernel had an index
with the same aliases as the fixture's `modules.alias`, and no hwdb, which would
name the vendor of the board.

## Older parts, and other ways to read

`fixtures/ways.json` has dumps whose registers were drawn at random, for parts that
are rare today: `older` has AGP, PCI-X, HyperTransport, Enhanced Allocation, and virtio
capabilities, and `newer` has extended capabilities such as root complex links, resizable
regions, and lane margins. `map` has buses that overlap and cross. The other files are a
list packed with gzip, a table of modules, the names that an earlier run kept, and two
functions as the kernel's files show them, which `-A` and `-p` read.

The expected output of the dumps came from the reference, with `-O hwdb.disable=1`
where the hardware database of the image would add a name. No case asks a name server:
a unit test has one of its own.

The invalid option case checks the original byte in the diagnostic. The final
blank line in verbose output belongs to the capture.
