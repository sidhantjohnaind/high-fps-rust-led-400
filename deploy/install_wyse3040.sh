#!/usr/bin/env bash
set -euo pipefail

echo "Building ws2811-server for Atom x5-Z8350 (silvermont)..."
cd "$(dirname "$0")/../server"
RUSTFLAGS="-C target-cpu=silvermont" cargo build --release

sudo mkdir -p /opt/ws2811/data
sudo cp target/release/ws2811-server /opt/ws2811/
sudo cp ../deploy/ws2811-server.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now ws2811-server.service
echo "Installed and started ws2811-server.service"
