export PATH=/work/.case/bin:$PATH
export BMA_HOME=$PWD PATH=$PWD/bin:$PATH; bma; bma stacks; bma instances; bma instances web; echo i-1 | bma instance-state; bma stack-status net-dev; bma stacks | bma stack-arn; bma regions; bma nosuch
