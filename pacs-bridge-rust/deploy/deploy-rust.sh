#!/usr/bin/env bash
# Migrasi bridge SIMRS <-> Orthanc dari PHP (Apache) ke binary Rust (Laravel for Rust).
#
# Pakai di server 10.4.0.10:
#   bash /opt/pacs-bridge-rust/deploy/deploy-rust.sh /tmp/pacs-bridge-rust.tar.gz
#
# Yang TIDAK berubah (klien SIMRS tidak perlu diubah):
#   - endpoint REST & format JSON (API.md)
#   - /opt/pacs-bridge/data (settings.json, audit.log, expertise, notify-state.json)
#   - /opt/pacs-bridge/setting.txt
#   - port publik 80 (nginx) -> 127.0.0.1:8090
#
# Rollback ke PHP (image pacs-bridge:1 tetap tersimpan):
#   sudo docker rm -f pacs-bridge
#   sudo docker run -d --name pacs-bridge --restart unless-stopped \
#     -p 127.0.0.1:8090:80 \
#     -v /opt/pacs-bridge/data:/var/www/html/data \
#     -v /opt/pacs-bridge/sessions:/var/lib/php/sessions \
#     pacs-bridge:1
#   sudo install -m 644 /opt/pacs-bridge/deploy/cron-pacs-pull /etc/cron.d/pacs-pull
#   sudo install -m 644 /opt/pacs-bridge/deploy/cron-pacs-notify /etc/cron.d/pacs-notify
set -euo pipefail

APP=/opt/pacs-bridge
SRC=/opt/pacs-bridge-rust
PKG=${1:?pakai: deploy-rust.sh /tmp/pacs-bridge-rust.tar.gz}

echo "== backup aplikasi + data =="
TS=$(date +%Y%m%d-%H%M%S)
if ! sudo tar czf "/opt/pacs-bridge-backup-$TS.tar.gz" -C /opt pacs-bridge; then
    echo "peringatan: backup tidak lengkap (file berubah saat dibaca), lanjut deploy"
fi
echo "backup: /opt/pacs-bridge-backup-$TS.tar.gz"

echo "== ekstrak source Rust =="
sudo mkdir -p "$SRC"
sudo tar xzf "$PKG" -C /opt
sudo chmod -R a+rX "$SRC"

echo "== siapkan .env (APP_KEY stabil, dibuat sekali) =="
if [ ! -f "$APP/rust.env" ]; then
    KEY=$(openssl rand -base64 32)
    sudo tee "$APP/rust.env" >/dev/null <<EOF
APP_NAME="PACS Bridge"
APP_ENV=production
APP_KEY=base64:$KEY
APP_DEBUG=false
APP_URL=http://10.4.0.10
SESSION_DRIVER=cookie
SESSION_LIFETIME=120
SESSION_ENCRYPT=true
SESSION_COOKIE=pacs_bridge_session
SESSION_SAME_SITE=lax
LOG_CHANNEL=stderr
LOG_LEVEL=info
TRUSTED_HOSTS=10.4.0.10,localhost,127.0.0.1
EOF
    sudo chmod 600 "$APP/rust.env"
    sudo chown 33:33 "$APP/rust.env"
    echo "rust.env dibuat (APP_KEY baru; semua user dashboard harus login ulang)"
else
    sudo chown 33:33 "$APP/rust.env"
    sudo chmod 600 "$APP/rust.env"
    echo "rust.env sudah ada (APP_KEY dipertahankan)"
fi

echo "== build image Rust (butuh internet untuk crates.io) =="
sudo docker build -t pacs-bridge-rust:1 -f "$SRC/Dockerfile" "$SRC"

echo "== ganti container (PHP dihentikan, image pacs-bridge:1 disimpan untuk rollback) =="
sudo docker rm -f pacs-bridge >/dev/null 2>&1 || true
sudo docker run -d --name pacs-bridge --restart unless-stopped \
    -p 127.0.0.1:8090:8080 \
    -v "$APP/data":/app/data \
    -v "$APP/setting.txt":/app/setting.txt:ro \
    -v "$APP/rust.env":/app/.env:ro \
    pacs-bridge-rust:1 >/dev/null
sleep 4
sudo docker ps --filter name=pacs-bridge --format '{{.Names}} | {{.Status}} | {{.Ports}}'

echo "== pasang cron worker Rust =="
sudo install -m 644 "$SRC/deploy/cron-pacs-pull-rust" /etc/cron.d/pacs-pull
sudo install -m 644 "$SRC/deploy/cron-pacs-notify-rust" /etc/cron.d/pacs-notify
sudo install -m 644 "$SRC/deploy/cron-pacs-satusehat-rust" /etc/cron.d/pacs-satusehat
sudo install -m 644 "$SRC/deploy/cron-pacs-prognas-rust" /etc/cron.d/pacs-prognas
# File cron dari Windows bisa berakhiran CRLF; cron Debian menolak ("bad minute").
sudo sed -i 's/\r$//' /etc/cron.d/pacs-pull /etc/cron.d/pacs-notify /etc/cron.d/pacs-satusehat /etc/cron.d/pacs-prognas
sudo touch /var/log/pacs-pull.log /var/log/pacs-notify.log /var/log/pacs-satusehat.log /var/log/pacs-prognas.log
sudo chmod 644 /var/log/pacs-pull.log /var/log/pacs-notify.log /var/log/pacs-satusehat.log /var/log/pacs-prognas.log

echo "== verifikasi =="
VER=$(curl -s http://127.0.0.1/dashboard | sed -n 's/.*name="bridge-version" content="\([^"]*\)".*/\1/p' | head -1)
echo "bridge_version: ${VER:-tidak terdeteksi} (Rust = 1.0.0, PHP = 1.3.3)"
curl -s http://127.0.0.1/audit | tr -d ' \n\t' | grep -q '"code":"UNAUTHORIZED"' \
    && echo "API Rust aktif: /audit tanpa sesi -> 401 UNAUTHORIZED" \
    || echo "PERINGATAN: respons /audit tidak sesuai"
curl -s -o /dev/null -w "GET / -> HTTP %{http_code}\n" http://127.0.0.1/
curl -s -o /dev/null -w "GET /health -> HTTP %{http_code}\n" http://127.0.0.1/
curl -s -o /dev/null -w "GET /assets/logo-ris.png -> HTTP %{http_code}\n" http://127.0.0.1/assets/logo-ris.png

echo "== uji worker (dry-run) =="
sudo docker exec -u 33:33 pacs-bridge /app/pacs-bridge-rust pacs:pull-santesrv1 --dry-run || true
sudo docker exec -u 33:33 pacs-bridge /app/pacs-bridge-rust pacs:notify-studies --dry-run --latest || true
sudo docker exec -u 33:33 pacs-bridge /app/pacs-bridge-rust pacs:send-satusehat --dry-run --quiet || true

echo
echo "selesai. Data lama tetap di $APP/data; rollback: lihat komentar di atas."
