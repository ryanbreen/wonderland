. bin/jqmd; DEFINE 'def g: 5;'; FILTER '.x = g'; FILTER '.y = %s' '"z"'; JSON '{"k":[1,2]}'; RUN_JQ -n -c; APPLY '.z=$v' v='hello'; CLEAR_FILTERS; yaml2json <<< 'a: 1' 2>&1 | head -3
