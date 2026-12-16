#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [[ $EUID -eq 0 ]]; then
    echo "Run as your normal user, not root (sudo is invoked where needed)." >&2
    exit 1
fi

echo "==> Installing build and runtime packages"
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libgtk-3-dev libayatana-appindicator3-dev \
    libhidapi-dev libudev-dev alsa-utils libnotify-bin wireplumber pipewire-bin

echo "==> Installing udev rule (read/write the headset without root)"
echo 'SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1b1c", TAG+="uaccess"' |
    sudo tee /etc/udev/rules.d/71-corsair-virtuoso.rules >/dev/null
sudo udevadm control --reload-rules
sudo udevadm trigger

echo "==> Building"
cargo build --release --manifest-path "$HERE/Cargo.toml"
install -Dm755 "$HERE/target/release/virtuoso" "$HOME/.local/bin/virtuoso"

echo "==> Done. Run 'virtuoso' (or enable 'Start at login' in Settings > Power & app)."
