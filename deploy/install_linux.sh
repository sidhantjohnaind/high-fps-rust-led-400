#!/usr/bin/env bash
set -euo pipefail

INSTALL_DIR="${INSTALL_DIR:-/opt/ws2811}"
TARGET_CPU="${TARGET_CPU:-}"

echo "Building ws2811-server (INSTALL_DIR=${INSTALL_DIR}, TARGET_CPU=${TARGET_CPU:-default})..."
cd "$(dirname "$0")/../server"
if [ -n "${TARGET_CPU}" ]; then
    RUSTFLAGS="-C target-cpu=${TARGET_CPU}" cargo build --release
else
    cargo build --release
fi

case "${INSTALL_DIR}" in
    *$'\n'*|*$'\r'*)
        echo "Error: INSTALL_DIR must not contain newlines" >&2
        exit 1
        ;;
esac

if ! id -u ws2811 >/dev/null 2>&1; then
    sudo useradd -r -s /usr/sbin/nologin -d "${INSTALL_DIR}" ws2811
fi

sudo mkdir -p "${INSTALL_DIR}/data"
sudo install -m 755 target/release/ws2811-server "${INSTALL_DIR}/ws2811-server"
sudo install -m 644 src/webui.html "${INSTALL_DIR}/webui.html"
sudo chown -R ws2811:ws2811 "${INSTALL_DIR}/data"
ESC_INSTALL_DIR="$(printf '%s' "${INSTALL_DIR}" | sed -e 's/[\\|&]/\\&/g')"
sudo sed "s|/opt/ws2811|${ESC_INSTALL_DIR}|g" ../deploy/ws2811-server.service | sudo tee /etc/systemd/system/ws2811-server.service >/dev/null
sudo systemctl daemon-reload
sudo systemctl enable --now ws2811-server.service
echo "Installed and started ws2811-server.service"
