<?php
defined('BASEPATH') OR exit('No direct script access allowed');

/**
 * Klien SATUSEHAT FHIR untuk resource EpisodeOfCare (TB / SITB).
 *
 * Payload mengikuti profil SATUSEHAT EpisodeOfCare:
 *  - identifier  : No. Reg SITB
 *  - status      : active / on-hold / finished / cancelled
 *  - type        : Tuberkulosis
 *  - diagnosis   : Condition ICD-10 TB (Condition sudah terhubung ke Encounter)
 *  - patient     : Patient/<IHS ID>
 *  - period      : start = tanggal reg / mulai pengobatan, end bila selesai
 */
class Satusehat_episode_of_care
{
    protected $base_url;
    protected $org_id;
    protected $client_id;
    protected $client_secret;
    protected $token_cache;
    protected $timeout = 30;
    protected $type_system;
    protected $type_code;
    protected $type_display;

    public function __construct($params = array())
    {
        if (function_exists('get_instance')) {
            $CI =& get_instance();
            if ($CI && isset($CI->config)) {
                $params = array_merge(array(
                    'base_url' => $CI->config->item('prognas_satusehat_base_url'),
                    'org_id' => $CI->config->item('prognas_satusehat_org_id'),
                    'client_id' => $CI->config->item('prognas_satusehat_client_id'),
                    'client_secret' => $CI->config->item('prognas_satusehat_client_secret'),
                    'token_cache' => $CI->config->item('prognas_satusehat_token_cache'),
                    'timeout' => $CI->config->item('prognas_satusehat_timeout'),
                    'type_system' => $CI->config->item('prognas_episode_type_system'),
                    'type_code' => $CI->config->item('prognas_episode_type_code'),
                    'type_display' => $CI->config->item('prognas_episode_type_display'),
                ), $params);
            }
        }

        $this->base_url = rtrim(isset($params['base_url']) ? (string) $params['base_url'] : '', '/');
        if ($this->base_url === '') $this->base_url = 'https://api-satusehat.kemkes.go.id';
        $this->org_id = isset($params['org_id']) ? trim((string) $params['org_id']) : '';
        $this->client_id = isset($params['client_id']) ? trim((string) $params['client_id']) : '';
        $this->client_secret = isset($params['client_secret']) ? trim((string) $params['client_secret']) : '';
        $this->token_cache = isset($params['token_cache']) ? (string) $params['token_cache'] : '';
        $this->timeout = isset($params['timeout']) ? (int) $params['timeout'] : 30;
        $this->type_system = isset($params['type_system']) ? (string) $params['type_system'] : 'http://terminology.kemkes.go.id/CodeSystem/episode-of-care-type';
        $this->type_code = isset($params['type_code']) ? (string) $params['type_code'] : 'TB';
        $this->type_display = isset($params['type_display']) ? (string) $params['type_display'] : 'Tuberkulosis';
    }

    public function build_payload($reg, $patient_ihs, $condition_id, $encounter_id = '')
    {
        $no_sitb = trim(isset($reg['no_sitb']) ? (string) $reg['no_sitb'] : '');
        $patient_ihs = trim((string) $patient_ihs);
        $condition_id = trim((string) $condition_id);
        $encounter_id = trim((string) $encounter_id);

        if ($no_sitb === '') throw new Exception('No. Reg SITB wajib diisi.');
        if ($patient_ihs === '') throw new Exception('IHS ID pasien belum tersedia.');
        if ($condition_id === '') throw new Exception('Condition ICD-10 TB (A15–A19) belum tersedia.');
        if ($encounter_id === '') throw new Exception('Encounter SATUSEHAT belum tersedia.');
        if ($this->org_id === '') throw new Exception('Organization ID SATUSEHAT belum dikonfigurasi.');

        $status = isset($reg['status_pengobatan']) ? strtolower(trim((string) $reg['status_pengobatan'])) : 'active';
        if (!in_array($status, array('active', 'on-hold', 'finished', 'cancelled'), true)) {
            $status = 'active';
        }

        $start_date = $this->first_date(array(
            isset($reg['tanggal_reg']) ? $reg['tanggal_reg'] : '',
            isset($reg['tanggal_mulai_pengobatan']) ? $reg['tanggal_mulai_pengobatan'] : '',
        ));
        $end_date = $this->first_date(array(
            isset($reg['tanggal_selesai_pengobatan']) ? $reg['tanggal_selesai_pengobatan'] : '',
        ));
        if ($start_date === '') throw new Exception('Tanggal registrasi / mulai pengobatan wajib diisi.');

        $period = array('start' => $this->to_iso_datetime($start_date));
        if (in_array($status, array('finished', 'cancelled'), true)) {
            if ($end_date === '') $end_date = date('Y-m-d');
            $period['end'] = $this->to_iso_datetime($end_date);
        }

        $nama = trim(isset($reg['nama_pasien']) ? (string) $reg['nama_pasien'] : '');

        return array(
            'resourceType' => 'EpisodeOfCare',
            'identifier' => array(
                array(
                    'system' => 'http://sys-ids.kemkes.go.id/episode-of-care/' . $this->org_id,
                    'use' => 'official',
                    'value' => $no_sitb,
                ),
            ),
            'status' => $status,
            'type' => array(
                array(
                    'coding' => array(
                        array(
                            'system' => $this->type_system,
                            'code' => $this->type_code,
                            'display' => $this->type_display,
                        ),
                    ),
                ),
            ),
            'diagnosis' => array(
                array(
                    'condition' => array('reference' => 'Condition/' . $condition_id),
                    'role' => array(
                        'coding' => array(
                            array(
                                'system' => 'http://terminology.hl7.org/CodeSystem/diagnosis-role',
                                'code' => 'DD',
                                'display' => 'Discharge diagnosis',
                            ),
                        ),
                    ),
                    'rank' => 1,
                ),
            ),
            'patient' => array(
                'reference' => 'Patient/' . $patient_ihs,
                'display' => $nama,
            ),
            'managingOrganization' => array(
                'reference' => 'Organization/' . $this->org_id,
            ),
            'period' => $period,
        );
    }

    /**
     * Kirim (POST) bila belum ada episode ID, atau perbarui (PUT) bila sudah ada.
     * $reg harus memiliki field: no_sitb, nama_pasien, tanggal_reg, status_pengobatan,
     * tanggal_mulai_pengobatan, tanggal_selesai_pengobatan, satusehat_episode_of_care_id.
     */
    public function sync($reg, $patient_ihs, $condition_id, $encounter_id)
    {
        try {
            $payload = $this->build_payload($reg, $patient_ihs, $condition_id, $encounter_id);
        } catch (Exception $e) {
            return array(
                'success' => false,
                'action' => empty($reg['satusehat_episode_of_care_id']) ? 'POST' : 'PUT',
                'http_status' => 0,
                'id' => '',
                'request' => null,
                'response' => null,
                'message' => $e->getMessage(),
            );
        }

        $episode_id = trim(isset($reg['satusehat_episode_of_care_id']) ? (string) $reg['satusehat_episode_of_care_id'] : '');
        $action = $episode_id === '' ? 'POST' : 'PUT';
        $path = $action === 'POST'
            ? '/fhir-r4/v1/EpisodeOfCare'
            : '/fhir-r4/v1/EpisodeOfCare/' . rawurlencode($episode_id);

        $token = $this->get_token();
        if ($token['success'] !== true) {
            return array(
                'success' => false, 'action' => $action, 'http_status' => 0, 'id' => $episode_id,
                'request' => $payload, 'response' => null, 'message' => $token['message'],
            );
        }

        $res = $this->request($action, $path, $payload, $token['access_token']);
        if ($res['status'] === 401) {
            // Token kedaluwarsa: ambil ulang sekali lalu ulangi.
            $token = $this->get_token(true);
            if ($token['success'] === true) {
                $res = $this->request($action, $path, $payload, $token['access_token']);
            }
        }

        $decoded = json_decode($res['body'], true);
        $success = ($res['status'] >= 200 && $res['status'] < 300) && is_array($decoded) && isset($decoded['id']);
        $new_id = $success ? (string) $decoded['id'] : $episode_id;
        $message = $success ? 'EpisodeOfCare berhasil ' . ($action === 'POST' ? 'dibuat' : 'diperbarui') . ' di SATUSEHAT.' : $this->extract_error($decoded, $res['body'], $res['status']);

        return array(
            'success' => $success,
            'action' => $action,
            'http_status' => $res['status'],
            'id' => $new_id,
            'request' => $payload,
            'response' => $decoded !== null ? $decoded : $res['body'],
            'message' => $message,
        );
    }

    /**
     * Cari Condition ICD-10 TB (A15–A19) di SATUSEHAT berdasarkan Encounter ID.
     * Dipakai supaya modul tidak perlu membaca tabel internal SIMRS.
     */
    public function find_condition_by_encounter($encounter_id, $patient_ihs = '')
    {
        $encounter_id = trim((string) $encounter_id);
        $patient_ihs = trim((string) $patient_ihs);
        if ($encounter_id === '') return '';

        $token = $this->get_token();
        if ($token['success'] !== true) return '';
        $access_token = $token['access_token'];

        $urls = array();
        if ($encounter_id !== '') {
            $urls[] = $this->base_url . '/fhir-r4/v1/Condition?encounter=' . rawurlencode('Encounter/' . $encounter_id) . '&_count=100';
        }
        if ($patient_ihs !== '') {
            $urls[] = $this->base_url . '/fhir-r4/v1/Condition?subject=' . rawurlencode('Patient/' . $patient_ihs) . '&_count=200';
        }

        foreach ($urls as $url) {
            $res = $this->get_json($url, $access_token);
            if ($res['status'] === 401) {
                $token = $this->get_token(true);
                if ($token['success'] !== true) return '';
                $access_token = $token['access_token'];
                $res = $this->get_json($url, $access_token);
            }
            if ($res['status'] < 200 || $res['status'] >= 300) continue;
            $decoded = json_decode($res['body'], true);
            if (!is_array($decoded) || empty($decoded['entry']) || !is_array($decoded['entry'])) continue;

            foreach ($decoded['entry'] as $entry) {
                $resource = isset($entry['resource']) && is_array($entry['resource']) ? $entry['resource'] : array();
                if (empty($resource['id'])) continue;
                if ($encounter_id !== '') {
                    $ref = isset($resource['encounter']['reference']) ? (string) $resource['encounter']['reference'] : '';
                    if ($ref !== '' && strpos($ref, $encounter_id) === false) continue;
                }
                if ($this->condition_is_tb($resource)) return (string) $resource['id'];
            }

            // Bila query berdasarkan encounter tidak menemukan kode TB, lanjut ke query subject.
        }

        return '';
    }

    protected function condition_is_tb($resource)
    {
        $codes = array();
        if (!empty($resource['code']['coding']) && is_array($resource['code']['coding'])) {
            foreach ($resource['code']['coding'] as $coding) {
                if (!empty($coding['code'])) $codes[] = strtoupper(trim((string) $coding['code']));
            }
        }
        if (!empty($resource['code']['text'])) $codes[] = strtoupper((string) $resource['code']['text']);
        foreach ($codes as $code) {
            if (preg_match('/^A1[5-9](\.|\b)/', $code) || strpos($code, 'TUBERCUL') !== false || strpos($code, 'TB') === 0) {
                return true;
            }
        }
        return false;
    }

    protected function get_json($url, $access_token)
    {
        $ch = curl_init($url);
        curl_setopt_array($ch, array(
            CURLOPT_RETURNTRANSFER => true,
            CURLOPT_CONNECTTIMEOUT => $this->timeout,
            CURLOPT_TIMEOUT => $this->timeout,
            CURLOPT_HTTPHEADER => array(
                'Accept: application/json',
                'Authorization: Bearer ' . $access_token,
            ),
        ));
        $body = curl_exec($ch);
        $status = (int) curl_getinfo($ch, CURLINFO_HTTP_CODE);
        curl_close($ch);
        return array('status' => $status, 'body' => $body === false ? '' : (string) $body);
    }

    public function get_token($force = false)
    {
        if ($this->client_id === '' || $this->client_secret === '') {
            return array('success' => false, 'message' => 'Client ID / Client Secret SATUSEHAT belum dikonfigurasi.');
        }

        if (!$force && $this->token_cache !== '' && is_file($this->token_cache)) {
            $cached = json_decode((string) @file_get_contents($this->token_cache), true);
            if (is_array($cached) && !empty($cached['access_token']) && (isset($cached['expires_at']) && (int) $cached['expires_at'] > time() + 60)) {
                return array('success' => true, 'access_token' => $cached['access_token'], 'message' => 'cache');
            }
        }

        $url = $this->base_url . '/oauth2/v1/accesstoken?grant_type=client_credentials';
        $ch = curl_init($url);
        curl_setopt_array($ch, array(
            CURLOPT_RETURNTRANSFER => true,
            CURLOPT_POST => true,
            CURLOPT_POSTFIELDS => http_build_query(array(
                'client_id' => $this->client_id,
                'client_secret' => $this->client_secret,
            )),
            CURLOPT_CONNECTTIMEOUT => $this->timeout,
            CURLOPT_TIMEOUT => $this->timeout,
            CURLOPT_HTTPHEADER => array('Accept: application/json'),
        ));
        $body = curl_exec($ch);
        $error = curl_error($ch);
        $status = (int) curl_getinfo($ch, CURLINFO_HTTP_CODE);
        curl_close($ch);

        if ($body === false) {
            return array('success' => false, 'message' => 'Koneksi ke API SATUSEHAT gagal: ' . $error);
        }
        $decoded = json_decode($body, true);
        if ($status < 200 || $status >= 300 || !is_array($decoded) || empty($decoded['access_token'])) {
            return array('success' => false, 'message' => 'Autentikasi API SATUSEHAT gagal (HTTP ' . $status . ').');
        }

        $expires = isset($decoded['expires_in']) ? (int) $decoded['expires_in'] : 3600;
        if ($this->token_cache !== '') {
            $dir = dirname($this->token_cache);
            if (!is_dir($dir)) @mkdir($dir, 0755, true);
            @file_put_contents($this->token_cache, json_encode(array(
                'access_token' => $decoded['access_token'],
                'expires_at' => time() + $expires,
            )));
        }

        return array('success' => true, 'access_token' => $decoded['access_token'], 'message' => 'OK');
    }

    protected function request($method, $path, $payload, $access_token)
    {
        $url = $this->base_url . $path;
        $body_json = json_encode($payload);
        $ch = curl_init($url);
        curl_setopt_array($ch, array(
            CURLOPT_RETURNTRANSFER => true,
            CURLOPT_CUSTOMREQUEST => $method,
            CURLOPT_POSTFIELDS => $body_json,
            CURLOPT_CONNECTTIMEOUT => $this->timeout,
            CURLOPT_TIMEOUT => $this->timeout,
            CURLOPT_HTTPHEADER => array(
                'Accept: application/json',
                'Content-Type: application/json',
                'Authorization: Bearer ' . $access_token,
            ),
        ));
        $body = curl_exec($ch);
        $error = curl_error($ch);
        $status = (int) curl_getinfo($ch, CURLINFO_HTTP_CODE);
        curl_close($ch);

        if ($body === false) {
            return array('status' => 0, 'body' => '', 'error' => $error);
        }
        return array('status' => $status, 'body' => (string) $body, 'error' => '');
    }

    protected function extract_error($decoded, $raw_body, $status)
    {
        if (is_array($decoded)) {
            if (!empty($decoded['issue']) && is_array($decoded['issue'])) {
                $first = reset($decoded['issue']);
                if (is_array($first)) {
                    $parts = array();
                    if (!empty($first['diagnostics'])) $parts[] = $first['diagnostics'];
                    elseif (!empty($first['details']['text'])) $parts[] = $first['details']['text'];
                    elseif (!empty($first['code'])) $parts[] = 'code=' . $first['code'];
                    if (!empty($parts)) return implode('; ', $parts);
                }
            }
            if (!empty($decoded['message'])) return (string) $decoded['message'];
        }
        $raw_body = trim((string) $raw_body);
        if (strlen($raw_body) > 300) $raw_body = substr($raw_body, 0, 300) . '…';
        return 'SATUSEHAT HTTP ' . $status . ($raw_body !== '' ? ': ' . $raw_body : '');
    }

    protected function first_date($candidates)
    {
        foreach ($candidates as $value) {
            $value = trim((string) $value);
            if ($value === '' || $value === '0000-00-00') continue;
            $ts = strtotime($value);
            if ($ts !== false) return date('Y-m-d', $ts);
        }
        return '';
    }

    protected function to_iso_datetime($date)
    {
        $ts = strtotime($date);
        if ($ts === false) $ts = time();
        return date('c', $ts);
    }
}
