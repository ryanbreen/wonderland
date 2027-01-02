for t in shunit2_asserts_test.sh shunit2_failures_test.sh shunit2_macros_test.sh shunit2_shopt_test.sh; do echo "== $t"; dash ./$t; echo "= $?"; done
