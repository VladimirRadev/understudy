#!/bin/bash
# deploy.sh BINARY [NAME=VALUE...]   installs the agent on both workers of the lab; the values go to its environment
# With WORKER=FILE it also puts that virtax-worker (see patches/) in the place of the release's.
set -euo pipefail
cd "$(dirname "$0")"; binary=$1; shift
[ "$(uname)" = Darwin ] && api=192.168.104.210 || api=172.30.0.210
key=$(./on ctl 'cat ~/lab/.virtax-state/api-key')
for n in 0 1; do
    if [ -n "${WORKER:-}" ]; then
        ./on -p w$n "$WORKER"
        ./on w$n 'sudo install -m755 virtax-worker /usr/local/bin/virtax-worker && sudo systemctl restart virtax-worker && sleep 2 && systemctl is-active virtax-worker'
    fi
    ./on -p w$n "$binary" ../deploy/understudy.service
    { printf 'UNDERSTUDY_WORKER=worker-%s\nVIRTAX_API=%s\nVIRTAX_API_KEY=%s\n' $n $api "$key"; [ $# = 0 ] || printf '%s\n' "$@"; } |
        ./on w$n 'sudo sh -c "umask 077; cat > /etc/understudy.env"; sudo install -m755 understudy /usr/local/bin/understudy; sudo install -m644 understudy.service /etc/systemd/system/
            sudo systemctl daemon-reload; sudo systemctl enable -q understudy; sudo systemctl restart understudy; sync; sleep 1; systemctl is-active understudy'  # sync: a power cut may follow at once
done
