export PATH=/work/.case/bin:$PATH
cd proj && ../bin/terraform version; ../bin/tfenv version-file; ../bin/tfenv pin; cat .terraform-version
