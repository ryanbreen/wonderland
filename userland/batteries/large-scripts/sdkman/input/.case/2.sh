export PATH=/work/.case/bin:$PATH
export SDKMAN_DIR=$HOME/.sdkman; . $SDKMAN_DIR/bin/sdkman-init.sh; sdk current; sdk current java; sdk use java 17.0.1-tem; echo $JAVA_HOME; sdk default java 17.0.1-tem; ls -l $SDKMAN_DIR/candidates/java | cut -c1-10,40-; sdk home java 21.0.2-tem
