<?php
defined('BASEPATH') OR exit('No direct script access allowed');

/*
|--------------------------------------------------------------------------
| Konfigurasi Modul Prognas - Register Pasien TB (SITB)
|--------------------------------------------------------------------------
| Nilai kredensial dibaca dari environment server / config SIMRS yang sudah
| ada. Jangan menaruh client secret di repository/git.
*/
$config['prognas_tb_table']          = 'rm_regtb';
$config['prognas_tb_log_table']      = 'prognas_tb_sync_log';
$config['prognas_tb_patient_table']  = 'mas_pasien';
$config['prognas_tb_visit_table']    = 'reg_uniq';

// Pemetaan kolom master pasien (sesuaikan dengan skema SIMRS Anda bila beda).
// Kunci kiri = nama logis modul, nilai kanan = nama kolom di tabel.
$config['prognas_tb_patient_columns'] = array(
    'id'        => 'id_pasien',
    'rm'        => 'rm',
    'nama'      => 'nama',
    'nik'       => 'ktp',
    'jenis_kelamin' => 'jk',
    'tanggal_lahir' => 'tgl_lahir',
    'alamat'    => 'alamat',
);

// Pemetaan kolom kunjungan (reg_uniq).
$config['prognas_tb_visit_columns'] = array(
    'id'        => 'id_reguniq',
    'id_pasien' => 'id_pasien',
    'rm'        => 'rm',
    'regno'     => 'regno',
    'tanggal'   => 'tanggalreg',
    'rawat'     => 'rajal', // Y = RAJAL, N = RANAP
);

// Opsional: tabel diagnosis kunjungan untuk filter ICD-10 TB (A15–A19) pada lookup kunjungan.
// Isi nama tabel (mis. 'tra_diagnosa') dan nama kolomnya; kosongkan bila belum tahu.
$config['prognas_tb_diagnosis_table'] = '';
$config['prognas_tb_diagnosis_columns'] = array(
    'id_reguniq' => 'id_reguniq',
    'icd'        => 'icd',
);

// Endpoint SATUSEHAT (bisa dioverride env SATUSEHAT_BASE_URL / config SIMRS).
$config['prognas_satusehat_base_url']        = getenv('SATUSEHAT_BASE_URL') ?: 'https://api-satusehat.kemkes.go.id';
$config['prognas_satusehat_org_id']          = getenv('SATUSEHAT_ORG_ID') ?: '';
$config['prognas_satusehat_client_id']       = getenv('SATUSEHAT_CLIENT_ID') ?: '';
$config['prognas_satusehat_client_secret']   = getenv('SATUSEHAT_CLIENT_SECRET') ?: '';
$config['prognas_satusehat_token_cache']     = APPPATH . 'cache/prognas_satusehat_token.json';
$config['prognas_satusehat_timeout']         = 30;

// Kode type EpisodeOfCare untuk Tuberkulosis (sesuai standar SATUSEHAT).
$config['prognas_episode_type_system'] = 'http://terminology.kemkes.go.id/CodeSystem/episode-of-care-type';
$config['prognas_episode_type_code']   = 'TB';
$config['prognas_episode_type_display'] = 'Tuberkulosis';

// Endpoint monitoring SatuSehat SIMRS (untuk mengambil ID Encounter & IHS ID).
$config['prognas_simrs_ip']   = getenv('SIMRS_IP') ?: '10.4.0.22';
$config['prognas_simrs_base'] = getenv('SIMRS_BASE_URL') ?: 'http://10.4.0.22/simrs/index.php';
$config['prognas_simrs_login_user'] = getenv('SIMRS_MONITOR_USER') ?: '';
$config['prognas_simrs_login_pass'] = getenv('SIMRS_MONITOR_PASS') ?: '';
