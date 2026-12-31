# The image of linux.Dockerfile with Debian's programs of binutils that read the files of every
# machine, for the cases of the binutils suites whose names start with other, and with the cross
# compilers that built the files of those cases (userland/objdump/suite/sources/other.sh).
FROM breenix-bcapture-linux
RUN apt-get update && apt-get install -y --no-install-recommends binutils-multiarch \
    gcc-x86-64-linux-gnu gcc-i686-linux-gnu gcc-arm-linux-gnueabihf
