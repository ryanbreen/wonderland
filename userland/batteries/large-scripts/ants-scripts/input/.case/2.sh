export PATH=/work/.case/bin:$PATH
export ANTSPATH=/usr/local/bin; touch a.nii b.nii; bash Scripts/antsRegistrationSyN.sh -d 3 -f a.nii -m b.nii -o out -t s -n 2; echo $?; bash Scripts/antsBrainExtraction.sh -d 3 -a a.nii -e b.nii -m b.nii -o o 2>&1 | tail -20
