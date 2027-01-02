cd examples; for t in *.sh; do echo "== $t"; dash ./$t; echo "= $?"; done
