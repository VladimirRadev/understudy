#!/bin/bash
# Makes a virtax cluster of three VMs on one Linux host with nested KVM: ctl (control node, ingress node, storage target)
# and the workers w0 and w1. Needs root through sudo, 7 GB of memory and 15 GB of disk. State goes to $LAB (./state).
set -euo pipefail
cd "$(dirname "$0")"; LAB=${LAB:-$PWD/state}; mkdir -p "$LAB"
net=172.30.0; u=https://cloud-images.ubuntu.com/releases/26.04/release
case $(uname -m) in x86_64) arch=amd64 ;; *) echo "up.sh makes its VMs on x86-64 hosts only" >&2; exit 1 ;; esac

type qemu-system-x86_64 qemu-img cloud-localds jq >/dev/null 2>&1 || {
    sudo apt-get update -q >/dev/null
    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends qemu-system-x86 qemu-utils cloud-image-utils jq tcpdump >/dev/null; }
sudo chmod 666 /dev/kvm
[ -f "$LAB/base.img" ] || curl -fsSLo "$LAB/base.img" $u/ubuntu-26.04-server-cloudimg-$arch.img
curl -fsSL $u/SHA256SUMS | sed -n "s| .*server-cloudimg-$arch.img\$|  $LAB/base.img|p" | sha256sum -c --quiet
[ -f "$LAB/key" ] || ssh-keygen -q -t ed25519 -N '' -f "$LAB/key"

sudo ip link add lab0 type bridge 2>/dev/null || true
sudo ip addr replace $net.1/24 dev lab0; sudo ip link set lab0 up
sudo sysctl -qw net.ipv4.ip_forward=1
sudo iptables -C FORWARD -i lab0 -j ACCEPT 2>/dev/null || {
    sudo iptables -I FORWARD -i lab0 -j ACCEPT; sudo iptables -I FORWARD -o lab0 -j ACCEPT
    sudo iptables -t nat -A POSTROUTING -s $net.0/24 ! -o lab0 -j MASQUERADE; }

: > "$LAB/ssh.config"
vm() { # NAME MEMORY ADDRESS...
    local name=$1 memory=$2 n=${3##*.} list; shift 2
    list=$(printf '"%s/24",' "$@")
    printf '#cloud-config\nhostname: %s\nusers:\n- name: lab\n  sudo: ALL=(ALL) NOPASSWD:ALL\n  shell: /bin/bash\n  ssh_authorized_keys: ["%s"]\nssh_pwauth: false\n' "$name" "$(cat "$LAB/key.pub")" > "$LAB/$name.user"
    printf 'version: 2\nethernets:\n  net0:\n    match: {macaddress: "52:54:00:77:00:%02x"}\n    set-name: net0\n    addresses: [%s]\n    routes: [{to: default, via: %s.1}]\n    nameservers: {addresses: [1.1.1.1, 8.8.8.8]}\n' "$n" "${list%,}" $net > "$LAB/$name.net"
    cloud-localds -N "$LAB/$name.net" "$LAB/$name.seed" "$LAB/$name.user"
    # virtax keeps copies on a worker's own disk until less than 20 GB of it are free; below that the machines' writes wait. A
    # worker's file stays near 1 GB here. What grows is ctl's, with the pool in it: 6 GB in a quarter of an hour.
    qemu-img create -q -f qcow2 -b "$LAB/base.img" -F qcow2 "$LAB/$name.img" "$([ "$name" = ctl ] && echo 40G || echo 26G)"
    sudo ip tuntap add "tap-$name" mode tap user "$USER" 2>/dev/null || true
    sudo ip link set "tap-$name" master lab0 up
    printf 'Host %s\n HostName %s\n User lab\n IdentityFile %s\n StrictHostKeyChecking no\n UserKnownHostsFile /dev/null\n LogLevel ERROR\n ConnectTimeout 5\n' "$name" "$1" "$LAB/key" >> "$LAB/ssh.config"
    "$PWD/power" on "$name" "$memory" "$n"
}
vm ctl 1536 $net.210 $net.211 $net.212
vm w0 2304 $net.220
vm w1 2304 $net.221
for v in ctl w0 w1; do for _ in $(seq 100); do ./on $v true 2>/dev/null && break; sleep 1; done; ./on $v 'cloud-init status --wait >/dev/null; hostname'; done

./on ctl 'ssh-keygen -q -t ed25519 -N "" -f ~/.ssh/id_ed25519; cat ~/.ssh/id_ed25519.pub' > "$LAB/ctl.pub"
for v in ctl w0 w1; do ./on $v 'cat >> ~/.ssh/authorized_keys' < "$LAB/ctl.pub"; done
sed -e "s/@NET@/$net/g" -e 's/@USER@/lab/' -e "s/@PUBLIC@/$net.212/" -e 's/@CARD@/net0/' -e 's/@EDGE@/net0/' -e "s/^version = .*/version = \"${VIRTAX:-$(sed -n 's/^version = "\(.*\)"/\1/p' cluster.toml.in)}\"/" cluster.toml.in > "$LAB/cluster.toml"; grep ^version "$LAB/cluster.toml"
./on -p ctl "$LAB/cluster.toml" node/target.sh node/install.sh
./on ctl "for a in 210 211 220 221; do ssh-keyscan $net.\$a >> ~/.ssh/known_hosts 2>/dev/null; done; bash target.sh $net.210 512G && bash install.sh"
./on -p ctl ../deploy/ingress.nft; ./on ctl "sudo nft -D public=$net.212 -f ingress.nft"
