for t in shunit2_asserts_test.sh shunit2_macros_test.sh; do echo "== $t"; bash ./$t; echo "= $?"; done
