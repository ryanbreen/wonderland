#!/bin/sh
# Build the inputs that the cases of the binutils suites whose names start with other share:
# files for x86-64, 32-bit x86, big-endian AArch64, and 32-bit Arm of both byte orders, and
# files for AArch64 that newer cases needed. The image of
# tools/bcapture/binutils.Dockerfile has the compilers.
set -e
map=-ffile-prefix-map=$PWD=.
so='-shared -fPIC -nostdlib -Wl,--hash-style=both,-z,max-page-size=4096,-z,noseparate-code'
build() {
    name=$1
    shift
    "$@" -g -O1 "$map" -c lines.c -o "$name.o"
    # shellcheck disable=SC2086
    "$@" -g -O1 "$map" $so lines.c -o "$name.so"
}
build x64 x86_64-linux-gnu-gcc
build i386 i686-linux-gnu-gcc
build big gcc -mbig-endian
build arm arm-linux-gnueabihf-gcc
build bigarm arm-linux-gnueabihf-gcc -mbig-endian
x86_64-linux-gnu-as isa64.s -o isa64.o
i686-linux-gnu-as isa32.s -o isa32.o
arm-linux-gnueabihf-as isaarm.s -o isaarm.o
ar rcD other.a i386.o big.o
# shellcheck disable=SC2086
g++ -g -O2 -fno-exceptions "$map" $so inline.cc -o inline.so
objcopy --only-keep-debug inline.so inline.debug
as frame.s -o frame64.o
i686-linux-gnu-as frame.s -o frame32.o
objcopy -O binary -j .text inline.so inline.bin
as -EB data.s -o data64.o
arm-linux-gnueabihf-as -EB --defsym ARM=1 data.s -o data32.o
i686-linux-gnu-as -mx86-used-note=no property.s -o property.o
x86_64-linux-gnu-as wide.s -o wide.o
x86_64-linux-gnu-as kernel.s -o kernel.o
x86_64-linux-gnu-ld --no-warn-rwx-segments -z max-page-size=0x100 -T kernel.ld kernel.o -o kernel.elf
x86_64-linux-gnu-as small.s -o small64.o
x86_64-linux-gnu-as --32 small.s -o small32.o
x86_64-linux-gnu-as --32 -mx86-used-note=no stack.s -o stack.o
gcc -g -O1 "$map" -ffunction-sections -c two.c -o two.o
arm-linux-gnueabihf-gcc -g -O1 "$map" -mthumb -c two.c -o thumb.o
