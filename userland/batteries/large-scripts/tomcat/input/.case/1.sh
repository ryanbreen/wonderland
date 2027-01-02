bin/catalina.sh; echo $?; export JAVA_HOME=$PWD/jdk; bin/catalina.sh; echo $?; bin/catalina.sh configtest; bin/catalina.sh debug; bin/catalina.sh version; bash bin/catalina.sh stop 1 -force; echo $?
