# Peran & Alur Pengiriman SATUSEHAT (RIS Rust)

Dokumen ini merangkum **siapa yang boleh mengirim** (peran/otorisasi) dan **bagaimana alur
pengiriman data ke SATUSEHAT** di `pacs-bridge-rust`. Sumber kebenaran tetap kode:
`src/pacs/auth.rs`, `src/http/handlers/satusehat.rs`, `src/pacs/satusehat.rs`,
`src/console/sync_*.rs`, dan `deploy/cron-pacs-satusehat-rust`.

![Peran & alur pengiriman SATUSEHAT (RIS Rust)](satusehat-flow.svg)

## 1. Peran (role) & hak kirim

Peran user dashboard disimpan di `data/settings.json` dengan nilai internal:
`admin` (label UI **Manager**), `operator`, `perawat`. Otorisasi diperiksa di
`src/pacs/auth.rs` dengan dua fungsi utama:

- `require_admin` — **hanya sesi login manager** (`session_valid && role == admin`).
  `X-API-Key` saja **tidak** lolos (dibalas `403`).
- `require_staff` — sesi login (manager/operator) **atau** `X-API-Key`; peran `perawat`
  selalu ditolak `403`.

| Peran / jalur | Akses SATUSEHAT | Bisa kirim? |
|---|---|---|
| **Manager** (`admin`, sesi login) | Semua tab & endpoint Integrasi SatuSehat, Pengaturan → SatuSehat, kandidat, kirim | **Ya** — `POST /satusehat/send`, tombol **Kirim terpilih / Kirim semua yang siap**, dan semua endpoint sync per resource |
| **Operator** (sesi login) | Hanya baca `GET /satusehat/summary`, `GET /satusehat/log`, `GET /satusehat/log/errors` (via `require_staff`). Menu **Integrasi SatuSehat** tidak tampil; URL langsung `/integrasi-satusehat` dialihkan ke dashboard | **Tidak** — endpoint kirim/staff-admin lain `require_admin` → `403` |
| **Perawat** (sesi login) | Hanya hasil USG | **Tidak** — semua endpoint SATUSEHAT ditolak `403` |
| **API key SIMRS** (`X-API-Key`) | Hanya `require_staff`: `GET /satusehat/summary`, `/satusehat/log`, `/satusehat/log/errors` (dipakai MCP `pacs-satusehat-log`) | **Tidak** — `require_admin` menolak API key |
| **Console / cron** (`pacs:*` di container) | Tidak ada sesi/role; dijalankan `docker exec -u 33:33 pacs-bridge …` dan dipasang cron sebagai root | **Ya** — `pacs:send-satusehat`, `pacs:sync-*`; audit dicatat `via=console` |

Endpoint per resource (E-Resume, Immunization, Prognas TB, HIV, Gizi, Radiologi, Medication)
semuanya `require_admin` — artinya hanya manager lewat sesi login dashboard.

Audit `satusehat.send` mencatat actor: `via=session`, `user=<nama manager>`, `role=admin`
untuk kirim dari dashboard/API; `via=console` (tanpa user/role) untuk cron/CLI.

## 2. Konfigurasi & saklar

Sumber: `data/settings.json` (Pengaturan → SatuSehat), override env `PACS_*`.

| Field / env | Default | Fungsi |
|---|---|---|
| `simrs_url` / `PACS_SIMRS_URL` | `http://10.4.0.22/simrs/index.php` | Basis login & endpoint SIMRS |
| `simrs_user`, `simrs_password` / `PACS_SIMRS_USER`, `PACS_SIMRS_PASS` | — | Kredensial monitoring SIMRS (wajib agar `configured()=true`) |
| `dcmrouter_aet` / `PACS_DCMROUTER_AET` | `DCMROUTER` | AE Title modality tujuan di Orthanc |
| `satusehat_client_id`, `satusehat_client_secret` | — | Opsional; untuk cek `ServiceRequest` ke API SATUSEHAT dan token OAuth |
| `satusehat_org_id` / `PACS_SATUSEHAT_ORG_ID` | — | Organization ID SATUSEHAT untuk resource FHIR |
| `satusehat_days` / `PACS_SATUSEHAT_DAYS` | `7` | Rentang hari ke belakang (1–30) |
| `satusehat_enabled` / `PACS_SATUSEHAT_ENABLED` | `false` | Saklar **cron/console** (`--force`/`--dry-run` melewati saklar ini) |

Catatan: `POST /satusehat/send` dari dashboard **tidak** memeriksa `satusehat_enabled`;
saklar hanya menggerbang worker cron/console.

## 3. Alur A — Study DICOM → DICOM Router Kemenkes (ImagingStudy)

Modul: `src/pacs/satusehat.rs` (`SatusehatService`), handler `src/http/handlers/satusehat.rs`,
command `src/console/send_satusehat.rs`. Study tidak dikirim langsung ke API SATUSEHAT;
bridge mengirim **C-STORE ke DICOM Router Kemenkes**, lalu router yang mengunggah
ImagingStudy ke SATUSEHAT.

```mermaid
flowchart TD
  A[Trigger: cron 15 menit / dashboard manager / CLI] --> B{Cek lock data/satusehat-send.lock}
  B -- masih dipegang --> BUSY[409 SATUSEHAT_BUSY / exit 1]
  B -- dapat --> C[Login SIMRS /home/do_login]
  C --> D[POST /satu_sehat/interoperabilitas/ambil_dt_monitoring<br/>17 kolom + jam; fallback /satusehat/listener_monitoring_data/<br/>jenis=Y Rajal & N Ranap, status=Y,<br/>tgl_awal..tgl_akhir dari date_window]
  D --> E[Dedupe (id_encounter, RM)]
  E --> F[Ambil study Orthanc per StudyDate<br/>POST /tools/find StudyDate]
  F --> G[Cocokkan PatientID = RM<br/>dedupe study_id]
  G --> H{Kandidat siap?}
  H -- sudah di data/satusehat-sent.json --> SKIP1[skipped: sudah_dikirim]
  H -- tanpa AccessionNumber --> SKIP2[skipped: tanpa_accession]
  H -- lolos --> I{Client ID/Secret diisi?}
  I -- ya --> J[Token OAuth client_credentials<br/>GET ServiceRequest?identifier=AccessionNumber]
  J -- tidak ada --> SKIP3[skipped: tanpa_servicerequest]
  J -- ada --> K{dry_run?}
  K -- ya --> DRY[action: dry-run]
  K -- tidak --> L[Orthanc POST /modalities/DCMROUTER/store<br/>+ wait job, timeout 120 dtk]
  L -- gagal transient, maks 3x --> L
  L -- sukses --> M[mark_sent → data/satusehat-sent.json]
  L -- gagal --> FAIL[action: failed]
  M --> N[Ringkasan + audit event satusehat.send]
```

Langkah rinci:

1. **Lock tunggal** — `data/satusehat-send.lock` (`FileLock::try_acquire`): hanya satu proses
   pengiriman DICOM Router boleh berjalan; pemanggil lain dapat `409 SATUSEHAT_BUSY`.
2. **Kandidat** (`candidates()`) — login SIMRS (cookie di-cache 180 dtk, baris monitoring
   di-cache 60 dtk per proses), tarik monitoring status `Terkirim` untuk Rajal (`jenis=Y`) dan
   Ranap (`jenis=N`) dalam rentang `satusehat_days` (1–30), lalu cocokkan ke study Orthanc:
   `PatientID` = No. RM dan `StudyDate` = tanggal registrasi (`dd/mm/yyyy` → `yyyymmdd`).
3. **Aturan lewati** — study yang sudah ada di `data/satusehat-sent.json` (`sudah_dikirim`),
   study tanpa `AccessionNumber` (`tanpa_accession`), study yang `ServiceRequest`-nya belum ada
   di SATUSEHAT (`tanpa_servicerequest`, hanya bila Client ID/Secret diisi; dicek lewat
   `GET /fhir-r4/v1/ServiceRequest?identifier=<accession>`), dan kandidat setelah batas
   `limit` (`deferred`, `batas_limit`).
4. **Kirim** — `orthanc.modality_store("DCMROUTER", [study_id], timeout)` lalu tunggu job
   Orthanc (`wait_job`) sampai `State=Success`, `ErrorCode=0`, tanpa instance gagal. Error
   transient (`network protocol`, `reject`, `timeout`, `connection`, `eof`) di-retry maksimal
   3 kali dengan jeda 2 dtk lalu 4 dtk; timeout job default 120 dtk (10–600).
5. **Catat** — study sukses disimpan di `data/satusehat-sent.json` (key `study_id`, berisi
   accession, encounter_id, rm, regno, patient_name, study_date, sent_at) sehingga tidak dobel.
6. **Hasil** — respons/CLI berisi `summary` (`encounters`, `matched`, `ready`,
   `already_sent`, `skipped_no_accession`, `sent`, `failed`, `skipped`, `deferred`) dan
   `results[]` (`study_id`, `accession_number`, `rm`, `patient_name`, `encounter_id`,
   `study_date`, `action`, `reason`, `message`; action: `sent`/`failed`/`skipped`/`deferred`/`dry-run`).
7. **Audit** — event `satusehat.send` (dcmrouter, dry_run, sent, failed, skipped, deferred,
   matched) di `data/audit.log`; ikut tampil di tab **Log Kirim**.

Pemicu:

| Cara | Detail |
|---|---|
| Cron | `*/15 * * * * … pacs:send-satusehat --quiet` (`deploy/cron-pacs-satusehat-rust`) |
| Dashboard | Manager → tombol **Integrasi SatuSehat** → tab **DICOM Router** → atur **Rentang hari** → **↻ Muat kandidat** → pilih baris / **Kirim semua yang siap** |
| REST | `GET /satusehat/candidates?days=7`, `POST /satusehat/send` (body: `days`, `study_ids`, `dry_run`, `limit`, `timeout`) |
| CLI | `pacs:send-satusehat [--days N] [--dry-run] [--limit N] [--timeout 120] [--force]` |

Kode keluar CLI: `0` sukses/aktif nonaktif dilewati, `1` gagal, `2` SIMRS belum dikonfigurasi.

### Alur A2 — Kirim ulang Encounter yang belum terkirim (bundle SIMRS)

Kadang job SIMRS tidak mengirim Encounter ke SATUSEHAT (kunjungan tanpa ID Encounter /
status `Belum Terkirim`). Bridge memakai mekanisme resmi SIMRS yang sama dengan tombol
**Kirim Ulang** di halaman Monitoring V2:

1. `POST /satu_sehat/interoperabilitas/ambil_regno_belum_terkirim` (`tgl_awal`, `tgl_akhir`,
   `jenis=Y|N`, `eselon=''|bpjs|non`) → `{status, msg, data:[{regno}]}` (hanya kunjungan yang
   belum punya ID Encounter; pasien nonaktif tidak ikut). Daftar dilengkapi nama/DPJP/tanggal
   dari monitoring status `N` bila tersedia.
2. Per regno: `POST /satusehat/encounter_bundle/{regno}` (timeout 180 dtk) — SIMRS menyusun
   bundle Encounter+diagnosa+tindakan+lab+radiologi lalu mengirim ke SATUSEHAT.
   `Bundle` `transaction-response` = terkirim (ID Encounter di `entry[].response.resourceID`),
   array `[kode, judul, pesan]` atau `OperationOutcome` = gagal (`login`/`expired`/`security`/
   `forbidden`/`throttled`/`timeout`/`transient` ditandai gagal sistem), teks "sudah selesai" =
   sudah terkirim sebelumnya.
3. Berurutan dengan jeda `delay_ms` (default 1000 ms) dan batas `limit` (default 25, 0 = semua).
4. **Jendela tanggal**: tanpa `--from/--to` rentangnya `--days N` hari penuh yang sudah lewat,
   berakhir **kemarin** (`--days 7` = H-7 .. H-1). **Kunjungan hari H tidak dikirim** karena
   datanya masih berubah (status/period, diagnosa, obat) dan bundle-nya pasti ditolak
   SATUSEHAT; minimal data 24 jam sebelumnya yang diproses. Worker cron `resend-encounters` dan
   `resend-resources` memakai `--days 30` (H-30 .. H-1) supaya kunjungan lama yang belum terkirim
   ikut terkirim ulang; `generate-resources` tetap `--days 7` karena `ambil_kunjungan_generate`
   untuk 30 hari melewati timeout 30 dtk SIMRS (gagal senyap di cron). Tanpa `--days` CLI memakai
   `satusehat_days` di Pengaturan (default 7). Rentang eksplisit
   `--from ... --to ...` dan pilihan manual (`--regno`/`items`) tetap boleh menyertakan hari H.
5. **Anti-loop**: hasil tiap regno disimpan di `data/resend-encounters-state.json`; regno yang
   baru gagal dilewati daftar otomatis (`skipped_cooldown`) dengan backoff — gagal sistem 15 menit
   naik linier maks 2 jam, gagal data 6 jam naik 2x tiap percobaan maks 7 hari, sudah terkirim
   24 jam — sehingga tiap eksekusi maju ke regno berikutnya dan tidak berputar pada regno
   bermasalah. `--regno`/`regnos` manual melewati cooldown.

| Cara | Detail |
|---|---|
| Cron | `2,17,32,47 * * * * … pacs:resend-encounters --quiet --days 30 --limit 25 --delay-ms 1000` (`flock` global) — diutamakan sebelum worker resource |
| Dashboard | Manager → Integrasi SatuSehat → tab **DICOM Router** → kartu **Kirim Ulang Encounter** → **↻ Muat yang belum terkirim** → pilih baris / **Kirim ulang (batas)** |
| REST | `GET /satusehat/encounters/unsent?days=7&jenis=&eselon=`, `POST /satusehat/encounters/resend` (body: `regnos`, `days`/`from`+`to`, `jenis`, `eselon`, `limit`, `delay_ms`, `dry_run`) |
| CLI | `pacs:resend-encounters [--days 7] [--from dd/mm/yyyy --to dd/mm/yyyy] [--jenis Y|N] [--eselon bpjs|non] [--limit 25] [--delay-ms 1000] [--regno A,B] [--dry-run]` |

Audit: event `satusehat.resend_encounter` (`dry_run`, `total`, `selected`, `sent`, `already`,
`failed`, `deferred`) di `data/audit.log`; ikut tampil di tab **Log Kirim**.

### Alur A3 — Kirim ulang semua resource (tab resource Monitoring V2)

Halaman Monitoring V2 juga punya 12 tab resource: Encounter, Condition, Observation, Procedure,
AllergyIntolerance, ServiceRequest, Specimen, ImagingStudy, Composition, NutritionOrder,
Immunization, dan Obat (Medication/MedicationRequest/QuestionnaireResponse/MedicationDispense).
Bridge memakai mekanisme SIMRS yang sama:

1. `POST /satu_sehat/interoperabilitas/ambil_kunjungan_kirim_ulang` (`tipe`, `tgl_awal`,
   `tgl_akhir`, `jenis=Y|N`, `eselon=''|bpjs|non`) → `{status, total, baris,
   data:[{regno, rm, nama, id_encounter, jumlah}]}` — kunjungan yang resource-nya belum
   terkirim/gagal. Tipe `Obat` memakai `tipe=Medication` untuk daftar.
2. Per kunjungan: bila `id_encounter` kosong → `POST /satusehat/kirim_encounter/{regno}` dulu
   (gagal = langkah resource dihentikan); lalu `POST /satusehat/kirim_resource/{regno}/{tipe}`
   atau `POST /satusehat/kirim_obat/{regno}` untuk tab Obat. Respons legacy
   `[kode, judul, pesan, catatan[]]`: `200` = terkirim, judul `Peringatan` = tidak fatal
   (`warning`), lainnya gagal; `OperationOutcome`/`Bundle` juga dikenali.
3. Berurutan dengan jeda `delay_ms` (default 1000 ms) dan batas `limit` (default 25, 0 = semua).
   Antrian diambil **bergiliran antar tipe** dan baris yang Encounter-nya sudah ada didahulukan.
   Jendela tanggal otomatis berakhir **kemarin** (hari H tidak dikirim; lihat Alur A2).
4. **Eksekusi otomatis (cron)** hanya mengirim resource untuk kunjungan yang `id_encounter`-nya
   sudah ada; kunjungan tanpa Encounter dilewati (`deferred_no_encounter`) dan ditangani
   `pacs:resend-encounters` (Alur A2) supaya satu regno tidak dikirim dua jalur dan SIMRS tidak
   dibebani percobaan ganda. Pilihan manual (`items`/`--regno`/`--buat-encounter`/dashboard)
   tetap memakai alur lengkap termasuk `kirim_encounter`.
5. **Anti-loop**: state `data/resend-resources-state.json` per `TIPE|REGNO` (+ `ENC|REGNO` bila
   langkah Encounter gagal → semua tipe untuk regno itu ikut cooldown), backoff sama dengan
   resend Encounter (`skipped_cooldown`); regno yang sedang cooldown di state resend Encounter
   juga dilewati. Item pilihan manual (`items`/`--regno`) melewati cooldown; daftar mutakhir
   diambil ulang saat kirim (regno yang sudah beres dilewati).

| Cara | Detail |
|---|---|
| Cron | `7,22,37,52 * * * * … pacs:resend-resources --quiet --days 30 --limit 25 --delay-ms 1000` (`flock` global) — setelah resend Encounter, sebelum worker resource |
| Dashboard | Manager → Integrasi SatuSehat → tab **DICOM Router** → kartu **Kirim Ulang Resource** → **↻ Muat resource belum terkirim** → pilih baris / **Kirim ulang (batas)** |
| REST | `GET /satusehat/resources/unsent?days=7&jenis=&eselon=&tipe=`, `POST /satusehat/resources/resend` (body: `items`, `tipe`, `days`/`from`+`to`, `jenis`, `eselon`, `limit`, `delay_ms`, `dry_run`, `buat_encounter`) |
| CLI | `pacs:resend-resources [--days 7] [--from dd/mm/yyyy --to dd/mm/yyyy] [--jenis Y|N] [--eselon bpjs|non] [--tipe Condition|Obat|...] [--limit 25] [--delay-ms 1000] [--regno A,B --tipe X] [--buat-encounter] [--dry-run]` |

Audit: event `satusehat.resend_resource` (`dry_run`, `tipe`, `total`, `skipped_cooldown`,
`deferred_no_encounter`, `eligible`, `selected`, `sent`, `warning`, `failed`, `deferred`).

### Alur A4 — Generate Data (baris lokal tab resource Monitoring V2)

Tombol **Generate Data** di halaman Monitoring V2 menyiapkan baris lokal `tra_*_satusehat`
dari data SIMRS **tanpa mengirim** ke SATUSEHAT; setelah itu baris bisa dikirim lewat
**Kirim Ulang** (Alur A3). Banyak kegagalan `kirim_resource` berbunyi "data sumber tidak
ditemukan lagi di SIMRS" / "0 terkirim" karena baris lokalnya belum ada, sehingga generate
ini dijalankan otomatis sebelum kirim:

1. `POST /satu_sehat/interoperabilitas/ambil_kunjungan_generate` (`tipe`, `tgl_awal`,
   `tgl_akhir`, `jenis=Y|N`, `eselon`, `mode`=`baru`|`semua`) → `{status, total, belum,
   batas, data:[{regno, rm, nama, id_encounter, ada}]}` (`baru` = kunjungan yang belum punya
   baris lokal tipe itu, maks 500 baris per daftar).
2. Per kunjungan: Encounter → `POST /satusehat/generate_encounter_lokal/{regno}`; Obat →
   `POST /satusehat/kirim_obat/{regno}/simpan`; lainnya →
   `POST /satusehat/generate_resource/{regno}/{tipe}`. Respons legacy `[kode, judul, pesan,
   catatan[]]` (`200` = berhasil, `Peringatan` = tidak fatal) atau `OperationOutcome`
   (mis. `Patient.address` kosong = gagal data).
3. Berurutan dengan jeda `delay_ms` (default 1000 ms), batas `limit` (default 25, 0 = semua),
   antrian **bergiliran antar tipe**. Jendela tanggal otomatis berakhir **kemarin** (hari H
   tidak digenerate/dikirim; lihat Alur A2).
4. **Tiga tab tidak didukung**: `ImagingStudy`, `NutritionOrder`, `Immunization` — endpoint
   generate SIMRS membalas `Tipe resource tidak dikenal` untuk ketiganya (di halaman SIMRS
   tombolnya juga gagal); resource itu disiapkan worker masing-masing
   (`pacs:sync-radiologi`, `pacs:sync-gizi`, `pacs:sync-immunization`). Worker generate
   memproses 9 tab sisanya saja.
5. **Anti-loop**: state `data/generate-resources-state.json` per `TIPE|REGNO` dengan backoff
   yang sama; kekurangan data lokal bukan alasan mengulang tiap 15 menit.

| Cara | Detail |
|---|---|
| Cron | `12,27,42,57 * * * * … pacs:generate-resources --quiet --days 7 --limit 25 --delay-ms 1000` (`flock` global) — setelah resend resource |
| Dashboard | Manager → Integrasi SatuSehat → tab **DICOM Router** → kartu **Kirim Ulang Resource** → tombol **⚙ Generate data** |
| REST | `POST /satusehat/resources/generate` (body: `items`, `tipe`, `mode`, `days`/`from`+`to`, `jenis`, `eselon`, `limit`, `delay_ms`, `dry_run`) |
| CLI | `pacs:generate-resources [--days 7] [--from dd/mm/yyyy --to dd/mm/yyyy] [--jenis Y|N] [--eselon bpjs|non] [--tipe Condition|Obat|...] [--mode baru|semua] [--limit 25] [--delay-ms 1000] [--regno A,B --tipe X] [--dry-run]` |

Audit: event `satusehat.generate_resource` (`dry_run`, `tipe`, `mode`, `total`,
`skipped_cooldown`, `eligible`, `selected`, `generated`, `warning`, `failed`, `deferred`).

## 4. Alur B — Resource FHIR dari SIMRS ke SATUSEHAT

Pola umum semua worker resource:

1. **Tarik data SIMRS** (login sesi SIMRS; DataTables/AJAX/unduh XLSX) → simpan ke
   `data/<resource>.json` dengan kunci unik + `satusehat_sync_status` (`pending|syncing|synced|error`).
2. **Resolusi referensi**: Patient IHS (cache `data/patient-ihs-cache.json` → GET Patient by
   NIK/nik-ibu → fallback POST), Practitioner (`data/practitioner-map.json`), Encounter
   (prioritas monitoring SIMRS; RIS hanya membuat baru bila tanggal keluar > 3 hari — lihat
   [SATUSEHAT-ERESUME.md](SATUSEHAT-ERESUME.md)), KFA (master lokal `data/kfa-master.json` →
   API KFA), Location/Organization.
3. **Kirim `POST` bila belum punya ID, `PUT` bila sudah punya ID** (idempotensi juga dicek
   lewat `identifier`/GET). Hasil ID, status, pesan, dan waktu simpan dicatat ke record + log.
4. **Retry aman**: worker `auto_sync` melewati record `error` dengan galat permanen
   (`src/pacs/retry.rs`: NIK invalid, demografi tidak lengkap, Practitioner/ICD-10/KFA kosong,
   duplikat) agar kuota tidak habis; record tetap `error` sampai data SIMRS diperbaiki.

| Resource | Sumber SIMRS | Data lokal | Endpoint (manager) | Command cron |
|---|---|---|---|---|
| Composition E-Resume + resource tambahan | `e_rekammedik/tra_e_rekammedik` | `data/e-resume.json` | `GET /e-resume`, `POST /e-resume/fetch`, `POST /e-resume/{id}/detail`, `POST /e-resume/{id}/create-encounter`, `POST /e-resume/{id}/sync`, `POST /e-resume/sync` | `pacs:sync-e-resume --days 7 --limit 25` (tiap jam `:05`) |
| EpisodeOfCare (Prognas TB) | `rm_report/register_pasientb` | `data/prognas-tb.json` | `GET /prognas-tb/registrations`, `GET /prognas-tb/registrations/{id}`, `POST /prognas-tb/registrations/{id}/sync`, `GET /prognas-tb/monitoring`, `GET /prognas-tb/export` | `pacs:sync-prognas-tb --days 7 --limit 25` (tiap jam `:10`) + harian 02:00 |
| Immunization | `apotekreport/report_pengeluaranvaksin` (XLSX) | `data/immunization.json` | `GET /immunization`, `POST /immunization/fetch`, `POST /immunization/{id}/kfa`, `POST /immunization/{id}/sync`, `POST /immunization/sync` | `pacs:sync-immunization --days 7 --limit 25` (tiap jam `:15`) |
| Medication / MedicationRequest / MedicationDispense + MedicationStatement | E-Resume & RM Digital | `data/medication.json` | `GET /e-resume/{id}/medications`, `POST /e-resume/{id}/medications/fetch`, `POST /e-resume/{id}/medications/sync`, `POST /e-resume/{id}/medication-statements/fetch`, `POST /e-resume/{id}/medication-statements/sync`, `POST /kfa/download`, `POST /kfa/match` | `pacs:sync-medication --days 30 --limit 100` (tiap jam `:20`) |
| Register HIV (Encounter + Condition B20–B24) | laporan HIV SIMRS | `data/hiv-register.json` | `GET /hiv/registrations`, `POST /hiv/fetch`, `POST /hiv/sync`, `POST /hiv/registrations/{id}/sync` | `pacs:sync-hiv --days 30 --limit 50` (tiap jam `:25`) |
| NutritionOrder (Instruksi Gizi) | `gizi/transaksi_gizi` | `data/gizi-orders.json` | `GET /gizi/orders`, `POST /gizi/fetch`, `POST /gizi/orders/{id}/sync`, `POST /gizi/sync` | `pacs:sync-gizi --limit 25` (tiap jam `:30`) |
| ServiceRequest Radiologi | `radiologi2/transaksi_radiologi` | `data/radiologi-service-requests.json` | `GET /radiologi/service-requests`, `POST /radiologi/sync` | `pacs:sync-radiologi --days 7 --limit 25` (tiap jam `:35`) |

Contoh alur detail E-Resume/Encounter (aturan 3 hari, urutan POST Encounter → POST Condition →
PUT Encounter finished, mapping class/location): [SATUSEHAT-ERESUME.md](SATUSEHAT-ERESUME.md)
dan diagram [satusehat-encounter-flow.svg](satusehat-encounter-flow.svg).

Hubungan **Radiologi → DICOM Router**: `pacs:sync-radiologi` membuat `ServiceRequest` (identifier
ACSN = AccessionNumber DICOM) lebih dulu; `pacs:send-satusehat` (tiap 15 menit) hanya akan
mengirim study yang `ServiceRequest`-nya sudah ada.

## 5. Penjadwalan, koncurrency & rate limit

Dari `deploy/cron-pacs-satusehat-rust` dan `deploy/cron-pacs-prognas-rust`:

| Jadwal | Perintah | Lock |
|---|---|---|
| `*/15 * * * *` | `pacs:send-satusehat --quiet` | `data/satusehat-send.lock` (internal) |
| `2,17,32,47 * * * *` | `pacs:resend-encounters --quiet --days 30 --limit 25 --delay-ms 1000` | `flock` global |
| `7,22,37,52 * * * *` | `pacs:resend-resources --quiet --days 30 --limit 25 --delay-ms 1000` | `flock` global |
| `12,27,42,57 * * * *` | `pacs:generate-resources --quiet --days 7 --limit 25 --delay-ms 1000` | `flock` global |
| `5 * * * *` | `pacs:sync-e-resume --quiet --days 7 --limit 25` | `flock /tmp/pacs-satusehat-worker.lock` |
| `10 * * * *` | `pacs:sync-prognas-tb --quiet --days 7 --limit 25` | `flock` global |
| `15 * * * *` | `pacs:sync-immunization --quiet --days 7 --limit 25` | `flock` global |
| `20 * * * *` | `pacs:sync-medication --quiet --days 30 --limit 100` | `flock` global |
| `25 * * * *` | `pacs:sync-hiv --quiet --days 30 --limit 50` | `flock` global |
| `30 * * * *` | `pacs:sync-gizi --quiet --limit 25` | `flock` global |
| `35 * * * *` | `pacs:sync-radiologi --quiet --days 7 --limit 25` | `flock` global |
| `0 2 * * *` | `pacs:sync-prognas-tb --quiet` | `flock` global |

> Semua worker (DICOM Router + resource FHIR) aktif otomatis di `deploy/cron-pacs-satusehat-rust`
> dan `deploy/cron-pacs-prognas-rust`; tiap worker juga bisa dijalankan manual/CLI (`--force`).

- Semua worker resource berbagi **satu flock global** (`-w 1800`) sehingga berjalan berurutan;
  `pacs:send-satusehat` memakai lock sendiri dan boleh berjalan bersamaan.
- Semua worker hanya jalan bila `satusehat_enabled=true` dan SIMRS terkonfigurasi
  (`--force`/`--dry-run` melewati saklar; cron memakai `--quiet` sehingga log hanya berisi ringkasan).
- **Beban SIMRS**: semua request SIMRS berjarak minimum `PACS_SIMRS_MIN_INTERVAL_MS` (default
  `300` ms, `0` = mati) lewat slot lintas proses `data/simrs-request.slot` + `flock` (worker
  cron, dashboard, dan `pacs:resend-encounters` berbagi slot yang sama) — lihat
  `reserve_simrs_slot` di `src/pacs/satusehat.rs`.
- Request ke `api-satusehat.kemkes.go.id` di-throttle minimal 1 req/dtk per proses
  (`PACS_SATUSEHAT_MIN_INTERVAL_MS`) dan HTTP 429 di-retry maks 3x dengan jeda 60 dtk
  (`PACS_SATUSEHAT_429_RETRIES`, `PACS_SATUSEHAT_429_BACKOFF_SECS`) — lihat `src/pacs/ss_http.rs`.
- Log produksi: `/var/log/pacs-satusehat.log` (worker + DICOM) dan `/var/log/pacs-prognas.log`.
  Worker cron memakai `--quiet` sehingga log hanya berisi **baris ringkasan** per run
  (`[tgl jam] <worker>: …`, ditulis lewat `console::summary_line` — `Console::line` biasa
  dibungkam saat quiet); detail per item tetap ada di `data/audit.log` dan dashboard
  (Integrasi SatuSehat → Log Kirim).

## 6. Ringkasan, log & monitoring

- `GET /satusehat/summary` (`require_staff`) — jumlah terkirim/gagal/menunggu per resource +
  status KFA.
- `GET /satusehat/log?resource=&status=&q=&limit=` (`require_staff`) — gabungan log per record
  dari JSON store, hasil kirim ulang dari state worker (`data/resend-encounters-state.json`,
  `resend-resources-state.json`, `generate-resources-state.json`), dan event worker dari
  `data/audit.log`. `q` mencari RM / nama / regno / tipe / pesan (semua kata harus cocok,
  case-insensitive). Nama/RM entri kirim ulang diambil dari state atau cache
  `data/patient-directory.json` (`REGNO -> {rm, nama}`, diisi worker kirim ulang/generate dan
  daftar monitoring; umur entri 30 hari). `GET /satusehat/log/errors` (`require_staff`)
  mengelompokkan log gagal.
- `GET /satusehat/workers?limit=` (`require_staff`, default 15, max 50) — status semua worker
  cron yang dikenal (`satusehat.send`, `e_resume.auto_sync`, `prognas_tb.auto_sync`,
  `immunization.auto_sync`, `medication.auto_sync`, `hiv.auto_sync`, `gizi.auto_sync`,
  `radiologi.auto_sync`) + event lain yang tercatat: label, `schedule`, `last_run`,
  `last_status` (`success`/`failed`/`never`), jumlah `runs`, `age_secs`. Audit dibaca tanpa
  event `request` (termasuk `audit.log.1`); worker belum pernah jalan didulukan.
  Ditampilkan sebagai blok **Status Worker Cron** di ringkasan halaman Integrasi SatuSehat.
- `GET /satusehat/candidates`, `POST /satusehat/send` (`require_admin`).
- Dashboard manager: tab **Log Kirim** (filter resource/status/cari) dan ringkasan KFA.
- MCP `pacs-satusehat-log` memakai API key (`require_staff`) untuk `satusehat_status`,
  `satusehat_errors`, `satusehat_log_search`, `satusehat_worker_runs`.
