export PATH=/work/.case/bin:$PATH
TFENV_DEBUG=2 bin/tfenv use 1.6.0; bin/tfenv uninstall 1.5.7; bin/tfenv use 9.9.9; echo "st $?"
