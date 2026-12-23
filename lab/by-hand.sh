#!/bin/bash
# The takeover by hand, with nothing but vx: a Redis that keeps its data in memory alone, one client connection, a point,
# the worker's power cut, and a machine made from the point on the other worker with the same address.
set -euo pipefail
cd "$(dirname "$0")"
[ "$(uname)" = Darwin ] && { public=192.168.64.212 api=192.168.104.210 arch=arm64; } || { public=172.30.0.212 api=172.30.0.210 arch=x86-64; }
vx() { ./on ctl "VIRTAX_API=$api VIRTAX_API_KEY=\$(cat ~/lab/.virtax-state/api-key) vx $*"; }
id() { jq -r .id; }; ms() { echo $(python3 -c "import time;print(int(time.time()*1000))"); }; say() { printf '%s  %s\n' "$(date +%T)" "$*"; }
tag=$(date +%H%M%S)
net=$(vx network create --name hand-$tag --json | id)
boot=$(vx disk from-image docker.io/library/redis:8-alpine --name hand-$tag --architecture $arch --json | id); vx disk wait $boot >/dev/null
m=$(vx machine create $boot --name hand-$tag --memory 256M --net eth0=$net --on worker-0 --json -- redis-server --save "''" --appendonly no --protected-mode no | id)
vx machine wait $m running >/dev/null; address=$(vx machine get $m --json | jq -r '[..|.address?|strings][0]')
port=$(vx port allocate ports tcp --to $m:eth0:6379 --name hand-$tag --json); p=$(id <<<"$port"); at=$(jq -r .port <<<"$port"); [ "$at" != null ] || at=$(vx port get $p --json | jq -r .port)
say "machine $m at $address on worker-0, public $public:$at"; sleep 2
mkfifo /tmp/hand-$tag; python3 burst.py $public $at < /tmp/hand-$tag > /tmp/hand-$tag.out & client=$!; exec 9> /tmp/hand-$tag
echo 100 >&9; until grep -q confirmed /tmp/hand-$tag.out; do kill -0 $client || exit 1; sleep 0.2; done; cat /tmp/hand-$tag.out
t=$(ms); point=$(vx machine capture $m --json | id); vx point wait $point >/dev/null; say "point $point is ready after $(($(ms)-t)) ms"
vx machine exec $m -- sh -c "'echo late > /data/late; sync'"; say "wrote and synced /data/late after the point"
cut=$(ms); ./power cut w0; say "power cut on worker-0"
until vx node list --json | jq -e '.members[]|select(.name=="worker-0" and .health=="dead")' >/dev/null; do sleep 0.3; done; say "the cluster calls worker-0 dead after $(($(ms)-cut)) ms"
vx machine stop $m --force >/dev/null; vx machine remove $m >/dev/null; say "the old machine is removed"
frozen=$(vx point get $point --json | jq -r '.disks[]|select(.name=="boot").disk'); copy=$(vx disk copy $frozen --name hand-$tag-2 --json | id)
n=$(vx machine create $copy --point $point --name hand-$tag --net eth0=$net:$address --on worker-1 --json | id); vx port route $p --to $n:eth0:6379 >/dev/null
vx machine wait $n running >/dev/null; say "machine $n runs on worker-1, $(($(ms)-cut)) ms after the cut"
echo 100 >&9; sleep 6; tail -2 /tmp/hand-$tag.out
vx machine exec $n -- sh -c "'ls /data/late 2>&1; hostname; ps | grep redis-server | head -2'" || true
exec 9>&-; wait $client; echo "client ended with $?"
