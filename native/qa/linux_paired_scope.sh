#!/bin/sh
# Run the comparison as the calling ordinary user, with only loopback networking.
set -eu
: "${SUDO_UID:?Invoke this wrapper with sudo so it can create the temporary network namespace and cgroup}"
user=$(id -nu "$SUDO_UID")
group=$(id -ng "$SUDO_UID")
user_dir=$(getent passwd "$SUDO_UID" | cut -d: -f6)
scope=$(mktemp -d /sys/fs/cgroup/pi-linux-paired-XXXXXX)
driver=$(dirname "$(realpath "$0")")/linux_paired_resources.py
cleanup() {
    # This delegated subtree belongs only to the current invocation.
    if [ -e "$scope/cgroup.kill" ]; then echo 1 > "$scope/cgroup.kill"; fi
    for _ in 1 2 3 4 5; do
        for leaf in "$scope"/*/; do [ ! -d "$leaf" ] || rmdir "$leaf" 2>/dev/null || :; done
        rmdir "$scope" 2>/dev/null && return
        sleep .2
    done
}
trap cleanup EXIT
chown "$user:$group" "$scope" "$scope/cgroup.procs" "$scope/cgroup.threads" "$scope/cgroup.subtree_control"
unshare --net -- /bin/sh -c '
    set -eu
    ip link set lo up
    scope=$1
    user=$2
    user_dir=$3
    driver=$4
    shift 4
    echo $$ > "$scope/cgroup.procs"
    export HOME="$user_dir" USER="$user" LOGNAME="$user"
    exec runuser -u "$user" -- python3 "$driver" --cgroup "$scope" "$@"
' pi-paired "$scope" "$user" "$user_dir" "$driver" "$@"
