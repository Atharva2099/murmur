# Memory (physical footprint) and processor time of the reader at each stage of one run.
#   zsh docs/performance/stages.sh BINARY LABEL BOOK.pdf
# Stages are found from the app's own log. The window is out of sight and the sound is off.
zmodload zsh/datetime
B=$1; L=$2; D=$(mktemp -d)
MURMUR_READER_UNLOAD=4 MURMUR_READER_DATA=$D/data $B play $3 --size 900x800 --resume --seconds 34 --do '8:s,15:s,28:h' $D/a.png > $D/log 2>&1 &
P=$!
at(){ printf '%-34s %8s MB  cpu %s\n' "$L $1" "$(footprint -p $P 2>/dev/null | grep -m1 -o 'Footprint: [0-9.]*' | cut -d' ' -f2)" "$(ps -o time= -p $P)"; }
line(){ for i in {1..400}; do grep -q "$1" $D/log && return; sleep 0.1; done; }
line ' do s'; at 'open, before play'
sleep 5; at speaking
line paused; sleep 1; at paused
sleep 11; at 'voice unloaded'
line ' home'; sleep 4; at home
footprint -p $P 2>/dev/null | grep -i 'phys_footprint_peak'
wait $P; echo "exit $? $D/log"
