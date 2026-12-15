# Prognas — Register Pasien TB (SITB)

Modul baru untuk SIMRS (CodeIgniter 3) yang memperluas halaman **Register Pasien TB (SITB)**
(`rm_report/register_pasientb`) dengan kalender pengobatan, status ANTI HIV, filter status
sinkronisasi, export Excel, dan integrasi **SATUSEHAT EpisodeOfCare** (POST/PUT).

Karena source code SIMRS tidak berada di mesin pengembangan ini, modul dikemas siap-copy
mengikuti struktur CodeIgniter 3 dan skema tabel SIMRS (`dbpatrol`) yang sudah ada.

## Struktur file

```
prognas-tb/
├── application/
│   ├── config/prognas_tb.php
│   ├── controllers/Prognas_tb.php
│   ├── libraries/
│   │   ├── Simrs_satusehat_monitoring.php
│   │   └── Satusehat_episode_of_care.php
│   ├── models/Prognas_tb_model.php
│   └── views/prognas_tb/index.php
├── assets/prognas_tb/
│   ├── prognas_tb.js
│   └── prognas_tb.css
└── sql/2026_12_15_prognas_register_tb_sitb.sql
```

## Cara pasang di server SIMRS (`10.4.0.22`)

1. Backup database `dbpatrol` lalu jalankan migrasi:
   `sql/2026_12_15_prognas_register_tb_sitb.sql`.
   Migrasi menambah kolom pada `rm_regtb` (termasuk `satusehat_episode_of_care_id` dan
   `satusehat_sync_status`) serta membuat tabel log `prognas_tb_sync_log`.
2. Copy folder `application/*` ke `application/` SIMRS (merge, jangan overwrite controller
   `rm_report.php` yang sudah ada).
3. Copy `assets/prognas_tb/` ke folder asset publik SIMRS (`asset/prognas_tb/`).
4. Tambahkan menu di sidebar **Prognas** / laporan rawat jalan:
   ```html
   <a href="<?= site_url('prognas_tb'); ?>">Prognas - Register Pasien TB (SITB)</a>
   ```
   URL modul: `http://10.4.0.22/simrs/index.php/prognas_tb`.
5. Isi konfigurasi environment server (jangan simpan di repo):
   - `SATUSEHAT_ORG_ID` (mis. `100149111`)
   - `SATUSEHAT_CLIENT_ID`, `SATUSEHAT_CLIENT_SECRET`
   - `SIMRS_MONITOR_USER`, `SIMRS_MONITOR_PASS` — akun login monitoring SatuSehat SIMRS
     (halaman `it#satusehat/monitoring_data`)
   - opsional `SIMRS_BASE_URL` (default `http://10.4.0.22/simrs/index.php`)
6. Pastikan folder `application/cache/` writable (cache token SATUSEHAT).

## Alur integrasi SATUSEHAT EpisodeOfCare

1. **Encounter & IHS ID diambil dari halaman monitoring SIMRS** lewat URL yang sudah ada:
   - `POST /simrs/index.php/home/do_login`
   - `POST /simrs/index.php/satusehat/listener_monitoring_data/`
   Kolom `id_encounter` dan `id_patient` (IHS ID) diambil dari baris monitoring yang cocok
   berdasarkan RM + No. Registrasi + tanggal registrasi. **Tidak perlu query tabel internal
   untuk Encounter/IHS.**
2. **Condition ICD-10 TB (A15–A19)** dicari di SATUSEHAT: `GET /fhir-r4/v1/Condition?encounter=Encounter/{id}`
   (fallback `tra_condition_satusehat` bila tabel tersedia di SIMRS).
3. Payload EpisodeOfCare:
   - `identifier`: `http://sys-ids.kemkes.go.id/episode-of-care/{org_id}` = **No. Reg SITB**
   - `status`: `active | on-hold | finished | cancelled`
   - `type`: Tuberkulosis (`TB`)
   - `diagnosis[0].condition.reference`: `Condition/{id}`
   - `patient.reference`: `Patient/{IHS ID}`
   - `managingOrganization.reference`: `Organization/{org_id}`
   - `period.start`: tanggal registrasi (`tanggal_reg`), `period.end` bila `finished`/`cancelled`
4. **POST** bila `satusehat_episode_of_care_id` kosong, **PUT** ke `EpisodeOfCare/{id}` bila
   sudah ada. Hasil & error disimpan di `satusehat_sync_status/message` dan `prognas_tb_sync_log`.
5. Pesan error jelas bila:
   - NIK/KTP belum valid 16 digit → arahkan ke **Edit No KTP**
   - IHS ID tidak ada di monitoring/pasien SATUSEHAT
   - Encounter belum terkirim di monitoring SIMRS
   - Condition ICD-10 TB belum tersedia di SATUSEHAT
   - Client ID/Secret/OAuth SATUSEHAT gagal

## Catatan penyesuaian kolom

`application/config/prognas_tb.php` memuat pemetaan kolom master pasien (`mas_pasien`) dan
kunjungan (`reg_uniq`). Bila nama kolom di SIMRS berbeda (mis. `jk`/`jenis_kelamin`, `ktp`/`nik`,
`tgl_lahir`/`tanggal_lahir`), cukup ubah pemetaan di config, tidak perlu mengubah model/controller.

## Validasi yang sudah dijalankan

- `php -l` seluruh file PHP modul: bersih.
- Uji library monitoring ke SIMRS live: login OK, `find_encounter('A013267','A261202635','2026-12-07','RAJAL')`
  menghasilkan `encounter=329f6ecc-…` dan `ihs=P00987486282`.
- Uji payload builder EpisodeOfCare (identifier, type TB, diagnosis Condition, patient, period): OK.
