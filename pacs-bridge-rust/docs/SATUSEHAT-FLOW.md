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
  C --> D[POST /satusehat/listener_monitoring_data/<br/>jenis=Y Rajal & N Ranap, status=Y,<br/>tgl_awal..tgl_akhir dari date_window]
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
| `35 * * * *` | `pacs:sync-radiologi --quiet --days 7 --limit 25` | `flock` global |
| ~~`5 * * * *`~~ | ~~`pacs:sync-e-resume --quiet --days 7 --limit 25`~~ (nonaktif) | `flock /tmp/pacs-satusehat-worker.lock` |
| ~~`10 * * * *`~~ | ~~`pacs:sync-prognas-tb --quiet --days 7 --limit 25`~~ (nonaktif) | `flock` global |
| ~~`15 * * * *`~~ | ~~`pacs:sync-immunization --quiet --days 7 --limit 25`~~ (nonaktif) | `flock` global |
| ~~`20 * * * *`~~ | ~~`pacs:sync-medication --quiet --days 30 --limit 100`~~ (nonaktif) | `flock` global |
| ~~`25 * * * *`~~ | ~~`pacs:sync-hiv --quiet --days 30 --limit 50`~~ (nonaktif) | `flock` global |
| ~~`30 * * * *`~~ | ~~`pacs:sync-gizi --quiet --limit 25`~~ (nonaktif) | `flock` global |
| ~~`0 2 * * *`~~ | ~~`pacs:sync-prognas-tb --quiet`~~ (nonaktif) | tanpa flock global |

> Hanya **ImagingStudy (DICOM Router)** dan **ServiceRequest radiologi** yang aktif otomatis;
> worker resource lain dinonaktifkan di `deploy/cron-pacs-satusehat-rust` dan
> `deploy/cron-pacs-prognas-rust`, tetapi masih bisa dijalankan manual/CLI (`--force`).

- Semua worker resource berbagi **satu flock global** (`-w 1800`) sehingga berjalan berurutan;
  `pacs:send-satusehat` memakai lock sendiri dan boleh berjalan bersamaan.
- Semua worker hanya jalan bila `satusehat_enabled=true` dan SIMRS terkonfigurasi
  (`--force`/`--dry-run` melewati saklar; cron memakai `--quiet` sehingga log hanya berisi ringkasan).
- Request ke `api-satusehat.kemkes.go.id` di-throttle minimal 1 req/dtk per proses
  (`PACS_SATUSEHAT_MIN_INTERVAL_MS`) dan HTTP 429 di-retry maks 3x dengan jeda 60 dtk
  (`PACS_SATUSEHAT_429_RETRIES`, `PACS_SATUSEHAT_429_BACKOFF_SECS`) — lihat `src/pacs/ss_http.rs`.
- Log produksi: `/var/log/pacs-satusehat.log` (worker + DICOM) dan `/var/log/pacs-prognas.log`.

## 6. Ringkasan, log & monitoring

- `GET /satusehat/summary` (`require_staff`) — jumlah terkirim/gagal/menunggu per resource +
  status KFA.
- `GET /satusehat/log`, `GET /satusehat/log/errors` (`require_staff`) — gabungan log per record
  dari JSON store dan event worker dari `data/audit.log`.
- `GET /satusehat/candidates`, `POST /satusehat/send` (`require_admin`).
- Dashboard manager: tab **Log Kirim** (filter resource/status/cari) dan ringkasan KFA.
- MCP `pacs-satusehat-log` memakai API key (`require_staff`) untuk `satusehat_status`,
  `satusehat_errors`, `satusehat_log_search`, `satusehat_worker_runs`.
