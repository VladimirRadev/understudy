# Run in the lab's control VM: serves a sparse file as an NVMe over TCP namespace, the pool of the two workers. Not a
# production target: one path, one host, a file.
# usage: target.sh ADDRESS SIZE
set -eu
sudo modprobe nvmet-tcp
sudo mkdir -p /var/lib/lab; [ -f /var/lib/lab/pool.img ] || sudo truncate -s "$2" /var/lib/lab/pool.img
sudo bash -s "$1" <<'R'
set -eu
c=/sys/kernel/config/nvmet; mountpoint -q /sys/kernel/config || mount -t configfs none /sys/kernel/config
s=$c/subsystems/nqn.2026-12.lab:pool; mkdir -p $s; echo 1 > $s/attr_allow_any_host
n=$s/namespaces/1; mkdir -p $n
if [ "$(cat $n/enable)" = 0 ]; then
  echo ce523a37-6d45-4c82-8c87-26be7a23ffe0 > $n/device_nguid
  echo /var/lib/lab/pool.img > $n/device_path; echo 1 > $n/enable
fi
p=$c/ports/1; if [ ! -d $p ]; then
  mkdir -p $p; echo tcp > $p/addr_trtype; echo ipv4 > $p/addr_adrfam; echo $1 > $p/addr_traddr; echo 4420 > $p/addr_trsvcid
  ln -s $s $p/subsystems/
fi
R
ss -ltn | grep 4420
