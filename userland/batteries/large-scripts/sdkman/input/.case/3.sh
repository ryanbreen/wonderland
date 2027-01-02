export PATH=/work/.case/bin:$PATH
export SDKMAN_DIR=$HOME/.sdkman; . $SDKMAN_DIR/bin/sdkman-init.sh; sdk env; sdk env init; cat .sdkmanrc; sdk list java; sdk install java 99; sdk uninstall java 17.0.1-tem; sdk flush; sdk offline enable; sdk use java nope; echo "${PATH%%:/box*}"
