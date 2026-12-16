#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [[ $EUID -eq 0 ]]; then
    echo "Run as your normal user, not root (sudo is invoked where needed)." >&2
    exit 1
fi

for f in virtuoso 71-corsair-virtuoso.rules; do
    [[ -f "$HERE/$f" ]] || { echo "Missing $f next to install.sh" >&2; exit 1; }
done

echo "==> Installing runtime packages"
sudo apt-get update
sudo apt-get install -y libgtk-3-0t64 libayatana-appindicator3-1 libhidapi-hidraw0 \
    alsa-utils libnotify-bin wireplumber pipewire-bin

echo "==> Installing udev rule (read/write the headset without root)"
sudo install -Dm644 "$HERE/71-corsair-virtuoso.rules" /etc/udev/rules.d/71-corsair-virtuoso.rules
sudo udevadm control --reload-rules
sudo udevadm trigger

BIN="$HOME/.local/bin/virtuoso"
echo "==> Installing binary to $BIN"
install -Dm755 "$HERE/virtuoso" "$BIN"

# Same path and format the app's "Start at login" switch uses, so the two stay in sync.
AUTOSTART="${XDG_CONFIG_HOME:-$HOME/.config}/autostart/virtuoso.desktop"
echo "==> Creating autostart entry $AUTOSTART"
mkdir -p "$(dirname "$AUTOSTART")"
printf '[Desktop Entry]\nType=Application\nName=Virtuoso\nComment=Corsair Virtuoso headset tray\nExec=%s\nX-GNOME-Autostart-enabled=true\n' "$BIN" > "$AUTOSTART"

echo "==> Done. Starts at next login; run '$BIN' to start now."
