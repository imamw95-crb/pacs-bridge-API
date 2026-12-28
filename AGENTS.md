# AGENTS.md — Bridge SIMRS (PHP) ↔ Orthanc PACS

Menghubungkan SIMRS (PHP) dengan Orthanc PACS: kirim order ke **MWL** (ditarik alat radiologi)
dan ambil hasil study (DICOM/JPG/PNG/ZIP). Modality utama `DX`, AET client `LEAD_CLIENT`.

> **File ini sengaja ringkas** (±195 baris, ±15 KB). Detail per topik ada di
> `docs/REF-*.md` dan dibaca **hanya** bila topik itu disentuh. Jangan menambah penjelasan
> panjang di sini — taruh di `docs/REF-*` lalu tambahkan satu baris di §8.

## 0. Disiplin konteks (wajib)

| Kebutuhan | Cara murah |
|---|---|
| Cari kelas/method | `php tools/agent-map.php [file]` → kelas, method, nomor baris; lalu `view` rentang itu saja (default hanya `src` + router; tambahkan `tools`/`integrations` bila perlu) |
| `public/dashboard.html` (±2.000 baris), `public/index.php` (±815 baris) | grep dulu (`id="`, `/studies/`, `case '`), baru baca ±40 baris |
| Daftar endpoint | `php tools/agent-map.php --routes` |
| Output panjang (lint, test, log, docker) | batasi: `-First 20`, `-Tail 50`, `--quiet` |
| `PACS-ORTHANC.md` (472 baris), `API.md` (1004 baris) | jangan dimuat utuh — grep kata kunci dulu |
| Edit | pakai `edit` (jangan tulis ulang file besar) |
| Diminta mendiagnosis "kok gagal?" (C-ECHO, gambar, model AI, config) | baca **§9 Jebakan** dulu — banyak yang bukan bug kode |

## 1. Alur data

```
SIMRS --POST /worklists--> Orthanc --(MWL C-FIND, ditarik alat)--> alat DX/US/CT/ECG/PX
alat --C-STORE--> Orthanc --GET /studies/{acc}/(jpg|png|zip)--> SIMRS / viewer
```

- Worklist: alat yang **menarik**, bukan server push. Order auto-hapus setelah study stabil diterima.
- Gambar: alat yang **mengirim** (C-STORE, realtime).
- Detail: `docs/REF-API.md` §5.

## 2. Peta file

Ringkas di bawah; tabel lengkap per file: `docs/REF-LINGKUNGAN.md` §2.

| Path | Isi |
|---|---|
| `src/` | SDK `Simrs\Pacs` tanpa Composer: `Config`, `OrthancClient`, `WorklistService`, `StudyService`, `Settings`, `Auth`, `WatermarkService`, `AuditLogger`, `ModalityService`, `ZipWriter`, `Bridge`, `BridgeApiClient`, `OllamaExpertise`, `OllamaException`, `autoload.php` |
| `public/index.php` | router REST API (semua endpoint + otorisasi) |
| `public/dashboard.html` | dashboard web (login, worklist, study, pengaturan) — tanpa build step |
| `public/router.php` | router `php -S` (path ber-titik/UID DICOM tidak 404) |
| `tools/` | `selftest`, `test-api-key`, `test-order-flow`, `test-users`, `test-ci-integration`, `test-expertise`, `pull-santesrv1`, `notify-studies`, `agent-map` |
| `deploy/` | `deploy.sh`, `cron-pacs-pull`, `cron-pacs-notify`, `nginx-pacs-bridge.conf`, `README.md`; `orthanc/` = stack compose Orthanc di server (container `orthanc` + `orthanc-proxy`) + unit systemd `orthanc-compose.service` & watchdog tiap 2 menit |
| `integrations/codeigniter/` | adapter CI3 + CI4 (mode A Bridge API / mode B Orthanc) |
| `docs/` | `REF-*.md` (detail AGENTS.md), `API-KEY-SIMRS.html/pdf` |
| `pacs-bridge-rust/` | Rewrite **Laravel for Rust** dari bridge PHP (API + dashboard + worker cron); peta file & perintah di `pacs-bridge-rust/README.md`; catatan E-Resume/Encounter SATUSEHAT + diagram di `pacs-bridge-rust/docs/SATUSEHAT-ERESUME.md` |
| `API.md` / `PACS-ORTHANC.md` | referensi REST API / temuan server (besar — grep dulu) |
| `setting.txt`, `data/settings.json` | config client (dibaca `src/Config.php`) / runtime dashboard |
| `dicom-probe.py` | C-ECHO, MWL C-FIND, Study Root C-FIND |
| `Dockerfile`, `postman/`, `bridge.http` | image produksi, collection Postman, REST client |

## 3. Fakta lingkungan (jangan diasumsikan lain)

Detail tiap alat (format accession PX, slice CT, alat IIS `192.168.10.110`): `docs/REF-LINGKUNGAN.md` §3.

| Item | Nilai |
|---|---|
| Orthanc | `10.4.0.10`, container `orthanc` (dikelola `docker compose` di `/home/pacs/orthanc/docker-compose.yml`); DICOM **4242** AET `ORTHANC`, REST/DICOMweb **8042** |
| Client | AET `LEAD_CLIENT` (calling AET **dan** `ScheduledStationAETitle` DX), alat DX = `192.168.10.110` (DICOM `104`); MWL wajib ke `10.4.0.10:4242` AET `ORTHANC` — modality wajib terdaftar |
| Port 11112 server | milik `dicom-router` (AET `DCMROUTER`) = **router Kemenkes**, bukan Orthanc; C-FIND MWL lewat sini selalu 0 hasil |
| Config server | `/tmp/orthanc.json` (generate dari `/etc/orthanc/*.json`) — jangan diedit; `DicomModalitiesInDatabase: true` → modality config di-seed ke DB tiap start |
| PACS sumber (cron) | `192.168.10.15:11121`, AET `SANTESRV1`, `RetrieveMethod = C-GET` |
| Bridge produksi | `http://10.4.0.10/`, container `pacs-bridge` (sejak 2026-12-03: binary **Rust** dari `/opt/pacs-bridge-rust`, data tetap `/opt/pacs-bridge/data`); rollback PHP: image `pacs-bridge:1` |

Alat terdaftar (`DicomModalities` + `worklist_devices`):

| Alat | AET | Modality | IP |
|---|---|---|---|
| Rontgen | `LEAD_CLIENT` | `DX` | `192.168.10.110` |
| USG GE Versana | `VersanaB-000000` | `US` | `192.168.10.130` |
| USG Jantung (GE Versana) | `USGJANTUNG` | `US` | `172.16.200.146` |
| EKG Philips | `LEAD_PHILIP` | `ECG` | `172.16.200.137` |
| CT Siemens | `CT140643` | `CT` | `192.168.10.19:104` |
| Panoramic Meyer | (C-STORE saja) | `PX` | — |

`DCMROUTER` (router Kemenkes) dan `SANTESRV1` (PACS sumber cron) juga ada di
`DicomModalities`, tetapi **bukan alat** — jangan dipakai sebagai tujuan MWL.

Override env: `PACS_SERVER_IP`, `PACS_HTTP_PORT`, `PACS_DICOM_PORT`, `PACS_CALLED_AET`,
`PACS_CALLING_AET`, `PACS_MODALITY`, `PACS_HTTP_USER`, `PACS_HTTP_PASS`, `PACS_BRIDGE_KEY`,
`PACS_TIMEOUT`, `PACS_TIMEZONE` (default `Asia/Jakarta`), `PACS_WATERMARK_FONT`,
`PACS_CALLBACK_URL`, `PACS_CALLBACK_KEY`, `PACS_OLLAMA_URL`, `PACS_OLLAMA_MODEL`,
`PACS_OLLAMA_ENABLED`, `PACS_OLLAMA_TIMEOUT`.

## 4. Aturan wajib

### Worklist / MWL

- Payload **`{"Tags": {...}}`** (format `{"Content": ...}` = `400`).
- `ScheduledProcedureStepStartDate` = hari ini `Ymd`; TZ di-set di `src/autoload.php`.
- `ScheduledStationAETitle` = AET alat **apa adanya** (case-sensitive: `VERSANAB-000000` ≠ `VersanaB-000000`).
- `ScheduledProcedureStepStatus = SCHEDULED` (`0040,0020`) — Siemens `CT140643` memfilternya; tanpa itu order tak muncul.
- `modality` per order **tidak dibatasi DX** (DX/CT/US/ECG/PX) + `station_aet`; `MODALITY` di config hanya default.
- Alat baru: daftarkan di Orthanc (`DicomModalities` + `AllowFindWorklist`, lewat dashboard → lihat `docs/REF-DASHBOARD.md` §6.9) **dan** di `worklist_devices`.
- Plugin MWL hanya melayani **calling AET yang terdaftar di `DicomModalities`**; AET tak terdaftar tetap dapat `0x0000` tapi **0 order** (order tetap tampil di dashboard karena `GET /worklists` itu REST). Jadi **jangan hapus modality** yang dipakai menarik MWL.
- Sumber MWL DX saat ini **DB bridge** (`POST /worklists`). Integrasi SIMRS (`worklist_dx.py` via `PythonScript`) **belum aktif**: path script salah & endpoint `…/api_worklist_dx/mwl_today` masih 404 — lihat `PACS-ORTHANC.md` §3.2c.
- Pastikan AET alat dengan `dicom-probe.py` (`AC` = benar, `RJ reason=0x03/0x07` = salah); jangan menebak dari `StationName`.
- `PatientName` **tanpa koma** (`PatientName::safe()`): `TARYA BIN WARDI TN`.
- `POST /worklists` idempotent per `accession_number` (201 baru / 200 sama / 409 `ACCESSION_CONFLICT` milik pasien lain).
- Status order: `GET /worklists/{acc}/status` (`sent`/`taken`/`completed`/`cancelled`) — jangan menyuruh SIMRS menebak dari polling gambar.
- Jangan kirim `QueryRetrieveLevel` pada query MWL → Orthanc balas 0 hasil.
- Order uji **selalu dihapus** setelah uji.

### Study & gambar

- Retrieval DICOM pakai **C-MOVE**, jangan **C-GET** (`0xA702`).
- Render: `/instances/{id}/rendered?width=` (PNG) atau DICOMweb `.../rendered?quality=` (JPEG). `width` di DICOMweb **diabaikan**.
- Daftar study terbaru: kirim **`OrderBy`** di `POST /tools/find`; jangan `Limit` lalu urutkan di PHP (data terbaru bisa hilang).
- Nama file di ZIP JPG harus unik (`StudyService::uniqueFileName()`).
- Thumbnail memakai **satu** instance (`StudyService::firstInstance()`); untuk `US` dipilih instance **berwarna** (Color/Power Doppler, `SamplesPerPixel` ≥ 3 via QIDO `includefield=00280002,00280004`) lebih dulu supaya tidak selalu tampil B-mode — jangan "diperbaiki" jadi instance pertama lagi. Sejak 5 Des 2026 tombol **Lihat gambar** membuka **viewer stack per seri** (bukan satu instance): `GET /studies/{key}/images` → tiap slice `GET /instances/{id}/png?width=&center=&window=` (W/L memakai `window-center/window-width` Orthanc), W/L/zoom/pan/slice/cine/ukur/sudut/ROI di `public/dashboard.html`; dashboard Rust menambah tata letak gaya RadiAnt (panel seri kiri, huruf orientasi, `Im:`/`WL-WW`) + **MPR 3-panel dengan crosshair**
- Watermark: `src/WatermarkService.php` (GD + FreeType, orange). **Dilewati** untuk `US`/`ECG`; `PX` & `CT` tetap di-watermark.
- Modality study diambil dari seri (`StudyService::attachModalities()`), bukan `MainDicomTags` study.
- Study bisa **tanpa AccessionNumber** → `findOneByKey()` (acc → ID Orthanc → UID → No. RM/PatientID, No. RM = study terbaru pasien); dashboard memakai ID Orthanc.
- Semua request dicatat `AuditLogger` (`data/audit.log`, rotasi 5 MB); `GET /audit` hanya manager.
- Callback study baru: `tools/notify-studies.php` → `POST study.received` + HMAC `X-Bridge-Signature`, at-least-once (penerima wajib idempotent per `study_id`).
- Auto expertise: `src/OllamaExpertise.php` (`POST /studies/{key}/expertise`) — render PNG 1024px **tanpa watermark** → model vision Ollama LAN (`format=json`, **`think=false`**), hasil = draf wajib verifikasi dokter, disimpan `data/expertise/{key}.json`. Nonaktif kecuali `ollama_enabled=true`. Capability vision dibaca dari `/api/tags`, fallback `/api/show` untuk model aktif (mis. `medgemma:4b` di Ollama 0.33.x).

### Jangan

- ❌ `docker rm` container tanpa `deploy.sh`; ❌ edit `/tmp/orthanc.json` (hilang saat restart).
- ❌ Menjalankan cron host lama `/home/pacs/orthanc-sync.sh` bersamaan dengan `/etc/cron.d/pacs-pull` (tarikan dobel, `lock aktif`).
- ❌ Menyimpan kredensial/API key di repo, log, atau dokumentasi.
- ❌ Mengisi `CLIENT IP` di `setting.txt` dengan IP server.
- ❌ Menganggap JPG/PNG render sebagai citra diagnostik (lossy, 8-bit).
- ❌ Menambah dependency Composer untuk hal yang bisa dilakukan cURL.
- ❌ Menguji C-STORE gambar palsu ke PACS produksi tanpa izin + rencana hapus.

## 5. Perintah

```powershell
php tools/agent-map.php                 # peta kelas/method (hemat token)
php tools/agent-map.php --routes        # daftar endpoint index.php
php tools/selftest.php                  # 8 pass (buat lalu hapus entry uji)
php tools/test-api-key.php http://127.0.0.1:8081 <API_KEY>
php tools/test-order-flow.php http://127.0.0.1:8081 <API_KEY>     # 8 pass
php tools/test-users.php http://127.0.0.1:8081 admin admin        # 19 pass
php tools/test-expertise.php http://127.0.0.1:8081 <API_KEY>     # 7 pass (butuh Ollama + ollama_enabled)
php tools/test-ci-integration.php       # 9 pass (12 pass bila env PACS_BRIDGE_TEST_* diisi)
php -S 0.0.0.0:8081 -t public public/router.php      # dev: http://127.0.0.1:8081/ (admin/admin)
php tools/pull-santesrv1.php --dry-run               # tarikan SANTESRV1
php tools/notify-studies.php --latest --dry-run      # pratinjau callback
Get-ChildItem -Recurse -Filter *.php | ForEach-Object { php -l $_.FullName }
python dicom-probe.py 10.4.0.10 4242 ORTHANC <AET_ALAT>

# deploy live 10.4.0.10 (password JANGAN disimpan di repo; isi <PASS> saat menjalankan)
tar -czf %TEMP%\pacs-bridge-deploy.tar.gz src public tools integrations postman docs deploy setting.txt Dockerfile .dockerignore AGENTS.md API.md PACS-ORTHANC.md
pscp -pw <PASS> %TEMP%\pacs-bridge-deploy.tar.gz pacs@10.4.0.10:/tmp/pacs-bridge-deploy.tar.gz
plink -pw <PASS> pacs@10.4.0.10 "echo '<PASS>' | sudo -S -v && sudo tar xzf /tmp/pacs-bridge-deploy.tar.gz -C /opt/pacs-bridge && sudo bash /opt/pacs-bridge/deploy/deploy.sh /tmp/pacs-bridge-deploy.tar.gz"
```

Deploy, rollback, cron, dan verifikasi versi: `deploy/README.md` + `docs/REF-DEPLOY.md`.
Di Laragon: docroot → folder `public/`.

### Deploy Rust (`pacs-bridge-rust`) — build DI SERVER

Laptop Windows ini **tidak bisa** `docker build` (tanpa Docker/WSL) dan `cargo` MSVC gagal link
(tanpa Windows SDK `kernel32.lib`); untuk cek lokal pakai toolchain GNU:
`cargo +stable-x86_64-pc-windows-gnu test`. Deploy cukup satu perintah (paket → upload →
`deploy-rust.sh` di background → poll log → verifikasi → bersih-bersih):

```powershell
powershell -File pacs-bridge-rust\deploy\deploy-from-windows.ps1 -Password <PASS>
```

Kalau menjalankan manual dengan `plink`: jangan potong keluarannya (`Select-Object -First`) dan
jangan kirim command inline ber-quote banyak — output terputus **membunuh build di tengah**, dan
PowerShell merusak kutip ganda. Upload skrip `.sh` lewat `pscp` lalu jalankan `sed -i 's/\r$//'`
(CRLF dari Windows = `set: invalid option`) dan bungkus dengan `nohup … > /tmp/deploy-rust.log
2>&1; echo "EXIT=$?" > /tmp/deploy-rust.done`. Skrip `.ps1` di repo harus **ASCII** — PowerShell
5.1 membaca UTF-8 tanpa BOM sebagai ANSI (em dash `—` bikin parser error).

## 6. Validasi setelah perubahan

1. `php -l` bersih untuk file yang diubah.
2. Inti/SDK → `php tools/selftest.php` **8 pass**; order/status/audit → `tools/test-order-flow.php` **8 pass**.
3. Auth/user → `tools/test-users.php` **19 pass**; integrasi CI → `tools/test-ci-integration.php` **9 pass**.
4. Auto expertise/Ollama → `tools/test-expertise.php <baseUrl> <API_KEY>` **7 pass** (draf dihapus otomatis).
5. Endpoint: `/health` 200, `/studies/{acc}/jpg` → `image/jpeg`, `/audit` tanpa sesi `401 UNAUTHORIZED`.
6. Tidak meninggalkan order/user/draf uji — order uji selalu dihapus. Detail: `docs/REF-OPERASIONAL.md` §8.

## 7. Konvensi & keamanan

- PHP **8.2+**, `declare(strict_types=1)`, namespace `Simrs\Pacs`, tanpa framework/Composer; ekstensi `curl`, `json`, `mbstring` (+`gd` untuk watermark).
- Docblock tipe array untuk method publik; error: `OrthancException` (kode HTTP) / `InvalidArgumentException` (validasi).
- Nama variabel & komentar **Bahasa Indonesia**; adapter CI hanya mapping (logika tetap di `src/`).
- REST Orthanc **tanpa autentikasi** & `RemoteAccessAllowed = true` → batasi LAN/VPN, pakai `PACS_BRIDGE_KEY` + HTTPS bila lintas jaringan.
- Endpoint menampilkan data pasien; otorisasi level aplikasi tetap di SIMRS.

## 8. Rujukan (baca sesuai kebutuhan)

| Topik | File |
|---|---|
| Peta file lengkap & fakta server/alat | `docs/REF-LINGKUNGAN.md` |
| Endpoint REST, library, API key, peran user | `docs/REF-API.md` |
| Dashboard (UI, tab modalitas, daftar alat ke Orthanc) | `docs/REF-DASHBOARD.md` |
| Postman, tarikan `SANTESRV1`, callback, perintah, checklist | `docs/REF-OPERASIONAL.md` |
| Integrasi CodeIgniter CI3/CI4 | `docs/REF-CI.md`, `integrations/codeigniter/README.md` |
| Deploy ke `10.4.0.10` | `docs/REF-DEPLOY.md`, `deploy/README.md` |
| Deploy Rust dari Windows (build di server, jebakan plink/CRLF) | `pacs-bridge-rust/deploy/deploy-from-windows.ps1`, `pacs-bridge-rust/README.md` §Migrasi |
| Referensi REST API lengkap | `API.md` |
| Temuan/quirk server PACS | `PACS-ORTHANC.md` |
| Dokumentasi API key untuk tim SIMRS | `docs/API-KEY-SIMRS.pdf` (sumber `.html`) |
| Rust SATUSEHAT E-Resume/Composition & Encounter (diagram, aturan 3 hari, prioritas SIMRS) | `pacs-bridge-rust/README.md`, `pacs-bridge-rust/docs/SATUSEHAT-ERESUME.md`, `pacs-bridge-rust/docs/satusehat-encounter-flow.svg` |

## 9. Jebakan yang sering bikin salah simpul

- **C-ECHO gagal ≠ bridge rusak** — `Host` `LEAD_CLIENT` masih `10.4.0.10:11112` (dicom-router) → `DUL Association Rejected`; alat DX hanya SCU (tanpa listener DICOM). Detail: `docs/REF-LINGKUNGAN.md` §3. MWL/C-STORE normal.
- **Jangan menebak AET/port alat** — uji dengan `dicom-probe.py` (`AC` benar, `RJ 0x03/0x07` salah); jangan isi IP server sebagai IP alat.
- **Model Ollama tak ikut deploy** — `ollama_model` ada di `data/settings.json` (runtime, di luar paket); ubah via dashboard → Auto Expertise atau edit di server.
- **`/api/tags` bisa tak lengkap** — Ollama 0.33.x tak menyebut `vision` untuk `medgemma:4b`; `status()` fallback ke `/api/show`. Cek `/ollama/status` dulu.
- **ZIP study CT besar** — `/studies/{key}/zip` **dialirkan** (`streamArchive()`, memori ±2 MB) dan `/zip-jpg` memakai `set_time_limit(0)`; jangan kembalikan ke `archiveStudy()`/`respondBinary()` (arsip CT >100 MB → `memory_limit` 128 MB habis, ZIP JPG >30 detik → fatal).
- **Semua fitur = REST API** — dashboard `api()` + sesi, SIMRS `BridgeApiClient` + `X-API-Key`; worker cron pakai SDK langsung (jangan bikin endpoint baru).
- **Verifikasi live** — versi dari `<meta name="bridge-version">` di `/dashboard`; `/audit` tanpa sesi harus `401 UNAUTHORIZED`.
- **Deploy Rust jangan dipotong** — build `docker build` berjalan di server; menjalankan `plink` lalu memotong output (`Select-Object -First`) atau membiarkan sesi timeout akan membunuh build. Jalankan background + poll `/tmp/deploy-rust.done` (helper: `pacs-bridge-rust/deploy/deploy-from-windows.ps1`).
- **Prioritas config** — env `PACS_*` > `setting.txt` > `data/settings.json`; cek nilai efektif dengan `Config::load()`.
- **Dokumentasi ikut berubah** — fitur baru → `README.md` §Fitur + `API.md`/`docs/REF-API.md`; `API-KEY-SIMRS.html` berubah → cetak ulang PDF.
- **Data uji wajib bersih** — order/user/draf expertise uji dihapus; kalau user minta "nanti", catat di jawaban akhir.
- **Kredensial** — jangan simpan token/password di repo, log, atau `.git/config`; token yang tampil di chat → minta user rotate.
- **Encounter SATUSEHAT dari RIS** — jangan buat dobel: cek `simrs_find_encounter` dulu, pakai ID yang sudah ada; RIS hanya membuat Encounter baru bila tgl keluar E-Resume **> 3 hari** (`deferred` bila belum). Urutan wajib: `POST Encounter in-progress` → `POST Condition` → `PUT Encounter finished`. Diagram & detail: `pacs-bridge-rust/docs/SATUSEHAT-ERESUME.md`.
- **Patient IHS SATUSEHAT** — cache lokal `data/patient-ihs-cache.json` per No. RM → `GET /Patient` by NIK (`nik-ibu` + `birthdate` untuk bayi) → fallback `POST /Patient` Create by NIK/nik-ibu. Status gagal dibedakan `INVALID_NIK`, `INCOMPLETE_DEMOGRAPHICS`, `NIK_NOT_FOUND_MPI` (jangan retry otomatis), `RETRY_ERROR` (boleh retry); kode wilayah Kemendagri di-resolve dari SIMRS `satusehat/serverside_*`, form bayi via `registrasi_v2/addpasienedit_bayilahir`.
