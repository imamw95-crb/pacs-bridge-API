-- =====================================================================
-- Modul : Prognas - Register Pasien TB (SITB)
-- Tanggal: 2026-12-15
-- Database: dbpatrol (SIMRS RS Mitra Plumbon Patrol)
-- Catatan:
--   - Script ini memperluas tabel rm_regtb yang sudah ada (perluas, bukan
--     membuat tabel register baru) dan menambah tabel log sinkronisasi.
--   - Jalankan sekali di database SIMRS (dbpatrol). Backup dulu.
-- =====================================================================

ALTER TABLE `rm_regtb`
    ADD COLUMN `tanggal_reg` DATE NULL AFTER `tanggal_input`,
    ADD COLUMN `jenis_layanan` ENUM('RAJAL','RANAP') NOT NULL DEFAULT 'RAJAL' AFTER `tanggal_reg`,
    ADD COLUMN `rm` VARCHAR(20) NULL AFTER `id_pasien`,
    ADD COLUMN `nik` VARCHAR(16) NULL AFTER `rm`,
    ADD COLUMN `nama_pasien` VARCHAR(150) NULL AFTER `nik`,
    ADD COLUMN `jenis_kelamin` CHAR(1) NULL AFTER `nama_pasien`,
    ADD COLUMN `tanggal_lahir` DATE NULL AFTER `jenis_kelamin`,
    ADD COLUMN `alamat` TEXT NULL AFTER `tanggal_lahir`,
    ADD COLUMN `status_anti_hiv` ENUM('BELUM_TES','NEGATIF','POSITIF','TIDAK_DIKETAHUI') NOT NULL DEFAULT 'BELUM_TES' AFTER `anti_hiv`,
    ADD COLUMN `status_pengobatan` ENUM('active','on-hold','finished','cancelled') NOT NULL DEFAULT 'active' AFTER `status_anti_hiv`,
    ADD COLUMN `tanggal_mulai_pengobatan` DATE NULL AFTER `status_pengobatan`,
    ADD COLUMN `tanggal_selesai_pengobatan` DATE NULL AFTER `tanggal_mulai_pengobatan`,
    ADD COLUMN `satusehat_patient_id` VARCHAR(25) NULL AFTER `tanggal_selesai_pengobatan`,
    ADD COLUMN `satusehat_encounter_id` VARCHAR(100) NULL AFTER `satusehat_patient_id`,
    ADD COLUMN `satusehat_condition_id` VARCHAR(100) NULL AFTER `satusehat_encounter_id`,
    ADD COLUMN `satusehat_episode_of_care_id` VARCHAR(100) NULL AFTER `satusehat_condition_id`,
    ADD COLUMN `satusehat_sync_status` ENUM('pending','syncing','synced','error') NOT NULL DEFAULT 'pending' AFTER `satusehat_episode_of_care_id`,
    ADD COLUMN `satusehat_sync_message` TEXT NULL AFTER `satusehat_sync_status`,
    ADD COLUMN `satusehat_synced_at` DATETIME NULL AFTER `satusehat_sync_message`,
    ADD INDEX `idx_prognas_tb_tanggal_reg` (`tanggal_reg`),
    ADD INDEX `idx_prognas_tb_no_sitb` (`no_sitb`),
    ADD INDEX `idx_prognas_tb_sync_status` (`satusehat_sync_status`),
    ADD INDEX `idx_prognas_tb_pasien` (`id_pasien`, `id_reguniq`);

CREATE TABLE IF NOT EXISTS `prognas_tb_sync_log` (
    `id_log` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT,
    `id_regtb` INT(11) NOT NULL,
    `action` VARCHAR(10) NOT NULL DEFAULT 'POST',
    `resource` VARCHAR(50) NOT NULL DEFAULT 'EpisodeOfCare',
    `episode_of_care_id` VARCHAR(100) NULL,
    `http_status` INT NULL,
    `success` TINYINT(1) NOT NULL DEFAULT 0,
    `message` TEXT NULL,
    `request_json` LONGTEXT NULL,
    `response_json` LONGTEXT NULL,
    `created_by` VARCHAR(100) NULL,
    `created_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (`id_log`),
    KEY `idx_prognas_tb_log_regtb` (`id_regtb`, `created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

-- Backfill snapshot field dari data lama (opsional, aman dijalankan setelah ALTER).
-- Sesuaikan nama kolom master pasien bila berbeda di SIMRS Anda.
-- UPDATE rm_regtb r
-- JOIN mas_pasien p ON p.id_pasien = r.id_pasien
-- SET r.nik = COALESCE(NULLIF(r.nik, ''), p.ktp),
--     r.nama_pasien = COALESCE(NULLIF(r.nama_pasien, ''), p.nama)
-- WHERE r.aktif = 1;
