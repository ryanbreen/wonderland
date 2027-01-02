export PATH=/work/.case/bin:$PATH
export PATH=$PWD:$PATH; yes '' | ./bpkg.sh init; . lib/term/term.sh; term; ./bpkg-term color red | od -c; ./bpkg-term bold | od -c; ./bpkg-suggest bpkg-term
