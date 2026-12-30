# The image of linux.Dockerfile with the loadable built-ins of bash, for the cases of the bash
# suite whose names start with loadable. Debian's package has most of them compiled, and two only
# as an example, which the compiler reads here. Nobody else does, and only the compiled files get
# to the image.
FROM debian@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c AS loadables
RUN apt-get update && apt-get install -y --no-install-recommends bash-builtins gcc libc6-dev pkgconf
RUN examples=/usr/share/doc/bash/examples/loadables && mkdir /loadables \
    && for name in asort cat; do \
        gcc $(pkg-config --cflags bash) -DHAVE_CONFIG_H -DSHELL -std=gnu17 -w -O2 -fPIC -shared \
            -I$examples -o /loadables/$name $examples/$name.c >/dev/null 2>&1 || exit 1; \
    done \
    && for file in /usr/lib/bash/*; do test ! -f $file || cp $file /loadables/; done \
    && rm -f /loadables/Makefile* /loadables/*.h /loadables/*.c

FROM breenix-bcapture-linux
COPY --from=loadables /loadables /usr/lib/bash
