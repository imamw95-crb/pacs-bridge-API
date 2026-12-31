# PACS Bridge (Laravel for Rust)

Tulis ulang (rewrite) bridge SIMRS ↔ Orthanc dari PHP native ke **Laravel for Rust**.
Perilaku REST API, format JSON, nama berkas, dan aturan MWL/study dijaga sama dengan
implementasi PHP di root repo (`src/`, `public/index.php`).

## Daftar Isi

- [Peta PHP → Rust](#peta-php-rust)
- [Prasyarat](#prasyarat)
- [Build & jalankan](#build-jalankan)
- [Konfigurasi](#konfigurasi)
- [SatuSehat → DICOM Router Kemenkes](#satusehat-dicom-router-kemenkes)
- [Prognas - Register Pasien TB (SITB)](#prognas-register-pasien-tb-sitb)
- [E-Resume — Resume Medis Rawat Inap (Composition)](#eresume-resume-medis-rawat-inap-composition)
- [Imunisasi — Pengeluaran Vaksin (Immunization)](#imunisasi-pengeluaran-vaksin-immunization)
- [Obat E-Resume (Medication sample)](#obat-eresume-medication-sample)
- [Instruksi Gizi — Transaksi Gizi Ranap (NutritionOrder)](#instruksi-gizi-transaksi-gizi-ranap-nutritionorder)
- [ServiceRequest Radiologi (untuk ImagingStudy / DICOM Router)](#servicerequest-radiologi-untuk-imagingstudy-dicom-router)
- [Peran & alur pengiriman SatuSehat](#peran--alur-pengiriman-satusehat)
- [Log Kirim SatuSehat (dashboard)](#log-kirim-satusehat-dashboard)
- [MCP server log SATUSEHAT (untuk AI, hemat token)](#mcp-server-log-satusehat-untuk-ai-hemat-token)
- [Perintah konsol](#perintah-konsol)
- [Performa (diukur, bukan klaim)](#performa-diukur-bukan-klaim)
- [Migrasi produksi ke `10.4.0.10` (ganti PHP, API & data tetap)](#migrasi-produksi-ke-104010-ganti-php-api-data-tetap)
- [Perbedaan yang disengaja](#perbedaan-yang-disengaja)
- [Verifikasi yang sudah dijalankan](#verifikasi-yang-sudah-dijalankan)

## Peta PHP → Rust

| PHP | Rust | Isi |
|---|---|---|
| `src/Config.php` | `src/pacs/config.rs` | `setting.txt` → `data/settings.json` → env `PACS_*` |
| — | `src/pacs/satusehat.rs` | monitoring SatuSehat SIMRS → C-STORE study ke DCMROUTER Kemenkes |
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

## SatuSehat → DICOM Router Kemenkes

Mengirim study Orthanc ke **DICOM Router Kemenkes** (modality `DCMROUTER`, `10.4.0.10:11112`)
untuk pasien yang encounter-nya sudah **terkirim** ke SatuSehat. Data diambil dari halaman
monitoring SIMRS V2 `it#satu_sehat/interoperabilitas/monitoring`
(`/simrs/index.php/satu_sehat/interoperabilitas/ambil_dt_monitoring`, 17 kolom, "Tanggal Reg."
berisi jam `dd/mm/yyyy HH:MM`; fallback `/simrs/index.php/satusehat/listener_monitoring_data/`
bila rute V2 belum ada; login form `/simrs/index.php/home/do_login`), bukan dari API SatuSehat
langsung — router Kemenkes yang mengunggah DICOM/ImagingStudy.

Alur:

1. Login ke SIMRS lalu tarik semua halaman monitoring status `Terkirim` (punya `id_encounter`)
   untuk **Rajal + Ranap** (100 baris/halaman, offset maju per baris mentah), rentang hari ke
   belakang (default 7 hari); jam pada Tanggal Reg. dipotong sehingga tanggal tetap `dd/mm/yyyy`.
2. Cocokkan ke study Orthanc: `PatientID` = **No. RM** dan `StudyDate` = **tanggal registrasi**
   (`dd/mm/yyyy` → `yyyymmdd`).
3. Study tanpa `AccessionNumber` dilewati (router memakai AccessionNumber untuk mencari
   `ServiceRequest` SatuSehat). Bila Client ID/Secret API SatuSehat diisi, bridge mengecek
   `ServiceRequest?identifier=<AccessionNumber>` dulu — study yang belum punya ServiceRequest
   dilewati (`tanpa_servicerequest`) dan tidak ditandai terkirim.
4. Study yang belum pernah dikirim di-C-STORE lewat Orthanc
   (`POST /modalities/{AET}/store`, dengan retry singkat bila router menolak asosiasi) dan
   dicatat di `data/satusehat-sent.json` agar tidak dobel.

Konfigurasi di **Pengaturan → SatuSehat** (disimpan di `data/settings.json`, tidak ikut repo;
env `PACS_*` tetap prioritas):

| Field / env | Default | Keterangan |
|---|---|---|
| `simrs_url` / `PACS_SIMRS_URL` | `http://10.4.0.22/simrs/index.php` | URL `index.php` SIMRS |
| `simrs_user`, `simrs_password` / `PACS_SIMRS_USER`, `PACS_SIMRS_PASS` | — | login monitoring SIMRS |
| `dcmrouter_aet` / `PACS_DCMROUTER_AET` | `DCMROUTER` | AE Title router di Orthanc |
| `satusehat_client_id`, `satusehat_client_secret` / `PACS_SATUSEHAT_CLIENT_ID`, `PACS_SATUSEHAT_CLIENT_SECRET` | — | opsional; cek `ServiceRequest` SatuSehat sebelum kirim |
| `satusehat_days` / `PACS_SATUSEHAT_DAYS` | `7` | rentang hari ke belakang (1–30) |
| `satusehat_enabled` / `PACS_SATUSEHAT_ENABLED` | `false` | saklar cron otomatis |

REST (hanya sesi login manager):

| Method | Path | Fungsi |
|---|---|---|
| `GET` | `/satusehat/candidates?days=7` | encounter terkirim + study yang cocok (status siap/terkirim/dilewati) |
| `POST` | `/satusehat/send` | kirim study (`study_ids` opsional, `dry_run`, `limit`, `timeout`) |
| `GET` | `/satusehat/encounters/unsent?days=7&jenis=&eselon=` | kunjungan SIMRS belum punya ID Encounter (sumber tombol Kirim Ulang Monitoring V2) |
| `POST` | `/satusehat/encounters/resend` | kirim ulang Encounter via bundle SIMRS (`regnos` opsional, `days`/`from`+`to`, `jenis`, `eselon`, `limit`, `delay_ms`, `dry_run`) |
| `GET` | `/satusehat/resources/unsent?days=7&jenis=&eselon=&tipe=` | kunjungan dengan resource belum terkirim/gagal per tab resource Monitoring V2 |
| `POST` | `/satusehat/resources/resend` | kirim ulang resource (`items` opsional, `tipe`, `days`/`from`+`to`, `jenis`, `eselon`, `limit`, `delay_ms`, `dry_run`, `buat_encounter`) |
| `POST` | `/satusehat/resources/generate` | tombol **Generate Data**: siapkan baris lokal `tra_*_satusehat` (`tipe`, `mode`=baru/semua, `days`/`from`+`to`, `jenis`, `eselon`, `limit`, `delay_ms`, `dry_run`) |

**Kirim ulang Encounter belum terkirim** (kadang job SIMRS tidak mengirim ke SATUSEHAT):
bridge memakai mekanisme resmi SIMRS yang sama dengan tombol **Kirim Ulang** di halaman
Monitoring V2 — `POST /simrs/index.php/satu_sehat/interoperabilitas/ambil_regno_belum_terkirim`
(daftar regno) lalu `POST /simrs/index.php/satusehat/encounter_bundle/{regno}` per kunjungan
(SIMRS menyusun bundle Encounter+diagnosa+tindakan+lab+radiologi lalu mengirim ke SATUSEHAT,
timeout 180 dtk per regno, jeda default 1 dtk, batas default 25/eksekusi). Hasil
`Bundle` `transaction-response` = terkirim (ID Encounter di `entry[].response.resourceID`),
array `[kode, judul, pesan]`/`OperationOutcome` = gagal, "sudah selesai" = sudah terkirim
sebelumnya. Tersedia di dashboard (Integrasi SatuSehat → DICOM Router → kartu **Kirim Ulang
Encounter**), CLI `pacs:resend-encounters [--days 7] [--from dd/mm/yyyy --to dd/mm/yyyy]
[--jenis Y|N] [--eselon bpjs|non] [--limit 25] [--delay-ms 1000] [--regno A,B] [--dry-run]`,
dan REST. Audit: `satusehat.resend_encounter`.

**Jendela tanggal kirim ulang (Encounter, Resource, Generate)**: tanpa `--from/--to` rentangnya
`--days N` hari penuh yang **sudah lewat** dan berakhir **kemarin** (`--days 7` = H-7 s.d. H-1) —
kunjungan **hari H tidak dikirim** karena data kunjungan yang masih berjalan (status/period,
diagnosa, obat) belum lengkap dan bundle-nya ditolak SATUSEHAT; minimal data 24 jam sebelumnya
yang diproses. Worker cron `pacs:resend-encounters` dan `pacs:resend-resources` memakai
`--days 30` (H-30 s.d. H-1) supaya kunjungan lama yang belum terkirim ikut terkirim ulang;
`pacs:generate-resources` tetap `--days 7` karena `ambil_kunjungan_generate` untuk 30 hari
melewati timeout 30 dtk SIMRS (gagal senyap di cron). Tanpa `--days` CLI memakai
`satusehat_days` di Pengaturan (default 7). Rentang eksplisit `--from ... --to ...` dan
pilihan manual (`--regno`/`items`) tetap boleh menyertakan hari ini.

**Kirim ulang semua resource (tab Monitoring V2)**: selain Encounter, halaman Monitoring V2
punya 12 tab resource — Encounter, Condition, Observation, Procedure, AllergyIntolerance,
ServiceRequest, Specimen, ImagingStudy, Composition, NutritionOrder, Immunization, dan Obat
(Medication/MedicationRequest/QuestionnaireResponse/MedicationDispense). Bridge memakai
endpoint SIMRS yang sama: `POST /simrs/index.php/satu_sehat/interoperabilitas/ambil_kunjungan_kirim_ulang`
(`tipe`, `tgl_awal`, `tgl_akhir`, `jenis`, `eselon`) → per kunjungan
`POST /satusehat/kirim_encounter/{regno}` bila `id_encounter` kosong (gagal = langkah resource
dihentikan), lalu `POST /satusehat/kirim_resource/{regno}/{tipe}` atau
`POST /satusehat/kirim_obat/{regno}` untuk tab Obat. Respons legacy `[kode, judul, pesan,
catatan[]]`: `200` = terkirim, judul `Peringatan` = tidak fatal (`warning`), lainnya gagal.
Tersedia di dashboard (kartu **Kirim Ulang Resource**), CLI
`pacs:resend-resources [--days 7] [--tipe Condition|Obat|...] [--limit 25] [--delay-ms 1000]
[--regno A,B --tipe X] [--buat-encounter] [--dry-run]`, dan REST. Eksekusi otomatis (cron)
hanya mengirim resource untuk kunjungan yang `id_encounter`-nya sudah ada — kunjungan yang
Encounter-nya belum terkirim dilewati (`deferred_no_encounter`) dan ditangani
`pacs:resend-encounters` (bundle), jadi satu regno tidak dikirim dua jalur. Pilihan manual
(`items`/`--regno`/`--buat-encounter`/dashboard) tetap memakai alur halaman Monitoring V2
(`kirim_encounter` dulu bila perlu). Antrian diambil bergiliran antar tipe (bukan per tipe
berurutan) dan baris yang Encounter-nya sudah ada didahulukan. Anti-loop: state
`data/resend-resources-state.json` per `TIPE|REGNO` (+ kunci `ENC|REGNO` bila langkah
Encounter gagal, sehingga semua tipe untuk regno itu ikut cooldown) memakai backoff yang sama
dengan resend Encounter; regno yang sedang cooldown di state resend Encounter juga dilewati.
Audit: `satusehat.resend_resource`.

**Generate Data (tab resource Monitoring V2)**: tombol **Generate Data** di halaman itu hanya
menyiapkan baris lokal `tra_*_satusehat` (tanpa kirim) supaya bisa dikirim ulang. Bridge
memakai endpoint yang sama: `POST /simrs/index.php/satu_sehat/interoperabilitas/ambil_kunjungan_generate`
(`tipe`, `tgl_awal`, `tgl_akhir`, `jenis`, `eselon`, `mode`=`baru`|`semua`) → per kunjungan
`POST /satusehat/generate_encounter_lokal/{regno}` (Encounter),
`POST /satusehat/kirim_obat/{regno}/simpan` (Obat), atau
`POST /satusehat/generate_resource/{regno}/{tipe}`. Tiga tab — **ImagingStudy, NutritionOrder,
Immunization** — tidak punya Generate Data di SIMRS (`generate_resource` membalas "Tipe resource
tidak dikenal"); ketiganya disiapkan worker masing-masing (`pacs:sync-radiologi`,
`pacs:sync-gizi`, `pacs:sync-immunization`), jadi worker generate melewatinya (9 tab supaya).
Tersedia di dashboard (tombol
**⚙ Generate data** di kartu Kirim Ulang Resource), CLI
`pacs:generate-resources [--days 7] [--tipe Condition|Obat|...] [--mode baru|semua]
[--limit 25] [--delay-ms 1000] [--regno A,B --tipe X] [--dry-run]`, dan REST. Cron menit
`:12,:27,:42,:57` (setelah `pacs:resend-resources`), anti-loop di
`data/generate-resources-state.json` (kunci `TIPE|REGNO`, backoff sama), antrian bergiliran
antar tipe. Audit: `satusehat.generate_resource`.

Tombol **Integrasi SatuSehat** di header dashboard membuka halaman terpisah
`/integrasi-satusehat` (hanya manager) dengan tab **DICOM Router** dan **Prognas TB**.

## Prognas - Register Pasien TB (SITB)

Modul register pasien TB + integrasi **EpisodeOfCare** SATUSEHAT di halaman
**Integrasi SatuSehat → Prognas TB** (hanya manager). Data register disimpan di
`data/prognas-tb.json` (tidak ikut repo); tidak memerlukan akses database SIMRS:

- **Encounter & IHS ID** diambil dari endpoint monitoring SIMRS yang sama dengan halaman
  `it#satu_sehat/interoperabilitas/monitoring` (`home/do_login` +
  `satu_sehat/interoperabilitas/ambil_dt_monitoring`, fallback `satusehat/listener_monitoring_data/`)
  berdasarkan No. RM / Regno / tanggal registrasi.
- **Condition ICD-10 TB (A15–A19)** dicari di SATUSEHAT lewat
  `GET /fhir-r4/v1/Condition?encounter=Encounter/{id}` (fallback `subject=Patient/{ihs}`).
- **EpisodeOfCare** dikirim `POST` bila `satusehat_episode_of_care_id` kosong dan `PUT` bila sudah
  ada:
  - `identifier` = No. Reg SITB (`http://sys-ids.kemkes.go.id/episode-of-care/{org_id}`)
  - `status` = `active | on-hold | finished | cancelled`
  - `type` = `TB-SO` (Tuberkulosis Sensitif Obat), system
    `http://terminology.kemkes.go.id/CodeSystem/episodeofcare-type`
    (validator SATUSEHAT menolak `https://`, Rule 10110)
  - `diagnosis[0].condition.reference` = `Condition/{id}`
  - `patient.reference` = `Patient/{IHS ID}`
  - `period.start` = tanggal registrasi (`YYYY-MM-DDT00:00:00+07:00`), `period.end` = tanggal selesai bila `finished`/`cancelled`
  - setelah EpisodeOfCare tersimpan, `PUT Encounter` menambahkan
    `Encounter.episodeOfCare = EpisodeOfCare/{id}` (alur resmi SATUSEHAT TB)
- Field tersimpan: `satusehat_episode_of_care_id`, `satusehat_sync_status`
  (`pending|syncing|synced|error`), `satusehat_sync_message`, `satusehat_synced_at`, plus `logs` per
  registrasi.
- Isi **Organization ID SatuSehat** (`satusehat_org_id` / `PACS_SATUSEHAT_ORG_ID`) di Pengaturan →
  SatuSehat (mis. `100149111`).
- **Otomatis**: cron `/etc/cron.d/pacs-prognas` menjalankan `pacs:sync-prognas-tb` setiap hari
  (02:00) — menarik Register Pasien TB dari halaman SIMRS `rm_report/register_pasientb` untuk 7 hari
  terakhir, membuat record baru di `data/prognas-tb.json`, lalu mengirim/memperbarui `EpisodeOfCare`.
  Jalankan manual: `pacs:sync-prognas-tb --dry-run` / `--days 7` / `--limit 10` / `--force`.
  Tautkan ulang Encounter yang sudah punya EpisodeOfCare:
  `pacs:sync-prognas-tb --link-encounters --limit 0`.

Endpoint (sesi login manager):

| Method | Path | Fungsi |
|---|---|---|
| `GET` | `/prognas-tb/registrations` | daftar + filter (`tgl_awal`, `tgl_akhir`, `jenis_layanan`, `status_sync`, `search`) |
| `GET` | `/prognas-tb/registrations/{id}` | detail pengobatan + log sync |
| `POST` / `PUT` | `/prognas-tb/registrations[/{id}]` | tambah / edit registrasi TB & status episode |
| `POST` | `/prognas-tb/registrations/{id}/ktp` | edit cepat No. KTP/NIK |
| `POST` | `/prognas-tb/registrations/{id}/antihiv` | edit cepat status ANTI HIV |
| `POST` | `/prognas-tb/registrations/{id}/sync` | kirim/perbarui `EpisodeOfCare` ke SATUSEHAT |
| `GET` | `/prognas-tb/monitoring?tanggal=&jenis=&q=` | cari pasien/encounter dari monitoring SIMRS |
| `GET` | `/prognas-tb/export` | unduh Excel sesuai filter aktif |

## E-Resume — Resume Medis Rawat Inap (Composition)

Modul tarik **E-Resume Rawat Inap** dari SIMRS (`e_rekammedik/tra_e_rekammedik`) dan
sinkronisasi resource **Composition** (Resume Medis / Ringkasan Pulang) ke SATUSEHAT di
halaman **Integrasi SatuSehat → E-Resume (Composition)** (hanya manager). Data disimpan di
`data/e-resume.json` (tidak ikut repo).

- **Fetch SIMRS**: login sesi SIMRS (`home/do_login`), lalu `POST
  e_rekammedik/listener_lap_resume_ranap/` untuk daftar sesuai rentang tanggal. Kolom yang
  diambil: `Regno`, No. RM, nama pasien, dokter DPJP, tempat tidur/unit, tanggal masuk, tanggal
  keluar, status TTD (`Sudah`/`Belum`), tanggal verifikasi, dan diagnosa (ICD-10).
- **Detail E-Resume**: diambil saat tombol detail/expand diklik atau otomatis sebelum sinkron
  (`POST e_rekammedik/addtraresume_ranapedit`) — riwayat penyakit, komorbid, indikasi,
  pemeriksaan fisik, pemeriksaan penunjang, diagnosa utama/sekunder + kode ICD-10, tindakan,
  kondisi/alasan pulang, instruksi, diet, alergi, tanda vital, dan tindak lanjut. **Data obat
  belum dipetakan** (dilewati).
- **Composition SATUSEHAT**:
  - `status` = `final` bila TTD sudah terverifikasi, selain itu `preliminary`;
    `extension DocumentStatus` (`statusCode` + `statusTime`) mengikuti status yang sama.
  - `type` = LOINC `34105-7` (Hospital Discharge summary) dan `category` = LOINC
    `LP173421-1` (Report); `meta.profile` =
    `https://fhir.kemkes.go.id/r4/StructureDefinition/Composition`; `date` dikirim UTC
    (`+00:00`) sesuai ketentuan SATUSEHAT.
  - `subject` = `Patient/{IHS}` dan `encounter` = `Encounter/{id}` dicocokkan dari monitoring
    SATUSEHAT SIMRS (sama seperti Prognas TB); `author` = `Practitioner/{IHS}` dicocokkan
    berdasarkan nama DPJP dari daftar `GET /fhir-r4/v1/PractitionerRole?organization=`.
    Panggilan API SATUSEHAT memakai `curl` sistem (endpoint SATUSEHAT menutup handshake
    rustls tanpa `close_notify`; Dockerfile produksi sudah memasang `curl`).
  - `section` mengikuti pemetaan playbook rawat inap: `Anamnesis` (`TK000003`), `Pemeriksaan
    Fisik` (`TK000007`), `Pemeriksaan Penunjang` (`TK000009`), `Diagnosis` (`TK000004`, sub
    `78375-3` + referensi `Condition/{id}`), `Tindakan/Prosedur Medis` (`TK000005`), kondisi
    saat meninggalkan RS (`10184-0`), rencana tindak lanjut (`8653-8`), dan diet (`42344-2`).
    `Condition/{id}` dicocokkan berdasarkan kode ICD-10 dari `GET /fhir-r4/v1/Condition?encounter=`.
  - `POST /fhir-r4/v1/Composition` bila belum pernah sync, `PUT /fhir-r4/v1/Composition/{id}`
    bila `satusehat_composition_id` sudah ada.
- **Buat Encounter dari SIMRS** (tombol **Buat Encounter** / **Buat Encounter (Batch)**):
  untuk E-Resume yang belum punya Encounter SATUSEHAT, RIS mengambil NIK pasien dari
  `registrasi_v2/listener_dt_mas_pasien` + `registrasi_v2/addpasienedit` lalu lookup
  `Patient` SATUSEHAT by NIK, dan unit registrasi dari `registrasi_v2/listener_dt_mas_reg`
  untuk menentukan class/location (`RANAP` → `IMP`/Gedung Rawat Inap, `IGD` → `EMER`/Gedung
  IGD, lainnya → `AMB`/Gedung Rawat Jalan; Location mengikuti Master Data SatuSehat SIMRS).
  Alur validator SATUSEHAT: `POST Encounter` status `in-progress` → `POST Condition` untuk
  tiap ICD-10 → `PUT Encounter` status `finished` dengan diagnosis + periode
  `tgl_masuk`–`tgl_keluar`. Encounter yang sudah ada (monitoring SIMRS atau identifier
  `regno`) dipakai ulang; **prioritas tetap Encounter buatan SIMRS**. Pembuatan Encounter
  oleh RIS ditunda bila tanggal keluar belum lebih dari **3 hari** (memberi waktu SIMRS
  mengirim Encounter sendiri); NIK pasien juga dipakai untuk lookup IHS ID pasien bila
  belum tersimpan.
- **Resource tambahan (non-obat)** ikut dikirim setelah `Composition` berhasil:
  `AllergyIntolerance` (dari teks alergi), `ClinicalImpression` (ringkasan klinis &
  prognosis/kondisi pulang), `CarePlan` (instruksi pulang, kontrol, diet), `Procedure`
  (tindakan `icd9_tp`, dicek duplikat per encounter), dan `Observation` tanda vital
  (LOINC 8480-6/8462-4/8867-4/9279-1/8310-5/29463-7, dicek duplikat per encounter).
  `QuestionnaireResponse` (dari PDF **Kajian Awal Rawat Inap** SIMRS; teks PDF diekstrak
  dengan crate `pdf-extract` lalu tiap bagian bernomor dijadikan `item`). `AllergyIntolerance`
  untuk teks “Tidak ada alergi” dikirim sebagai SNOMED `716186003` (*No known allergy*).
  Kegagalan salah satu resource tambahan tidak membatalkan Composition dan dicatat di
  `satusehat_extra_status` / `satusehat_extra_message`.
- Field tersimpan: `satusehat_composition_id`, `satusehat_composition_status`,
  `satusehat_patient_id`, `satusehat_encounter_id`, `satusehat_practitioner_id`,
  `satusehat_condition_ids`, `satusehat_sync_status` (`pending|syncing|synced|error`),
  `satusehat_sync_message`, `satusehat_synced_at`, `satusehat_allergy_ids`,
  `satusehat_clinical_impression_id`, `satusehat_careplan_id`, `satusehat_procedure_ids`,
  `satusehat_observation_ids`, `satusehat_questionnaire_response_id`,
  `satusehat_extra_status`, `satusehat_extra_message`, `satusehat_extra_synced_at`, plus
  `logs` per E-Resume.
- **Otomatis**: `pacs:sync-e-resume --days 7` (butuh `satusehat_enabled=true` atau `--force`;
  `--dry-run` melihat rencana; `--limit` membatasi jumlah). Tidak dipasang cron bawaan agar
  sinkronisasi `preliminary` tetap lewat persetujuan petugas.

Endpoint (sesi login manager):

| Method | Path | Fungsi |
|---|---|---|
| `GET` | `/e-resume` | daftar + filter (`tgl_awal`, `tgl_akhir`, `status_sync`, `ttd`, `search`) |
| `POST` | `/e-resume/fetch` | tarik daftar E-Resume dari SIMRS (`tgl_awal`, `tgl_akhir`, opsional `with_detail`) |
| `GET` | `/e-resume/{id}` | detail record + log sinkron |
| `POST` | `/e-resume/{id}/detail` | ambil/segarkan detail E-Resume dari SIMRS |
| `POST` | `/e-resume/{id}/create-encounter` | buat Encounter SATUSEHAT dari pasien/registrasi SIMRS (`dry_run` opsional) |
| `POST` | `/e-resume/create-encounters` | buat Encounter batch (`ids`, `limit` default 10, `dry_run`) |
| `POST` | `/e-resume/{id}/sync` | kirim/perbarui `Composition` SATUSEHAT |
| `POST` | `/e-resume/sync` | sinkronisasi batch (`ids` opsional, `limit` opsional) |

### Diagram alur & catatan teknis E-Resume/Encounter

![Alur E-Resume → Encounter → Composition SATUSEHAT](docs/satusehat-encounter-flow.svg)

Detail lengkap (endpoint SIMRS, mapping Location, aturan 3 hari, error, checklist):
[docs/SATUSEHAT-ERESUME.md](docs/SATUSEHAT-ERESUME.md).

Ringkasan yang wajib diingat agen:

- Prioritaskan Encounter SIMRS: cek monitoring (`simrs_find_encounter`) sebelum membuat Encounter.
- Encounter baru RIS hanya bila tanggal keluar **> 3 hari**; jika belum → `deferred`.
- Reuse ID yang sudah tersimpan / cocok di SATUSEHAT; jangan buat dobel.
- Urutan SATUSEHAT: `POST Encounter (in-progress)` → `POST Condition` → `PUT Encounter (finished)`.
- CLI range + Encounter + kirim: `pacs:sync-e-resume --from=YYYY-MM-DD --to=YYYY-MM-DD --create-encounter --limit=25`.

## Imunisasi — Pengeluaran Vaksin (Immunization)

Modul tarik **Laporan Pengeluaran Vaksin** dari SIMRS
(`apotekreport/report_pengeluaranvaksin` → `export_pengeluaranvaksin?ta=...&tb=...`)
lalu sinkronisasi resource **Immunization** ke SATUSEHAT di halaman **Integrasi SatuSehat →
Imunisasi (Immunization)** (hanya manager). Data disimpan di `data/immunization.json`
(tidak ikut repo).

- **Fetch SIMRS**: login sesi SIMRS, unduh XLSX laporan, lalu parsing dengan crate
  `calamine`. Kolom: `RM`, `REGNO`, `NOTA`, `TANGGAL`, `PASIEN`, `TGLLAHIR`, `ALAMAT`,
  `OBAT` (nama vaksin), `KELOMPOK`, `JUMLAH`, `DOKTER`, `UNIT ASAL`, `PENANGGUNG`.
  Key unik = `REGNO|NOTA|OBAT` (satu patient/nota bisa punya beberapa vaksin).
- **Mapping KFA dari SATUSEHAT** (tidak ada kode KFA yang di-hardcode): saat fetch/sync,
  nama vaksin dicari ke API resmi
  `GET https://api-satusehat.kemkes.go.id/kfa-v2/products/all?product_type=MEDICATION&keyword=...`
  memakai token SATUSEHAT, lalu dipilih kandidat terbaik (`vaccineCode.coding.system` =
  `http://sys-ids.kemkes.go.id/kfa`). Mapping disimpan di `kfa_map` dan ditampilkan di UI;
  jika ambigu/salah, expand baris → pilih kandidat lain secara manual
  (`POST /immunization/{id}/kfa`).
- **Batch & Expire Date**: saat fetch, nama vaksin dicocokkan ke
  `farmasiorderreport/serverside_spfarmalkes`, lalu batch/ED diambil dari
  `farmasiorderreport/listener_dt_report_ed/` (`laporan_farmasied`). Dipilih batch
  FEFO yang fakturnya sudah masuk sebelum tanggal vaksinasi dan belum kedaluwarsa.
  Vaksin stok program Dinkes (mis. Polio, HB Uniject, Prevenar 13 Dinkes) tidak
  muncul di laporan pembelian sehingga lot/expiry tetap memakai default.
- **Immunization SATUSEHAT**: `status=completed`, `vaccineCode` dari kode KFA, `patient`
  (`IHS`), `encounter` (dicocokkan dari monitoring SIMRS untuk RANAP lalu RAJAL),
  `occurrenceDateTime` = tanggal laporan `T00:00:00+07:00`, `performer` = `Practitioner/{IHS}`
  (best-effort: bila nama dokter belum terdaftar di `PractitionerRole` organisasi, resource
  tetap dikirim tanpa `performer` dan dicatat di pesan sinkron), `reasonCode` SNOMED
  `33879002` (*Active immunization*), `protocolApplied[0].doseNumberPositiveInt=1`.
  Validator SATUSEHAT mewajibkan `lotNumber` dan `expirationDate` walau laporan SIMRS belum
  menyediakan batch/expiry; dipakai nilai default `TIDAK DIKETAHUI` dan `2099-12-31`
  (dapat diisi nanti bila data batch tersedia). `POST /fhir-r4/v1/Immunization` bila belum
  pernah sync, `PUT /fhir-r4/v1/Immunization/{id}` bila sudah ada ID.
- Field tersimpan: `satusehat_immunization_id`, `satusehat_immunization_status`,
  `satusehat_patient_id`, `satusehat_encounter_id`, `satusehat_practitioner_id`,
  `satusehat_kfa_code`, `satusehat_kfa_name`, `satusehat_kfa_brand`,
  `satusehat_kfa_type`, `satusehat_kfa_source`, `satusehat_sync_status`
  (`pending|syncing|synced|error`), `satusehat_sync_message`, `satusehat_synced_at`,
  `lot_number`, `expiration_date`, plus `logs` per baris.
- **Otomatis**: `pacs:sync-immunization --days 7` (butuh `satusehat_enabled=true` atau
  `--force`; `--dry-run`, `--limit`).

Endpoint (sesi login manager):

| Method | Path | Fungsi |
|---|---|---|
| `GET` | `/immunization` | daftar + filter (`tgl_awal`, `tgl_akhir`, `status_sync`, `kfa_status`, `search`) |
| `POST` | `/immunization/fetch` | tarik laporan vaksin SIMRS (`tgl_awal`, `tgl_akhir`) + resolve KFA |
| `GET` | `/immunization/kfa-search?q=` | cari kandidat kode KFA resmi di SATUSEHAT |
| `POST` | `/immunization/resolve-kfa` | resolve otomatis semua nama vaksin yang belum terpetakan |
| `GET` | `/immunization/{id}` | detail record + log sinkron |
| `POST` | `/immunization/{id}/kfa` | set mapping KFA manual (`kfa_code`, `kfa_name`, `kfa_brand`, `kfa_type`) |
| `POST` | `/immunization/{id}/sync` | kirim/perbarui `Immunization` SATUSEHAT |
| `POST` | `/immunization/sync` | sinkronisasi batch (`ids` opsional, `limit` opsional) |

## Obat E-Resume (Medication sample)

Mapping nama obat dari E-Resume SIMRS (`loadlistobat_resume` jenis `terapi`, `pulang`,
`rekon`) ke kode KFA resmi SATUSEHAT, lalu kirim sample resource
`Medication` + `MedicationRequest` + `MedicationDispense`. Data disimpan di
`data/medication.json` (tidak ikut repo).

- **Fetch obat**: `e_rekammedik/addtraresume_ranapedit` → ambil `id_reguniq` →
  `POST e_rekammedik/loadlistobat_resume` untuk jenis 1/2/3. Obat pulang menyimpan
  `jumlah`, `dosis`, `frekuensi`, `cara_pemberian`. Mapping KFA di-cache per nama obat
  (`kfa_map`) dan bisa diganti manual.
- **Payload sample yang lolos validator SATUSEHAT**:
  - `Medication`: `identifier` system `http://sys-ids.kemkes.go.id/medication/{org_id}`,
    extension `MedicationType` (`http://terminology.kemkes.go.id/CodeSystem/medication-type`,
    code `NC`), `code` KFA.
  - `MedicationRequest`: `status=active`, `intent=order`, `medicationReference` ke
    `Medication/{id}`, `subject`, `encounter`, `requester`, `authoredOn`,
    `substitution.allowedBoolean=true`, `dosageInstruction.text`, `identifier` system
    `http://sys-ids.kemkes.go.id/prescription/{org_id}`.
  - `MedicationDispense`: `status=completed`, `medicationReference`, `subject`,
    `context` Encounter, `performer.actor` Practitioner, `authorizingPrescription`,
    `whenHandedOver`, `substitution.wasSubstituted=false`, `identifier` system
    `http://sys-ids.kemkes.go.id/prescription/{org_id}`. `quantity` belum dikirim karena
    validator SATUSEHAT menolak kode UCUM tablet yang dicoba (`{tbl}`, `1`, dsb).
- **Sample sync** default `limit=1`; gunakan `ids` untuk memilih obat tertentu atau
  `limit=0` untuk semua obat dalam satu E-Resume. ID resource disimpan sehingga sync
  berikutnya memakai `PUT`.

Endpoint (sesi login manager):

| Method | Path | Fungsi |
|---|---|---|
| `GET` | `/e-resume/{id}/medications` | daftar obat E-Resume + status mapping KFA/sync |
| `POST` | `/e-resume/{id}/medications/fetch` | tarik obat E-Resume dari SIMRS + resolve KFA |
| `POST` | `/e-resume/{id}/medications/sync` | kirim/perbarui `Medication`, `MedicationRequest`, `MedicationDispense` (`ids`, `limit`, default 1) |
| `GET` | `/medications/kfa-search?q=` | cari kandidat KFA obat di SATUSEHAT |
| `POST` | `/medications/{id}/kfa` | set mapping KFA manual |

### Riwayat obat RM Digital (`MedicationStatement` sample)

Halaman RM Digital SIMRS (`dokter#rm_digital/transaksi_rm_digital`) menyimpan riwayat
pemberian obat per kunjungan: `rm_digital/listener_dt_mas_pasien` (cari `id_pasien` dari RM)
lalu `rm_digital/listener_dt_tra_resep/` (`cst_id_kunjungan` = Regno, `cst_id_pasien`).
Baris alat kesehatan (`MEDICAL DEVICES`) difilter; nama obat dibersihkan dari sufiks bentuk
sediaan lalu di-map ke KFA yang sama dengan obat E-Resume. Record disimpan di
`data/medication.json` dengan `source="rm_digital"`, `nota`, `effective_date`, dan
`dosis` (mis. `2 VIAL / 24 Jam`). Payload `MedicationStatement` yang lolos validator:
`status=completed`, `medicationCodeableConcept` KFA, `subject`, `context` Encounter,
`effectiveDateTime`/`dateAsserted` dari tanggal pemberian, `informationSource` Practitioner
E-Resume, dan `dosage[0].text`. ID disimpan di `satusehat_medication_statement_id`;
sync berikutnya memakai `PUT`.

| Method | Path | Fungsi |
|---|---|---|
| `POST` | `/e-resume/{id}/medication-statements/fetch` | tarik riwayat obat RM Digital + resolve KFA |
| `POST` | `/e-resume/{id}/medication-statements/sync` | kirim/perbarui `MedicationStatement` (`ids`, `limit`, default 1) |

- **Obat baru tanpa KFA**: fetch mencoba resolve otomatis + keyword cadangan; bila tetap
  tidak ketemu, record disimpan tanpa KFA dan sync berstatus `waiting_kfa`
  ("Menunggu KFA") — tidak dianggap gagal dan tidak dikirim sampai mapping manual diisi
  (`POST /medications/{id}/kfa`). Setelah mapping diisi, status kembali `pending` dan
  ikut sinkron otomatis berikutnya.
- **Ringkasan dashboard**: `GET /satusehat/summary` mengembalikan jumlah
  terkirim/gagal/menunggu per resource (`Composition`, resource tambahan E-Resume,
  `EpisodeOfCare`, `Immunization`, `Medication`, `MedicationRequest`,
  `MedicationDispense`, `MedicationStatement`, `ImagingStudy`) plus status KFA.
- **Master KFA lokal**: `POST /kfa/download` (tombol **⬇ Download KFA**) mengunduh seluruh
  produk `MEDICATION` dari KFA SATUSEHAT (±25.000 produk, 26 halaman) ke
  `data/kfa-master.json`; `POST /kfa/match` (tombol **Cocokkan Obat SIMRS**) mencocokkan
  nama obat SIMRS/E-Resume/RM Digital dengan master lokal tanpa panggil API per obat.
  Bisa juga via console `pacs:kfa-download`. Resolve KFA otomatis memakai master lokal
  lebih dulu bila tersedia, lalu fallback ke API KFA.
- **Otomatis**: cron `/etc/cron.d/pacs-satusehat` menjalankan semua worker —
  `pacs:send-satusehat` (DICOM Router/ImagingStudy) tiap 15 menit,
  `pacs:resend-encounters` (Kirim Ulang Encounter belum terkirim dari monitoring V2) tiap 15
  menit menit `:02,:17,:32,:47`, `pacs:resend-resources` (tab resource Monitoring V2) menit
  `:07,:22,:37,:52`, dan `pacs:generate-resources` (tombol **Generate Data**) menit
  `:12,:27,:42,:57` (ketiganya `--limit 25 --delay-ms 1000`, rentang berakhir kemarin — hari H
  tidak dikirim; Encounter/Resource `--days 30`, Generate `--days 7`) dijalankan lebih dulu
  sebelum worker resource, dan per jam:
  `pacs:sync-e-resume` (`:05`), `pacs:sync-prognas-tb` (`:10`), `pacs:sync-immunization`
  (`:15`), `pacs:sync-medication` (`:20`), `pacs:sync-hiv` (`:25`), `pacs:sync-gizi` (`:30`),
  `pacs:sync-radiologi` (`:35`); plus `pacs:sync-prognas-tb` harian 02:00
  (`/etc/cron.d/pacs-prognas`). Semua worker resource memakai **satu flock global**
  (`/tmp/pacs-satusehat-worker.lock`, `-w 1800`) sehingga berjalan berurutan, bukan paralel,
  dan dibatasi `--limit` per eksekusi.
- **Anti-loop Kirim Ulang Encounter**: hasil tiap regno disimpan di
  `data/resend-encounters-state.json`; regno yang baru gagal dilewati daftar otomatis
  (`skipped_cooldown`) dengan backoff — gagal sistem (token/timeout) 15 menit naik linier
  maks 2 jam, gagal data (ditolak SATUSEHAT, mis. `Patient.address`/`Encounter.diagnosis`
  kosong) 6 jam naik 2x tiap percobaan maks 7 hari, sudah terkirim 24 jam — sehingga tiap
  eksekusi maju ke regno berikutnya dan tidak berputar pada regno bermasalah.
  `--regno`/`regnos` manual melewati cooldown. Ringkasan `resend`: `total`,
  `skipped_cooldown`, `eligible`, `selected`, `sent`, `already`, `failed`, `deferred`.
- **Rate limit/429**: request ke `api-satusehat.kemkes.go.id` di-throttle otomatis minimal
  1 request/detik per proses (`PACS_SATUSEHAT_MIN_INTERVAL_MS`, default `1000`) dan HTTP 429
  di-retry otomatis hingga 3x dengan jeda 60 detik (`PACS_SATUSEHAT_429_RETRIES`,
  `PACS_SATUSEHAT_429_BACKOFF_SECS`). Jalankan worker massal satu per satu agar tidak
  menembus kuota SATUSEHAT.
- **Log cron**: worker dijalankan cron dengan `--quiet`, sehingga `/var/log/pacs-satusehat.log`
  hanya berisi **baris ringkasan** per run (`[tgl jam] <worker>: …`) — baris ringkasan ditulis
  lewat `console::summary_line` karena `Console::line` dibungkam saat quiet. Detail per item ada
  di `data/audit.log` & tab **Log Kirim** dashboard.
- **Proteksi SIMRS**: semua request ke SIMRS diberi jarak minimum
  `PACS_SIMRS_MIN_INTERVAL_MS` (default `300` ms; `0` = tanpa jeda) memakai slot lintas
  proses `/opt/pacs-bridge/data/simrs-request.slot` + `flock`, jadi worker cron, dashboard,
  dan `pacs:resend-encounters` yang berjalan bersamaan tetap berjarak (maks ±3 req/detik).
- **Cache SIMRS per proses worker**: cookie login SIMRS di-cache
  `PACS_SIMRS_SESSION_TTL_SECS` (default `180`) dan hasil query monitoring DataTables
  di-cache `PACS_SIMRS_MONITORING_TTL_SECS` (default `60`) untuk `simrs_find_encounter`;
  satu login/query dipakai ulang untuk banyak record sehingga request ke SIMRS jauh lebih
  sedikit.

## Instruksi Gizi — Transaksi Gizi Ranap (NutritionOrder)

- **Sumber SIMRS**: halaman `gizi/transaksi_gizi`; AJAX `POST /gizi/listener_dt_mas_gizi/`
  (sesi login SIMRS + `X-Requested-With: XMLHttpRequest`) berisi pasien rawat inap aktif
  dengan order diet: `No.Reg`, `RM`, `Nama`, `Umur`, `Ranap/Ruangan`, `Diet` (mis.
  `NASI-TKTP`, `BUBUR-DM`), `Diagnosa`, `DPJP`, `Penjamin`, `id_reguniq`, `id`.
- **Resource SATUSEHAT**: `NutritionOrder` (FHIR R4) — `status=active`, `intent=order`,
  `patient=Patient/{IHS}`, `encounter=Encounter/{id}`, `dateTime`, `orderer` Practitioner DPJP,
  `oralDiet.type` (coding SNOMED diet + teks diet SIMRS) dan `oralDiet.instruction`,
  `note` diagnosa/ruangan. Encounter monitoring/E-Resume dipakai ulang; bila belum ada dibuat
  `in-progress`. Idempotensi lewat `GET /NutritionOrder?identifier=` dengan system
  `http://sys-ids.kemkes.go.id/nutrition-order/{org_id}` value `gizi-{id_reguniq}`.
- **Data lokal**: `data/gizi-orders.json`; kolom status `satusehat_sync_status`,
  `satusehat_nutrition_order_id` (sebelumnya `satusehat_service_request_id` untuk record lama).
- **Endpoint**: `GET /gizi/orders`, `POST /gizi/fetch`, `POST /gizi/sync`,
  `GET /gizi/orders/{id}`, `POST /gizi/orders/{id}/sync`; UI tab **Instruksi Gizi** di
  halaman Integrasi SatuSehat.
- **Cron**: `pacs:sync-gizi --quiet --limit 25` menit `:30` tiap jam (lock global worker).
  Manual: `pacs:sync-gizi --force --limit 25` / `--dry-run`; kirim ulang `NutritionOrder` untuk
  record lama yang sudah terkirim sebagai ServiceRequest: `pacs:sync-gizi --resync --limit 25`.

## ServiceRequest Radiologi (untuk ImagingStudy / DICOM Router)

- **Masalah**: SIMRS belum mengirim order radiologi ke SATUSEHAT, jadi `ServiceRequest` untuk
  accession study Orthanc tidak ada → `pacs:send-satusehat` melewati study
  (`tanpa_servicerequest`) dan angka **ImagingStudy** tidak bertambah.
- **Sumber SIMRS**: halaman `radiologi2/transaksi_radiologi` (`/penunjang#radiologi2/transaksi_radiologi`):
  - `POST /radiologi2/listener_dt_reg_radiologi/` (registrasi radiologi: RM, No.Reg, Tgl Reg,
    DPJP pengirim, id_pendaftaran, id_pasien)
  - `POST /radiologi2/transaksiglobal_radiologi` (`id_pendaftaran`, `regno`) → opsi `nota` (`G...`)
  - `POST /radiologi2/listener_dt_tra_tindakan/` (`cst_nota`) → `Tindakan`, `Tanggal periksa`,
    dokter, radiografer, `id_tindakan`.
- **Resource SATUSEHAT**: `ServiceRequest` mengikuti bentuk yang dikirim SIMRS:
  - identifier `http://sys-ids.kemkes.go.id/servicerequest/{org_id}` value `{nota}-{id_tindakan}`
  - identifier ACSN `http://sys-ids.kemkes.go.id/acsn/{org_id}` value **AccessionNumber DICOM**
    (dipakai DICOM Router untuk mencocokkan study)
  - `category` Imaging (`363679005`), `code` LOINC per nama tindakan (pemetaan tabel + override
    `data/radiologi-loinc-map.json`), `encounter` & `subject` dari monitoring SIMRS, `requester`
    Practitioner DPJP, `performer` Practitioner radiografer (fallback Organization),
    `orderDetail` modality (dari Orthanc) + AE title (`PACS_RADIOLOGI_AE_TITLE`, default `MPHGPACS`).
  - Idempotensi: cek `GET /ServiceRequest?identifier={accession}` sebelum POST.
- **Data lokal**: `data/radiologi-service-requests.json` (`satusehat_sync_status`:
  `synced`/`waiting_exam`/`waiting_code`/`error`).
- **CLI**: `pacs:sync-radiologi --days 7 --limit 25` / `--dry-run`; jalankan sebelum
  `pacs:send-satusehat`.
- **API & UI**: `GET /radiologi/service-requests`, `POST /radiologi/sync`; tab **Radiologi**
  di halaman Integrasi SatuSehat.
- **Cron**: `pacs:sync-radiologi --quiet --days 7 --limit 25` menit `:35` tiap jam (lock global),
  lalu `pacs:send-satusehat` tiap 15 menit mengirim study yang ServiceRequest-nya sudah ada.

## Peran & alur pengiriman SatuSehat

Ringkasan peran/otorisasi dan alur pengiriman lengkap (DICOM Router + resource FHIR,
penjadwalan cron, lock, rate limit): [docs/SATUSEHAT-FLOW.md](docs/SATUSEHAT-FLOW.md)
dan diagram [docs/satusehat-flow.svg](docs/satusehat-flow.svg).

| Peran / jalur | Kirim SatuSehat | Baca ringkasan/log |
|---|---|---|
| Manager (`admin`, sesi login) | ✅ `POST /satusehat/send`, semua tab & endpoint sync per resource (`require_admin`) | ✅ |
| Operator (sesi login) | ❌ `403`; menu Integrasi SatuSehat tidak tampil | ✅ `/satusehat/summary`, `/satusehat/report`, `/satusehat/log`, `/satusehat/log/errors`, `/satusehat/workers` (`require_staff`) |
| Perawat (sesi login) | ❌ | ❌ (hanya hasil USG) |
| `X-API-Key` (SIMRS/MCP) | ❌ (`require_admin` khusus sesi manager) | ✅ endpoint `require_staff` |
| Cron / console (`pacs:*`) | ✅ `pacs:send-satusehat`, `pacs:sync-*` (audit `via=console`) | — |

Alur singkat DICOM Router (`pacs:send-satusehat` / `POST /satusehat/send`, cron tiap 15 menit):
lock `data/satusehat-send.lock` → tarik monitoring SIMRS (Rajal+Ranap, status Terkirim) →
cocokkan ke study Orthanc (`PatientID` = RM, `StudyDate` = tanggal registrasi) → lewati
`sudah_dikirim` / `tanpa_accession` / `tanpa_servicerequest` → C-STORE ke `DCMROUTER` (retry
transient maks 3x) → catat `data/satusehat-sent.json` + audit `satusehat.send`. Resource FHIR
(Composition, Immunization, Medication*, EpisodeOfCare, HIV, NutritionOrder, ServiceRequest)
memakai pola tarik SIMRS → resolusi IHS/Encounter/Practitioner/KFA → POST/PUT FHIR → simpan
status di `data/*.json`; worker cron berbagi flock global `/tmp/pacs-satusehat-worker.lock`.

## Log Kirim SatuSehat (dashboard)

- **Retry otomatis**: worker cron (`auto_sync`) melewati record `error` dengan galat permanen
  (NIK tidak valid, nama tidak sesuai Dukcapil, demografi belum lengkap, Practitioner/dokter
  tidak ditemukan, diagnosa ICD-10 kosong, duplikat, KFA belum dipetakan — lihat
  `src/pacs/retry.rs`) supaya kuota tidak habis & log tidak menumpuk. Record tetap `error`
  sampai data SIMRS diperbaiki lalu di-Sync manual/otomatis saat data berubah.
- **API**: `GET /satusehat/log?resource=&status=&q=&limit=` (manager) — menggabungkan log per record
  dari store JSON (`e-resume.json`, `immunization.json`, `prognas-tb.json`, `medication.json`
  termasuk MedicationStatement RM Digital, `hiv-register.json`, `gizi-orders.json`,
  `radiologi-service-requests.json`), hasil kirim ulang dari state worker
  (`resend-encounters-state.json`, `resend-resources-state.json`,
  `generate-resources-state.json`), dan event worker dari `data/audit.log`
  (`satusehat.send`, `*.auto_sync`). `resource` = `e-resume`/`immunization`/`prognas-tb`/
  `medication`/`medication_statement`/`hiv-register`/`gizi`/`radiologi`/`resend_encounter`/
  `resend_resource`/`generate_resource`/`worker`;
  `status` = `success`/`failed`; `q` = cari (RM / nama / regno / tipe / pesan, semua kata);
  `limit` 1-500 (default 200, urut terbaru). Entri kirim ulang berisi `regno` (+ `detail` =
  tipe resource), `rm`/`nama` (dari state atau `data/patient-directory.json`, cache
  `REGNO -> {rm, nama}` yang diisi worker kirim ulang/generate & daftar monitoring), `action`,
  `status`, `message` alasan terakhir dari SATUSEHAT/SIMRS; kunci cooldown `ENC|REGNO` tidak
  ditampilkan.
- **Respons**: `{"summary":{"total","success","failed"},"items":[{ts,resource,resource_label,rm,
  nama,regno,detail,action,http_status,status,message,user,ref_id}]}`.
- **UI**: tab **Log Kirim** di halaman Integrasi SatuSehat (filter resource/status/jumlah + kotak
  **Cari** RM / Nama / Regno / pesan + Refresh). Enter di kotak cari langsung memuat ulang.
- **Kelompok error**: `GET /satusehat/log/errors?resource=&days=7&limit=12` — log gagal
  dikelompokkan per pola pesan (UUID/tanggal/angka panjang/isi tanda kutip jadi placeholder
  `<uuid>`/`<date>`/`<n>`/`<str>`), berisi `count`, `records`, `http_status`, `last_seen`,
  `cause`, `hint`, `pattern`, `example`, `samples` (3 record contoh). Urut jumlah terbanyak.
- **Status worker**: `GET /satusehat/workers?limit=15` (max 50) — selalu menampilkan **semua
  worker cron yang dikenal** (`satusehat.send`, `e_resume.auto_sync`, `prognas_tb.auto_sync`,
  `immunization.auto_sync`, `medication.auto_sync`, `hiv.auto_sync`, `gizi.auto_sync`,
  `radiologi.auto_sync`) plus event lain yang tercatat (mis. `kfa.download`): label ramah,
  `schedule`, `last_run`, `last_status` (`success`/`failed`/`never` bila belum pernah jalan),
  jumlah `runs`, dan `age_secs`. Audit dibaca tanpa memuat event `request` (termasuk
  `audit.log.1`) sehingga status tidak tenggelam oleh log request dashboard; worker yang belum
  pernah jalan / paling lama tidak jalan didulukan. Ditampilkan sebagai blok
  **Status Worker Cron** di ringkasan halaman Integrasi SatuSehat (badge berhasil/gagal/belum
  jalan + jadwal + "X jam lalu" + jumlah run) — contoh kasus nyata: queue radiologi tersangkut
  terlihat dari worker yang statusnya `failed` lama tidak berubah.
- **Laporan pengiriman & persentase**: `GET /satusehat/report?days=30` (`require_staff`) —
  merekap store JSON lokal untuk `days` hari terakhir (`window.from`..`window.to`, `YYYY-MM-DD`)
  menjadi `summary` + `resources` + `penjamin`. Tiap baris berisi `sent`, `failed`, `waiting`,
  `total`, dan `sent_pct`/`failed_pct`/`waiting_pct` (persentase dari **total** data, termasuk
  yang masih menunggu). Baris `resources` sama dengan `GET /satusehat/summary` yang difilter
  tanggal kunjungan (`tanggal`/`tanggal_reg`/`study_date`; `imaging_study` memakai `study_date`
  di `satusehat-sent.json`); `penjamin` berisi rincian per penjamin E-Resume (kolom `eselon`,
  mis. `BPJS KESEHATAN`, asuransi, `PIII CASH`) dan Instruksi Gizi (kolom `penjamin`),
  masing-masing dengan persentase. Laporan juga memuat blok `nik_not_found`
  (`{"count": …, "items": [{"nama","no_rm","no_nik","status","message","is_nakes","logged_at"}]}`)
  dari `data/nik-not-found.json` — catatan gagal resolve Patient/Practitioner IHS (pasien dan
  nakes), tiap record wajib membawa `no_nik` + `eselon` (penjamin E-Resume); tampil sebagai
  baris `resources` **NIK Tidak Ditemukan** dan tabel **NIK Tidak Ditemukan — Pasien & Nakes**
  (kolom **No. KTP / NIK** + **Eselon / Penjamin**) di dashboard, mengikuti rentang `days`
  laporan. Daftar terpisah: `GET /satusehat/nik-not-found?days=30` (`require_staff`) —
  `window`/`count`/`total_all`/`items` untuk tab **Laporan NIK** (filter rentang hari, cari,
  jenis pasien/nakes). Selain kegagalan bridge, worker Encounter/resource/generate juga
  mencatat pesan SIMRS yang berarti NIK bermasalah (`Data IHS Nakes Tidak Ditemukan ... NIK …`,
  `ID IHS Pasien Belum Ada`, `No KTP Pasien/Nakes Masih Kosong`, `NIK tidak valid`) lewat
  `NikNotFoundService::record_from_results` — status `NIK_NOT_FOUND` / `NIK_KOSONG` /
  `INVALID_NIK` / `NIK_NOT_FOUND_MPI`. Kegagalan lama dari `data/e-resume.json` bisa diisikan sekali
  lewat `pacs-bridge-rust pacs:nik-not-found-backfill` (NIK pasien diambil dari cache IHS lalu
  SIMRS). Tersedia di dashboard: tab **Laporan** halaman Integrasi
  SatuSehat (rentang hari default 30 + tombol **Muat laporan**).
- **Pencarian**: `GET /satusehat/log?q=` mencocokkan RM/regno/nama/detail/pesan/UUID (semua kata
  harus cocok). Ketiga endpoint log/summary boleh diakses **sesi manager/operator atau
  `X-API-Key`** (`require_staff`, dipakai MCP `pacs-satusehat-log`); menu
  **Integrasi SatuSehat** di dashboard juga hanya tampil untuk manager (operator/perawat tidak
  melihat tombolnya, URL langsung `/integrasi-satusehat` dialihkan ke dashboard, dan panel
  Pengaturan tidak bisa dibuka). Endpoint integrasi lain (e-resume, immunization, prognas-tb,
  hiv, gizi, radiologi, medication) memang sudah `require_admin` sejak awal.

## MCP server log SATUSEHAT (untuk AI, hemat token)

- Lokasi: `tools/mcp-satusehat-log/server.py` (Python 3 stdlib, tanpa dependency; MCP stdio).
- Konfigurasi VS Code: `.vscode/mcp.json` (server `pacs-satusehat-log`, env
  `PACS_BRIDGE_URL=http://10.4.0.10`). **Tanpa `${input:}`** supaya server bisa langsung
  start tanpa prompt: key dibaca dari env `PACS_BRIDGE_KEY` atau berkas `~/.pacs-bridge-key`
  (atau `PACS_BRIDGE_KEY_FILE`).
- Menyimpan key sekali: `python tools/mcp-satusehat-log/server.py --save-key <X-API-Key>`
  → `~/.pacs-bridge-key` (di luar repo, jangan commit).
- Cek cepat tanpa VS Code: `python tools/mcp-satusehat-log/server.py --check`
  (sumber key + `GET /satusehat/summary`).
- Tool: `satusehat_errors` (kelompok error + cause + saran — panggil pertama),
  `satusehat_log_search` (cari 1 baris log per kejadian), `satusehat_status` (jumlah
  terkirim/gagal/menunggu per resource), `satusehat_worker_runs` (event cron terbaru),
  `satusehat_nik_not_found` (log NIK & KTP pasien/nakes: `days`, `jenis`, `status`, `q`,
  `limit` — sumber `GET /satusehat/nik-not-found`). `satusehat_status` kini juga memuat baris
  `nik_not_found` (jumlah catatan log NIK) dari `GET /satusehat/summary`.
- Bila VS Code belum memuat server: **Developer: Reload Window** lalu pastikan
  `pacs-satusehat-log` berstatus Running (panel MCP / Output "MCP: pacs-satusehat-log").
- Uji tanpa MCP: `python tools/mcp-satusehat-log/server.py --call satusehat_errors "{\"days\":3,\"limit\":5}"`,
  `--tools` untuk daftar skema.

## Perintah konsol

```powershell
cargo run -- pacs:notify-studies --dry-run --latest
cargo run -- pacs:pull-santesrv1 --dry-run --date=today
cargo run -- pacs:send-satusehat --dry-run --days=7          # pratinjau kandidat SatuSehat
cargo run -- pacs:sync-e-resume --dry-run --days=7           # pratinjau sinkron E-Resume/Composition
cargo run -- pacs:sync-e-resume --from=2026-11-01 --to=2026-12-10 --create-encounter --limit=25  # kirim ulang rentang tanggal + buat Encounter
cargo run -- pacs:create-encounters --dry-run --limit=10     # pratinjau buat Encounter dari SIMRS
cargo run -- pacs:sync-immunization --dry-run --days=7       # pratinjau sinkron Imunisasi/Immunization
cargo run -- pacs:sync-medication --dry-run --days=30 --limit=25  # pratinjau sinkron obat/MedicationStatement
cargo run -- pacs:sync-gizi --dry-run --limit=25              # pratinjau sinkron Instruksi Gizi/NutritionOrder
cargo run -- pacs:sync-gizi --resync --limit=25               # kirim ulang NutritionOrder record lama
cargo run -- pacs:kfa-download                            # unduh master KFA obat ke data/kfa-master.json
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
*/15 * * * * /opt/pacs-bridge-rust/pacs-bridge-rust pacs:send-satusehat --quiet >> /var/log/pacs-satusehat.log 2>&1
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

Langkah (dari Windows, password tidak disimpan di repo). Cara termudah — satu perintah,
build Docker dilakukan **di server** (laptop Windows ini tidak punya Docker/WSL), deploy jalan
di background + log `/tmp/deploy-rust.log`, lalu dipoll & diverifikasi otomatis:

```powershell
powershell -File pacs-bridge-rust\deploy\deploy-from-windows.ps1 -Password <PASS>
```

Kalau perlu manual:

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
- **EKG (ECG)**: alat Philips mengirim SOP Class *12-lead ECG Waveform Storage* berisi
  `EncapsulatedDocument` PDF (`0042,0011`), bukan pixel data gambar, sehingga Orthanc
  `/rendered` membalas `415`. Bridge mengekstrak dokumen itu (`GET /studies/{key}/pdf` dan
  `GET /instances/{id}/pdf`) dan dashboard menampilkannya di viewer PDF (bukan kanvas DICOM).

## Verifikasi yang sudah dijalankan

Terhadap Orthanc `10.4.0.10:8042` (read-only) dan data uji yang langsung dihapus:

- `/`, `/me`, `/login`, `/logout`, `/settings`, `/settings/api-key`, `/settings/password`
- `/users` (GET/POST/PUT/DELETE, peran langsung berlaku), `/modalities`, `/audit`
- `/worklists` (POST 201 → status `sent` → DELETE → `cancelled`, order uji dihapus)
- `/studies/recent`, `/studies?accession=`, `/studies/{key}/jpg|png|images|pdf|zip-jpg|zip`,
  `/instances/{id}/jpg|pdf|file`
- `pacs:notify-studies --dry-run --latest`, `pacs:pull-santesrv1 --dry-run`,
  `pacs:send-satusehat --dry-run --days=7`
- `/satusehat/candidates?days=7`, `/satusehat/send` (`dry_run`)
- Peran `perawat` (user uji `perawat`/`perawat`): `/studies/recent` hanya `US` walau
  diminta `modality=DX`, `/studies/{acc DX}/jpg|png|images|zip*` → `403`, `/studies/{id US}/*` → `200`,
  `/instances/{instance US}/jpg` → `200`, `/instances/{instance DX}/jpg` → `403`, `/worklists`,
  `/settings`, `/users`, `/audit`, `/expertise` → `403`; API key staf tetap `200`.
  Dengan `perawat_aet` diisi (mis. `USGJANTUNG`), study US dari AET lain juga → `403`.
  `perawat_station` (mis. `DESKTOP-G0OC186`) menangkap study lama yang dikirim sebelum AET diubah.
