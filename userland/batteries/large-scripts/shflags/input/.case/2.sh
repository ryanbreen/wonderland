cd examples; for f in *.sh; do for s in sh bash; do echo "== $s $f"; $s ./$f --help; $s ./$f --name=Kate -n Bo --force file; echo "= $?"; done; done
