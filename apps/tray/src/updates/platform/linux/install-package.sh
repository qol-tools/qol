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
apt-get install -y --no-remove \
    -o DPkg::Lock::Timeout=120 \
    -o Dpkg::Options::=--force-confdef \
    -o Dpkg::Options::=--force-confold \
    "$dir/qol-tray.deb" </dev/null
