set -eu
umask 022
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
chmod 755 "$dir"
cp -- "$1" "$dir/qol-tray.deb"
if ! echo "$2  $dir/qol-tray.deb" | sha256sum --check --status; then
    echo "the downloaded package changed before it was installed"
    exit 1
fi
export DEBIAN_FRONTEND=noninteractive
status=0
apt-get install -y --no-remove \
    -o DPkg::Lock::Timeout=120 \
    -o Dpkg::Options::=--force-confdef \
    -o Dpkg::Options::=--force-confold \
    "$dir/qol-tray.deb" </dev/null >"$dir/apt.log" 2>&1 || status=$?
if [ "$status" -ne 0 ]; then
    tail -n 5 "$dir/apt.log"
fi
exit "$status"
