#!/bin/bash
# Installs stv-node, the headless SportsTube render node, so it starts when
# the Mac starts (as a launchd daemon: no login needed) and restarts if it
# ever stops. Run from the unzipped node package:
#
#   sudo ./install-node.sh [--name "Rack 1"] [--media "/Volumes/Media/Clips"]
#
# Run it again to change the name or media folder. See docs/nodes.md.
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
    echo "Run with sudo: sudo $0 $*" >&2
    exit 1
fi

here="$(cd "$(dirname "$0")" && pwd)"
name="$(scutil --get ComputerName 2>/dev/null || hostname -s)"
media="/Users/Shared/SportsTube Media"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --name) name="$2"; shift 2 ;;
        --media) media="$2"; shift 2 ;;
        *) echo "unknown option $1" >&2; exit 2 ;;
    esac
done

label=com.sportstube.node
plist="/Library/LaunchDaemons/$label.plist"
bin=/usr/local/bin/stv-node
logs=/Library/Logs/SportsTube

mkdir -p /usr/local/bin "$logs" "$media"
chmod 777 "$media" 2>/dev/null || true
install -m 755 "$here/stv-node" "$bin"
# Downloaded files are quarantined; this one is trusted by installing it.
xattr -d com.apple.quarantine "$bin" 2>/dev/null || true

xml() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' <<<"$1"; }

cat > "$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$label</string>
    <key>ProgramArguments</key>
    <array>
        <!-- caffeinate keeps the Mac awake while the node runs. -->
        <string>/usr/bin/caffeinate</string>
        <string>-ims</string>
        <string>$bin</string>
        <string>--name</string><string>$(xml "$name")</string>
        <string>--media</string><string>$(xml "$media")</string>
    </array>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>ProcessType</key><string>Interactive</string>
    <key>StandardOutPath</key><string>$logs/node.log</string>
    <key>StandardErrorPath</key><string>$logs/node.log</string>
</dict>
</plist>
PLIST
chmod 644 "$plist"

launchctl bootout system "$plist" 2>/dev/null || true
launchctl bootstrap system "$plist"

echo "SportsTube node \"$name\" installed and running."
echo "  Media folder: $media"
echo "  Log:          $logs/node.log  (tail -f to watch)"
echo "  It starts when this Mac starts. Remove it with: sudo ./uninstall-node.sh"
