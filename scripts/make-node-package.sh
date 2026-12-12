#!/bin/bash
# Builds stv-node for Apple silicon and Intel and packages it with its
# install scripts: dist/SportsTube-Node-<version>.zip.
#
#   scripts/make-node-package.sh <version>
set -euo pipefail
cd "$(dirname "$0")/.."
version="${1:?version}"
export MACOSX_DEPLOYMENT_TARGET=14.2

bins=()
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release -p stv-cluster --bin stv-node --target "$target"
    bins+=("target/$target/release/stv-node")
done

stage="target/node-package/SportsTube-Node-$version"
rm -rf "$stage"
mkdir -p "$stage" dist
lipo -create "${bins[@]}" -output "$stage/stv-node"
codesign --force --sign - "$stage/stv-node"
cp scripts/node/install-node.sh scripts/node/uninstall-node.sh scripts/node/README.txt "$stage/"
chmod 755 "$stage"/*.sh "$stage/stv-node"
(cd "$(dirname "$stage")" && ditto -c -k --keepParent "$(basename "$stage")" "$OLDPWD/dist/SportsTube-Node-$version.zip")
echo "built dist/SportsTube-Node-$version.zip"
