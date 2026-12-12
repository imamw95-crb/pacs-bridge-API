# PACS Bridge (Laravel for Rust)

Tulis ulang (rewrite) bridge SIMRS ↔ Orthanc dari PHP native ke **Laravel for Rust**.
Perilaku REST API, format JSON, nama berkas, dan aturan MWL/study dijaga sama dengan
implementasi PHP di root repo (`src/`, `public/index.php`).

## Peta PHP → Rust

| PHP | Rust | Isi |
|---|---|---|
| `src/Config.php` | `src/pacs/config.rs` | `setting.txt` → `data/settings.json` → env `PACS_*` |
| `src/OrthancClient.php` | `src/pacs/orthanc.rs` | REST Orthanc (find, lookup, worklist, modality, job, stream) |
| `src/WorklistService.php` | `src/pacs/worklist.rs` | MWL `Tags`, idempotent accession, nomor accession baru |
| `src/StudyService.php` | `src/pacs/studies.rs` | pencarian study, render JPG/PNG, daftar gambar, ZIP |
| `src/Settings.php` | `src/pacs/settings.rs` | user/role, API key, validasi pengaturan, alat worklist |
| `src/Auth.php` | `src/pacs/auth.rs` | login sesi + `X-API-Key` |
| `src/AuditLogger.php` | `src/pacs/audit.rs` | `data/audit.log` JSON Lines + rotasi 5 MB |
| `src/ModalityService.php` | `src/pacs/modality.rs` | daftar alat ke Orthanc + C-ECHO |
| `src/WatermarkService.php` | `src/pacs/watermark.rs` | watermark orange (`image` + `ab_glyph`) |
| `src/ZipWriter.php` | `src/pacs/zip.rs` | ZIP metode store tanpa dependency zip |
| `src/OllamaExpertise.php` | `src/pacs/ollama.rs` | draf expertise via Ollama vision |
| `src/Bridge.php` | `src/pacs/bridge.rs` | facade + `/health` |
| `public/index.php` | `src/routes/api.rs`, `src/http/handlers/*` | router REST + handler |
| `public/dashboard.html` | `public/dashboard.html` | SPA dashboard (dilayani apa adanya) |
| `tools/notify-studies.php` | `pacs:notify-studies` (`src/console/notify_studies.rs`) | callback `study.received` + HMAC |
| `tools/pull-santesrv1.php` | `pacs:pull-santesrv1` (`src/console/pull_santesrv1.rs`) | C-FIND + C-GET dari PACS sumber |

Endpoint identik dengan `API.md` (tanpa prefiks `/api`, tanpa CSRF).

## Prasyarat

- Rust 1.99+ (dipasang lewat [rustup](https://rustup.rs/)).
- Windows + toolchain default `msvc`: butuh **Visual Studio Build Tools (C++) + Windows SDK**.
  Alternatif tanpa Visual Studio: pakai toolchain GNU + MinGW-w64 (lihat di bawah).
- Font TTF untuk watermark (opsional; set `PACS_WATERMARK_FONT` bila font sistem tidak ada).

## Build & jalankan

```powershell
cargo build --release
$env:SERVER_HOST="0.0.0.0"; $env:SERVER_PORT="8081"; .\target\release\pacs-bridge-rust.exe
```

Default server: `http://127.0.0.1:8000` (lihat `SERVER_HOST` / `SERVER_PORT`).

Windows tanpa Visual Studio (toolchain GNU):

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
# taruh folder bin MinGW-w64 di PATH lebih dulu, lalu:
cargo +stable-x86_64-pc-windows-gnu build --release
```

## Konfigurasi

| Sumber | Keterangan |
|---|---|
| `setting.txt` | salinan dari root repo (dibaca dari folder kerja / `PACS_BASE_DIR`) |
| `data/settings.json` | pengaturan runtime dashboard (dibuat otomatis) |
| `.env` | `APP_KEY` (wajib; `cargo run -- key:generate` atau isi manual), `SESSION_COOKIE` |
| env `PACS_*` | prioritas tertinggi, sama seperti versi PHP |

Sesi dashboard memakai cookie bertanda tangan HMAC-SHA256 (kunci `APP_KEY`), bukan tabel sesi
server — tidak ada database yang dibutuhkan. Login default pertama: `admin` / `admin`.

Peran user dashboard:

| Peran | Akses |
|---|---|
| `admin` (manager) | semua, termasuk Pengaturan, user, audit, modality |
| `operator` | worklist, gambar/ZIP semua modalitas, ganti password sendiri |
| `perawat` | **hanya hasil USG** (study/instance modalitas `US`); bila `perawat_aet`/`perawat_station` diisi (Pengaturan → Tampilan & akses), hanya study dari alat itu — dicocokkan dengan metadata Orthanc `RemoteAET` **atau** `StationName` (mis. `USGJANTUNG` / `DESKTOP-G0OC186`); worklist, pengaturan, audit, draf AI, dan modalitas lain dibalas `403`. Menu atas dashboard diringkas: hanya **Refresh** dan **Keluar** (tombol Akun & Pengaturan disembunyikan) dan kartu statistik PACS (Study/Pasien/Instance/Worklist) tidak ditampilkan, jadi ganti password perawat dilakukan oleh manager di Pengaturan → Pengguna |

Daftar **Study & Gambar** memuat ulang dirinya otomatis saat study/gambar baru masuk:
dashboard memantau `count_instances` dari `GET /health` tiap 15 detik, lalu memanggil
`GET /studies/recent` tanpa spinner. Auto-refresh ditahan saat viewer/zoom terbuka, sedang
mencari, atau tab browser tidak aktif — posisi baca dan filter pengguna tidak terganggu.

## Perintah konsol

```powershell
cargo run -- pacs:notify-studies --dry-run --latest
cargo run -- pacs:pull-santesrv1 --dry-run --date=today
cargo run -- pacs:user-add perawat perawat --role=perawat   # tambah user tanpa sesi manager
cargo run -- pacs:user-list
cargo run -- list
cargo test
```

Di container produksi:

```bash
docker exec -u 33:33 pacs-bridge /app/pacs-bridge-rust pacs:user-add perawat perawat --role=perawat
```

Cron produksi (menggantikan `php tools/*.php`):

```cron
* * * * * /opt/pacs-bridge-rust/pacs-bridge-rust pacs:pull-santesrv1 --quiet >> /var/log/pacs-pull.log 2>&1
*/2 * * * * /opt/pacs-bridge-rust/pacs-bridge-rust pacs:notify-studies --quiet >> /var/log/pacs-notify.log 2>&1
```

## Performa (diukur, bukan klaim)

Uji A/B di mesin yang sama, dua server lokal (`php -S` vs binary Rust release), API key sama,
Orthanc `10.4.0.10` sama, media dari beberapa putaran (angka p50, ms):

| Endpoint | PHP | Rust | Rasio |
|---|---|---|---|
| `GET /` (dashboard 108 KB) | 14 | 2 | **6,7x** |
| `GET /me` | 10 | 0,9 | **11x** |
| `GET /worklists` | 22 | 14 | **1,6x** |
| `GET /health` (3x Orthanc) | 45 | 30 | **1,5x** |
| `GET /studies/recent?limit=12` | 136 | 110 | **1,2x** |
| `GET /studies/{acc}/jpg` | 180 | 182 | 1,0x |
| `GET /studies/{acc}/jpg?watermark=1` | 334 | 295 | **1,1x** |
| `GET /studies/{id}/zip-jpg` | 546 | 748 | 0,7x |
| `GET /studies/{id}/zip` (DICOM) | 715 | 699 | 1,0x |
| 60x `GET /me` (20 paralel) | 91 req/dtk | 1131 req/dtk | **12x** |
| 40x `GET /health` (20 paralel) | 24 req/dtk | 262 req/dtk | **11x** |

Catatan metode:
- Endpoint yang memanggil Orthanc (`/studies/*`, `/health`) didominasi jaringan, jadi selisihnya kecil.
- `zip-jpg` adalah satu-satunya yang lebih lambat: watermark + encode JPEG per gambar memakai
  kodek pure-Rust (`jpeg-encoder`), sedangkan PHP memakai GD/libjpeg-turbo (C). Decode/render
  tetap didorong Orthanc; encode dijalankan di `spawn_blocking` agar tidak menahan worker async.
- Pembanding PHP adalah `php -S` (single-thread, tanpa OPcache). Di produksi PHP memakai
  php-fpm/OPcache, sehingga keunggulan konkurensi Rust di atas hanya menggambarkan arsitektur
  async (bukan angka produksi final).

## Migrasi produksi ke `10.4.0.10` (ganti PHP, API & data tetap)

Klien SIMRS **tidak berubah**: endpoint, format JSON, API key, dan port publik (`80` → nginx →
`127.0.0.1:8090`) sama. Tidak ada migrasi database — "database" bridge adalah
`/opt/pacs-bridge/data/settings.json`, dan folder itu dipakai ulang apa adanya (skema identik:
`users`, `password_hash` bcrypt `$2y$`, `api_key`, `callback_*`, `worklist_devices`, `ollama_*`).
Audit log, draf expertise, dan `notify-state.json` juga tetap terbaca.

Yang berubah saat cutover:

| Aspek | PHP (sekarang) | Rust |
|---|---|---|
| Container | `pacs-bridge` (php:8.3-apache), `8090:80` | `pacs-bridge` (debian-slim), `8090:8080` |
| Sesi dashboard | file session di volume `sessions/` | cookie bertanda tangan (`APP_KEY` di `/opt/pacs-bridge/rust.env`) → **user login ulang sekali** |
| Cron worker | `docker exec … php tools/*.php` | `docker exec -u 33:33 pacs-bridge /app/pacs-bridge-rust pacs:*` |
| Image rollback | `pacs-bridge:1` (tetap disimpan) | `pacs-bridge-rust:1` |

Langkah (dari Windows, password tidak disimpan di repo):

```powershell
tar -czf $env:TEMP\pacs-bridge-rust.tar.gz -C C:\laragon\www\PACSPROJEC `
  --exclude=pacs-bridge-rust/target --exclude=pacs-bridge-rust/.env pacs-bridge-rust
pscp -pw <PASS> $env:TEMP\pacs-bridge-rust.tar.gz pacs@10.4.0.10:/tmp/pacs-bridge-rust.tar.gz
plink -pw <PASS> pacs@10.4.0.10 "echo '<PASS>' | sudo -S -v && sudo tar xzf /tmp/pacs-bridge-rust.tar.gz -C /opt && sudo bash /opt/pacs-bridge-rust/deploy/deploy-rust.sh /tmp/pacs-bridge-rust.tar.gz"
```

`deploy-rust.sh` melakukan: backup `/opt/pacs-bridge` → ekstrak source → buat `rust.env`
(APP_KEY sekali, `chmod 600`) → `docker build` → ganti container → pasang cron Rust →
verifikasi (`bridge-version` = 1.0.0, `/audit` → 401, `/`, `/health`, aset) → uji `--dry-run`
kedua worker. Build berjalan **sebelum** container diganti, jadi downtime hanya hitungan detik.
Rollback: perintahnya tercantum di komentar atas skrip tersebut.

Catatan:
- Container butuh internet saat `docker build` (crates.io). Kalau server tanpa internet, build di
  mesin lain lalu `docker save | docker load`.
- `TRUSTED_HOSTS` (default `10.4.0.10,localhost,127.0.0.1`) menentukan `Host` yang diterima;
  tambahkan nama DNS bila SIMRS mengakses lewat nama, jika tidak akan dibalas `400`.
- `rust.env` harus bisa dibaca UID container (`33:33`) — skrip deploy meng-`chown` otomatis.
- Worker memakai `flock` (`fs2`), bukan "file kunci harus belum ada": file lock sisa proses PHP
  (`data/pull-santesrv1.lock`) tidak lagi membuat worker selalu "dilewati", dan kunci otomatis
  dilepas bila proses mati.

## Perbedaan yang disengaja
- **Sesi**: cookie bertanda tangan (stateless) menggantikan `$_SESSION` PHP; `--quiet` pada
  perintah konsol memakai opsi global konsol (`Console::is_quiet()`), bukan argumen sendiri.
- **Watermark**: `image` + `ab_glyph` menggantikan GD/FreeType; tata letak, warna, dan aturan
  "lewati US/ECG" sama.
- **Batas waktu request**: framework ini memutus setiap request pada **30 detik** dengan
  `503 {"message":"Server Error"}`. Route `POST /studies/{key}/expertise` (draf AI, 1–3 menit) dan
  `GET /studies/{key}/zip-jpg` (arsip JPG study CT) memakai `Timeout::none()` seperti
  `set_time_limit(0)` di PHP; batas waktunya tetap dijaga `ollama_timeout` (5–600 detik) dan
  timeout Orthanc. Proxy host (lighttpd/nginx) juga harus mengizinkan ≥ `ollama_timeout`.
- **Log request**: entri `request` pada `data/audit.log` tidak memuat `accession`
  (timeline status order tetap memakai event `worklist.create`/`worklist.delete`).
- **JSON**: tidak di-pretty-print (PHP memakai `JSON_PRETTY_PRINT`); struktur dan kunci sama.
- **`CLIENT IP`** pada `setting.txt` tidak dipakai server (hanya relevan untuk aplikasi client).
- **Viewer dashboard**: tampilan slice tunggal dibuat seperti RadiAnt DICOM Viewer (panel seri di
  kiri, overlay sudut nama/tanggal/`Se:`/`Im:`/`WL-WW`/ketebalan, huruf orientasi A/P/L/R dari
  `ImageOrientationPatient`), plus **MPR 3-panel** (bidang tumpukan + dua bidang tegak lurus,
  crosshair sinkron, klik/drag untuk pindah koordinat, W/L real-time lewat LUT). Volume MPR
  dibangun **di browser** dari render PNG slice (`?width=256`) — 8-bit, untuk pratinjau, bukan
  citra diagnostik; tombol `MPR` atau tombol `M`.

## Verifikasi yang sudah dijalankan

Terhadap Orthanc `10.4.0.10:8042` (read-only) dan data uji yang langsung dihapus:

- `/`, `/me`, `/login`, `/logout`, `/settings`, `/settings/api-key`, `/settings/password`
- `/users` (GET/POST/PUT/DELETE, peran langsung berlaku), `/modalities`, `/audit`
- `/worklists` (POST 201 → status `sent` → DELETE → `cancelled`, order uji dihapus)
- `/studies/recent`, `/studies?accession=`, `/studies/{key}/jpg|png|images|zip-jpg|zip`,
  `/instances/{id}/jpg|file`
- `pacs:notify-studies --dry-run --latest`, `pacs:pull-santesrv1 --dry-run`
- Peran `perawat` (user uji `perawat`/`perawat`): `/studies/recent` hanya `US` walau
  diminta `modality=DX`, `/studies/{acc DX}/jpg|png|images|zip*` → `403`, `/studies/{id US}/*` → `200`,
  `/instances/{instance US}/jpg` → `200`, `/instances/{instance DX}/jpg` → `403`, `/worklists`,
  `/settings`, `/users`, `/audit`, `/expertise` → `403`; API key staf tetap `200`.
  Dengan `perawat_aet` diisi (mis. `USGJANTUNG`), study US dari AET lain juga → `403`.
  `perawat_station` (mis. `DESKTOP-G0OC186`) menangkap study lama yang dikirim sebelum AET diubah.
