cd examples; for t in *.sh; do echo "== $t"; sh ./$t; echo "= $?"; done
