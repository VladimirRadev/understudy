# Run in the lab's control VM: installs the cluster of ~/cluster.toml from the release it names. Keeps its state in ~/lab.
set -eu
v=$(sed -n 's/^version = "\(.*\)"/\1/p' ~/cluster.toml); b=https://storage.googleapis.com/virtax-releases/releases/$v; a=$(uname -m)
mkdir -p ~/lab; cd ~/lab; cp ~/cluster.toml .
curl -fsSLO $b/SHA256SUMS; for f in virtax-install-linux-$a vx-linux-$a.tar.gz; do [ -f $f ] || curl -fsSLO $b/$f; grep " $f\$" SHA256SUMS | sha256sum -c; done
install -m755 virtax-install-linux-$a virtax-install; sudo tar xzf vx-linux-$a.tar.gz -C /usr/local/bin
./virtax-install up cluster.toml
