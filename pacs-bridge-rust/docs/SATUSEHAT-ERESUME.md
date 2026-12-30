# Catatan Teknis — E-Resume, Encounter & Composition SATUSEHAT (RIS Rust)

Dokumen ini menjelaskan alur yang **sudah berjalan** di `pacs-bridge-rust` agar agen/developer
tidak salah membuat Encounter dobel atau melanggar aturan prioritas SIMRS.

## 1. Aturan wajib (jangan dilanggar)

1. **Prioritas Encounter SIMRS.** Sebelum RIS membuat Encounter, cek
   `simrs_find_encounter(rm, regno, tanggal, "RANAP")` ke monitoring SIMRS.
   Jika SIMRS sudah punya ID Encounter → pakai ulang (`reused-simrs`), **jangan POST baru**.
2. **Batas umur 3 hari.** Encounter baru oleh RIS hanya boleh dibuat jika tanggal keluar/verifikasi
   E-Resume **sudah lebih dari 3 hari** (implementasi: `tanggal <= hari ini - 4 hari`).
   Jika belum → status `deferred`, pesan *“Encounter ditunda: … Prioritaskan pembuatan Encounter
   dari SIMRS.”* Jangan paksa buat.
3. **Jangan dobel.** Sebelum membuat Encounter, RIS juga cek SATUSEHAT
   `GET /Encounter?subject=Patient/{ihs}` dan mencocokkan `identifier` regno atau `class + periode`.
   Record yang sudah punya `satusehat_encounter_id` langsung memakai ID itu.
4. **Encounter finished wajib diagnosis.** Validator SATUSEHAT menolak `Encounter.status=finished`
   tanpa `Encounter.diagnosis`.
5. **Condition wajib reference Encounter.** Condition tidak boleh dibuat tanpa
   `Condition.encounter` (error `Reference is mandatory : Condition.encounter`).
   Karena itu urutan wajib: **POST Encounter `in-progress` → POST Condition → PUT Encounter `finished`**.
6. **Encounter SIMRS yang sudah `finished` tidak diubah.** Hanya dibaca/dipakai ulang.
   RIS tidak menghapus atau men-merge Encounter.
7. **Jangan retry record `error` secara membabi buta** saat resume range; error per record disimpan
   untuk diperbaiki manual (NIK/Patient IHS tidak ada, ICD-10 tidak valid, diagnosa kosong, dll).
8. **Tidak ada cron yang membuat Encounter.** Pembuatan hanya lewat tombol/command eksplisit.
9. **Resolusi Patient IHS berlapis.** Cache lokal (`data/patient-ihs-cache.json` per No. RM) →
   `GET /Patient?identifier=.../nik|NIK` → fallback `POST /Patient` (Create by NIK) bila data
   demografi + 4 kode wilayah Kemendagri lengkap. Bayi baru lahir (flag bayi / usia < 1 tahun dan
   NIK kosong atau sama dengan KK/NIK ibu) memakai `identifier=.../nik-ibu|NIK_IBU` +
   `birthdate`, `contact` Next-of-Kin (`code=N`), `multipleBirthInteger`, `deceasedBoolean=false`,
   dan alamat dengan extension `administrativeCode`. Jangan POST Patient bila NIK tidak valid,
   data wilayah belum lengkap, atau ditolak Dukcapil — catat status antrean, jangan retry buta.

## 2. Diagram alur

![Alur E-Resume → Encounter → Composition](satusehat-encounter-flow.svg)

```mermaid
flowchart TD
  A[Fetch E-Resume SIMRS<br/>e_rekammedik/tra_e_rekammedik] --> B[Pilih record<br/>tombol / batch / CLI]
  B --> C{satusehat_encounter_id ada?}
  C -- ya --> Z[Pakai Encounter lama]
  C -- tidak --> D{Cek monitoring SIMRS<br/>simrs_find_encounter}
  D -- ada --> Z
  D -- tidak --> E{Tgl keluar > 3 hari?}
  E -- belum --> DEF[DITUNDA - prioritaskan SIMRS]
  E -- sudah --> F[resolve_patient_ihs<br/>cache → GET NIK/nik-ibu → POST fallback]
  F --> F1{Patient IHS dapat?}
  F1 -- tidak --> ERR[Catat INVALID_NIK / INCOMPLETE_DEMOGRAPHICS /<br/>NIK_NOT_FOUND_MPI / RETRY_ERROR]
  F1 -- ya --> FP[find_practitioner + plan class/location]
  FP --> G[POST Encounter in-progress]
  G --> H[POST Condition ICD-10]
  H --> I[PUT Encounter finished + diagnosis + periode]
  I --> J[Sync Composition POST/PUT + resource tambahan]
  Z --> J
  J --> K[Simpan ID/status + ringkasan dashboard]
```

## 3. Sumber data SIMRS

| Data | Endpoint SIMRS | Catatan |
|---|---|---|
| Daftar E-Resume | `e_rekammedik/listener_lap_resume_ranap/` | filter tanggal keluar (`tgl_keluar`) |
| Detail E-Resume | `e_rekammedik/addtraresume_ranapedit` | diagnosa utama/sekunder + ICD-10 |
| Registrasi kunjungan | `registrasi_v2/listener_dt_mas_reg` | baris `mastersuin`, `kamar`, `tanggalreg`, `id_pasien` |
| Pasien by RM | `registrasi_v2/listener_dt_mas_pasien` + `registrasi_v2/addpasienedit` | ambil `id_pasien` lalu NIK (`#ktp`/`#nikk`) |
| Bayi baru lahir | `registrasi_v2/addpasienedit_bayilahir` (`parent_id` + `regno`) | `#ktp` sering sama dengan KK → deteksi bayi; cari ibu lewat `listener_dt_mas_pasien` (`cst_nama`, P, lebih tua, KK sama, NIK valid) |
| Kode wilayah Kemendagri | `satusehat/serverside_provinsi` → `serverside_kabkota` → `serverside_kecamatan` → `serverside_desa` | form SIMRS memakai ID internal select2; resolve nama wilayah ke kode tanpa titik |
| NIK dokter | `personalia_new/listener_dt_mas_karyawan` + `ambil_data_karyawan` | fallback lookup Practitioner by NIK |
| Monitoring Encounter | `simrs_find_encounter` | sumber utama reuse Encounter SIMRS |

Lookup SATUSEHAT:

- Patient by NIK: `GET /fhir-r4/v1/Patient?identifier=https://fhir.kemkes.go.id/id/nik|NIK`
- Patient bayi: `GET /fhir-r4/v1/Patient?identifier=https://fhir.kemkes.go.id/id/nik-ibu|NIK_IBU&birthdate=YYYY-MM-DD`
- Fallback pendaftaran Patient: `POST /fhir-r4/v1/Patient` (`identifier` NIK atau `nik-ibu`, `meta.profile`,
  `name`, `gender`, `birthDate`, `deceasedBoolean=false`, `multipleBirthInteger`, alamat +
  extension `administrativeCode` provinsi/kabupaten/kecamatan/kelurahan tanpa titik; bayi + `maritalStatus=S`,
  `extension` birthPlace, `contact` Next-of-Kin `code=N`). Respons `400/422` → parse `OperationOutcome`.
- Practitioner by NIK: `GET /fhir-r4/v1/Practitioner?identifier=https://fhir.kemkes.go.id/id/nik|NIK`
  (nama dikembalikan ter-mask, jadi mapping disimpan di `data/practitioner-map.json`).
- Master Location/Organization SIMRS (`satusehat/masterdata`) dipakai untuk ID Location.

## 4. Mapping class & location Encounter

| Unit SIMRS | Class | Location SATUSEHAT |
|---|---|---|
| `RANAP*` / `RAWAT INAP` / ada `kamar` | `IMP` | Gedung Rawat Inap `3a1afe88-d9e2-45fc-b23c-ee9d2a2893b8` |
| `IGD` / `GAWAT DARURAT` | `EMER` | Gedung IGD `8210b723-688b-46ea-ac9e-0a45bc80052d` |
| lainnya (poli/rawat jalan) | `AMB` | Gedung Rawat Jalan `34efd6c9-3d86-4747-98c9-a3ee693bafe1` |

Nilai `class` memakai `http://terminology.hl7.org/CodeSystem/v3-ActCode`; `serviceProvider` =
`Organization/{org_id}`; `identifier` Encounter untuk buatan RIS = nilai `regno`.

## 5. Endpoint & command

| Aksi | Endpoint / Command |
|---|---|
| Buat Encounter 1 record | `POST /e-resume/{id}/create-encounter` (`dry_run` opsional) |
| Buat Encounter batch (maks default 10) | `POST /e-resume/create-encounters` (`ids`, `limit`, `dry_run`) |
| Sync Composition 1 record | `POST /e-resume/{id}/sync` |
| Sync batch by ids | `POST /e-resume/sync` (`ids`, `limit`) |
| Range + Encounter + kirim | `pacs:sync-e-resume --from=2026-11-01 --to=2026-12-10 --create-encounter --limit=25` |
| Buat Encounter saja (range) | `pacs:create-encounters --limit=10` (`--id`, `--dry-run`) |

Catatan command:

- `--limit 0` = proses semua record sesuai filter (hati-hati; jalankan di background/layar lain).
- `pacs:sync-e-resume --from ... --to ...` memfilter `record.tanggal` (tanggal keluar), melewati
  status `synced` dan `error`.
- `create_encounter` pada record yang belum lewat 3 hari mengembalikan `action=deferred`,
  `success=false` tanpa mengubah status record menjadi error.
- Endpoint dashboard dilindungi sesi manager; CLI dijalankan di container:
  `sudo docker exec -u 33:33 pacs-bridge /app/pacs-bridge-rust <command>`.
- Ringkasan peran (role), alur kirim DICOM Router, dan resource FHIR lain:
  [SATUSEHAT-FLOW.md](SATUSEHAT-FLOW.md).

## 6. Field status & error

Field penting di `data/e-resume.json`:

- `satusehat_patient_id`, `satusehat_practitioner_id`, `satusehat_encounter_id`,
  `satusehat_condition_ids`, `satusehat_composition_id`
- `satusehat_sync_status`: `pending | syncing | synced | error`
- `satusehat_sync_message`: pesan error/sukses terakhir
- `satusehat_bridge_status`: status pengiriman/antrean `SENT | INVALID_NIK | INCOMPLETE_DEMOGRAPHICS |
  NIK_NOT_FOUND_MPI | RETRY_ERROR`
- `satusehat_bridge_http_status`, `satusehat_bridge_message` (pesan/OperationOutcome),
  `satusehat_bridge_logged_at`
- `data/patient-ihs-cache.json`: cache IHS Patient per No. RM (`source` GET/POST NIK/nik-ibu)
- `logs`: riwayat aksi (`sync`, `create-encounter`, `bridge-patient`, dll) berisi `http_status`,
  `bridge_status`, `operation_outcome`

Error yang sering muncul:

| Pesan | Penyebab / tindakan |
|---|---|
| `NIK tidak valid ...` (`INVALID_NIK`) | NIK kosong/bukan 16 digit/angka dummy (`000...`/`999...`); perbaiki master pasien |
| `Data demografi pasien belum lengkap ...` (`INCOMPLETE_DEMOGRAPHICS`) | Nama/tanggal lahir/gender/4 kode wilayah Kemendagri kosong; lengkapi master SIMRS |
| `Patient tidak ditemukan di MPI ...` (`NIK_NOT_FOUND_MPI`) | `GET /Patient` kosong dan `POST /Patient` ditolak Dukcapil; cek `OperationOutcome`, perbaiki nama/NIK/wilayah, laporkan ke RM/TPPRJ |
| `Error transport/API SatuSehat ...` (`RETRY_ERROR`) | Gangguan jaringan/429/5xx; boleh retry dengan backoff. Worker kini throttle 1 req/detik + retry otomatis 429 (env `PACS_SATUSEHAT_MIN_INTERVAL_MS`, `PACS_SATUSEHAT_429_RETRIES`, `PACS_SATUSEHAT_429_BACKOFF_SECS`) dan cron memakai satu lock global agar worker berurutan |
| `Code not found: 'O631' ...` | ICD-10 di SIMRS format tanpa titik/kode tidak valid; gunakan pemetaan kanonik `O63.1`, dsb. |
| `Diagnosa (ICD-10) E-Resume kosong` | E-Resume belum diisi diagnosa; Encounter finished tidak bisa dibuat |
| `Condition diagnosa belum tersedia` | Encounter ada tetapi Condition ICD-10 belum dikirim; cek Condition/encounter |
| `Encounter ditunda ...` | Umur kunjungan <= 3 hari; tunggu SIMRS membuat Encounter |

Gagal resolve Patient/Practitioner IHS (NIK tak ditemukan, pasien dan nakes) dicatat ke
`data/nik-not-found.json` (per record: `nama`, `no_rm`, `no_nik` wajib, `status`, `message`,
`is_nakes`, `eselon`, `logged_at`) dan direkap di `GET /satusehat/report` sebagai blok
`nik_not_found` (`{"count", "items"}`) — baris **NIK Tidak Ditemukan** + tabel kolom
**No. KTP / NIK** & **Eselon / Penjamin** di dashboard. Rentang tanggal mengikuti parameter
`days` (default 30); daftar khusus tab **Laporan NIK**: `GET /satusehat/nik-not-found?days=30`.
Kegagalan lama (status `INVALID_NIK` / `INCOMPLETE_DEMOGRAPHICS` /
`NIK_NOT_FOUND_MPI` di `data/e-resume.json`, plus pesan NIK di state worker
`resend-encounters-state.json` / `resend-resources-state.json` /
`generate-resources-state.json`) diisikan sekali dengan
`pacs-bridge-rust pacs:nik-not-found-backfill`; NIK pasien diambil dari
`data/patient-ihs-cache.json` lalu SIMRS `registrasi_v2`
(`registrasi_patient_id_by_rm` + `registrasi_patient_nik`). Untuk nakes, NIK diisi dari
SIMRS Personalia (`simrs_doctor_nik`) saat Practitioner tidak ditemukan di SATUSEHAT, atau
dibaca dari pesan SIMRS (`Data IHS Nakes Tidak Ditemukan di SATUSEHAT: NIK …, Nama (id_maskar …)`).
Worker Encounter/resource/generate mencatat pesan NIK bermasalah otomatis lewat
`NikNotFoundService::record_from_results` (status `NIK_NOT_FOUND`, `NIK_KOSONG`,
`INVALID_NIK`, `NIK_NOT_FOUND_MPI`).

## 7. File kode utama

- `src/pacs/encounter.rs` - payload Encounter/Condition, reuse detection, urutan validasi, kanonikalisasi ICD-10.
- `src/pacs/patient_resolver.rs` - struct FHIR Patient/Bundle/OperationOutcome, `PatientLookupError`, cache IHS lokal, `resolve_patient_ihs` (NIK/dewasa + `nik-ibu`/bayi + fallback `POST /Patient`).
- `src/pacs/satusehat.rs` - login/fetch SIMRS, registrasi v2, form pasien/bayi, pencarian ibu, resolve kode wilayah Kemendagri, NIK, lookup Patient/Practitioner.
- `src/pacs/eresume.rs` - service E-Resume, `create_encounter`, `send_range`, aturan 3 hari, pemetaan status bridge/OperationOutcome ke record & log.
- `src/http/handlers/eresume.rs` + `src/routes/api.rs` - endpoint.
- `src/console/sync_eresume.rs` + `src/console/create_encounters.rs` - command CLI.
- `public/dashboard.html` - tab E-Resume: tombol **Buat Encounter**, **Buat Encounter (Batch)**, **Sync SATUSEHAT**.

## 8. Checklist setelah perubahan

1. `cargo test --lib` (suite saat ini 52 pass; toolchain Windows: `+stable-x86_64-pc-windows-gnu`).
2. Cek JS dashboard: `node --check` pada isi `<script>`.
3. Deploy mengikuti `deploy/README.md`; verifikasi `/health` 200 dan `/audit` tanpa sesi 401.
4. Uji **dry-run** dulu untuk 1–3 record sebelum batch besar.
5. Jangan men-cek/klaim selesai tanpa melihat `satusehat_sync_status` dan ringkasan dashboard.
