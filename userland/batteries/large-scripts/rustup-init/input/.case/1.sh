export PATH=/work/.case/bin:$PATH
sh rustup-init.sh --help; echo $?; sh rustup-init.sh -y --default-toolchain stable < /dev/null; echo $?; sh rustup-init.sh --quiet -yq; echo $?; sh rustup-init.sh < /dev/null; echo $?; RUSTUP_CPUTYPE=x RUSTUP_UPDATE_ROOT=https://x.example dash rustup-init.sh -y; bash rustup-init.sh -v -y; echo $?; PATH=/nosuch /bin/sh rustup-init.sh; echo $?
