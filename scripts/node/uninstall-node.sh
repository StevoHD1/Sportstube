#!/bin/bash
# Stops and removes the SportsTube node (media and logs are kept).
set -euo pipefail
if [[ $EUID -ne 0 ]]; then
    echo "Run with sudo: sudo $0" >&2
    exit 1
fi
plist=/Library/LaunchDaemons/com.sportstube.node.plist
launchctl bootout system "$plist" 2>/dev/null || true
rm -f "$plist" /usr/local/bin/stv-node
echo "SportsTube node removed."
