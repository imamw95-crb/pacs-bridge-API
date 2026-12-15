<?php
defined('BASEPATH') OR exit('No direct script access allowed');

/**
 * Ambil ID Encounter & IHS ID dari halaman monitoring SATUSEHAT SIMRS.
 *
 * Endpoint yang dipakai (sama dengan halaman
 * /simrs/index.php/it#satusehat/monitoring_data):
 *   POST {base}/home/do_login
 *   POST {base}/satusehat/listener_monitoring_data/
 *
 * Kolom aaData:
 *   0 no, 1 rm, 2 regno, 3 nama, 4 tanggalreg, 5 dpjp,
 *   6 id_pasien(lokal), 7 id_reguniq, 8 id_patient (IHS), 9 id_practitioner,
 *   10 id_encounter, 11 id_encounter_lokal, 12 class, 13 status, 14 aksi
 */
class Simrs_satusehat_monitoring
{
    protected $base;
    protected $timeout = 30;
    protected $cookies = array();
    protected $user;
    protected $pass;
    protected $ipserver;

    public function __construct($params = array())
    {
        if (function_exists('get_instance')) {
            $CI =& get_instance();
            if ($CI && isset($CI->config)) {
                $params = array_merge(array(
                    'base' => $CI->config->item('prognas_simrs_base'),
                    'user' => $CI->config->item('prognas_simrs_login_user'),
                    'pass' => $CI->config->item('prognas_simrs_login_pass'),
                    'ipserver' => $CI->config->item('prognas_simrs_ip'),
                ), $params);
            }
        }

        $base = rtrim((string) (isset($params['base']) ? $params['base'] : ''), '/');
        $this->base = $base !== '' ? $base : 'http://10.4.0.22/simrs/index.php';
        $this->timeout = isset($params['timeout']) ? (int) $params['timeout'] : 30;
        $this->user = isset($params['user']) ? (string) $params['user'] : '';
        $this->pass = isset($params['pass']) ? (string) $params['pass'] : '';
        $this->ipserver = isset($params['ipserver']) ? (string) $params['ipserver'] : '';
        if ($this->ipserver === '') {
            $host = parse_url($this->base, PHP_URL_HOST);
            $this->ipserver = $host ?: '10.4.0.22';
        }
    }

    public function login($user = null, $pass = null)
    {
        if ($user !== null) $this->user = (string) $user;
        if ($pass !== null) $this->pass = (string) $pass;
        if ($this->user === '' || $this->pass === '') {
            return array('success' => false, 'message' => 'Username/password monitoring SIMRS belum diisi.');
        }

        $this->cookies = array();
        $result = $this->http('POST', $this->base . '/home/do_login', array(
            'ipserver' => $this->ipserver,
            'username' => $this->user,
            'password' => $this->pass,
        ), false);

        if (!$result['success']) {
            return array('success' => false, 'message' => 'Koneksi ke SIMRS gagal: ' . $result['error']);
        }
        if ($result['status'] < 200 || $result['status'] >= 400) {
            return array('success' => false, 'message' => 'Login SIMRS gagal (HTTP ' . $result['status'] . ').');
        }
        if (empty($this->cookies)) {
            return array('success' => false, 'message' => 'Login SIMRS tidak menghasilkan cookie sesi.');
        }

        $logged_in = false;
        foreach ($this->cookies as $value) {
            if (strpos($value, 'logged_in') !== false) {
                $logged_in = true;
                break;
            }
        }
        if (!$logged_in) {
            return array('success' => false, 'message' => 'Login SIMRS ditolak — periksa username/password monitoring.');
        }

        return array('success' => true, 'message' => 'OK');
    }

    /**
     * Ambil baris monitoring SATUSEHAT untuk rentang tanggal (dd/mm/yyyy).
     * $jenis: 'Y' = Rajal, 'N' = Ranap. $status: 'Y' = Terkirim, '' = semua.
     */
    public function fetch_monitoring($tgl_awal, $tgl_akhir, $jenis = 'Y', $status = 'Y')
    {
        $rows = array();
        $start = 0;
        $echo = 1;
        $page_size = 1000;

        while ($echo <= 100) {
            $form = array(
                'sEcho' => $echo,
                'iDisplayStart' => $start,
                'iDisplayLength' => $page_size,
                'iColumns' => 15,
                'sColumns' => '',
                'sSearch' => '',
                'bRegex' => 'false',
                'iSortingCols' => 0,
                'tgl_awal' => $tgl_awal,
                'tgl_akhir' => $tgl_akhir,
                'jenis' => $jenis,
                'eselon' => '',
                'status' => $status,
            );
            for ($i = 0; $i < 15; $i++) {
                $form['mDataProp_' . $i] = $i;
                $form['sSearch_' . $i] = '';
                $form['bRegex_' . $i] = 'false';
                $form['bSearchable_' . $i] = 'true';
                $form['bSortable_' . $i] = 'true';
            }

            $result = $this->http('POST', $this->base . '/satusehat/listener_monitoring_data/', $form, true);
            if (!$result['success']) {
                return array('success' => false, 'message' => 'Koneksi ke monitoring SIMRS gagal: ' . $result['error']);
            }
            $decoded = json_decode($result['body'], true);
            if (!is_array($decoded)) {
                return array('success' => false, 'message' => 'Respons monitoring SIMRS bukan JSON (HTTP ' . $result['status'] . ') — periksa sesi/login.');
            }

            $page = isset($decoded['aaData']) && is_array($decoded['aaData']) ? $decoded['aaData'] : array();
            $total = isset($decoded['iTotalDisplayRecords']) ? (int) $decoded['iTotalDisplayRecords'] : 0;
            if (empty($page)) {
                break;
            }

            foreach ($page as $raw) {
                $row = $this->normalize_row($raw);
                if ($row !== null) $rows[] = $row;
            }

            $start += count($page);
            $echo++;
            if ($total > 0 && $start >= $total) break;
        }

        return array('success' => true, 'rows' => $rows);
    }

    /**
     * Cari Encounter SATUSEHAT untuk pasien berdasarkan RM + Regno + tanggal registrasi.
     * Mengembalikan row monitoring (id_encounter, id_patient/IHS, class, dll) atau null.
     */
    public function find_encounter($rm, $regno, $tanggal_reg, $jenis_layanan = 'RAJAL')
    {
        $rm = trim((string) $rm);
        $regno = trim((string) $regno);
        $tanggal_reg = trim((string) $tanggal_reg);
        if ($rm === '' && $regno === '') {
            return array('success' => false, 'message' => 'No. RM / No. Registrasi kosong.');
        }

        $ymd = $this->normalize_date_ymd($tanggal_reg);
        if ($ymd === '') {
            return array('success' => false, 'message' => 'Tanggal registrasi tidak valid.');
        }

        $jenis = strtoupper(trim((string) $jenis_layanan)) === 'RANAP' ? 'N' : 'Y';

        if ($this->user === '' || $this->pass === '') {
            return array('success' => false, 'message' => 'Kredensial monitoring SIMRS belum diisi (env SIMRS_MONITOR_USER / SIMRS_MONITOR_PASS).');
        }
        $login = $this->login();
        if (!$login['success']) return $login;

        $windows = array(
            array($ymd, $ymd),
            array($this->add_days_ymd($ymd, -1), $this->add_days_ymd($ymd, 2)),
            array($this->add_days_ymd($ymd, -7), $this->add_days_ymd($ymd, 7)),
        );

        foreach ($windows as $idx => $window) {
            $from = $this->ymd_to_dmy($window[0]);
            $to = $this->ymd_to_dmy($window[1]);
            $res = $this->fetch_monitoring($from, $to, $jenis, 'Y');
            if (!$res['success']) return $res;

            $fallback = null;
            foreach ($res['rows'] as $row) {
                if ($rm !== '' && strcasecmp($row['rm'], $rm) !== 0) continue;
                if ($regno !== '' && strcasecmp($row['regno'], $regno) !== 0) continue;
                if ($row['id_encounter'] === '') continue;

                // Window pertama (tanggal persis) langsung dipakai bila cocok.
                if ($idx === 0) return array('success' => true, 'row' => $row);
                if ($fallback === null) $fallback = $row;
            }
            if ($fallback !== null) return array('success' => true, 'row' => $fallback);
        }

        return array('success' => true, 'row' => null);
    }

    protected function normalize_row($raw)
    {
        if (!is_array($raw)) return null;
        $cell = function ($index) use ($raw) {
            if (!isset($raw[$index]) || $raw[$index] === null) return '';
            if (is_array($raw[$index])) return '';
            return trim((string) $raw[$index]);
        };

        $id_encounter = $cell(10);
        if ($id_encounter === '' || strcasecmp($id_encounter, 'null') === 0) return null;

        return array(
            'rm' => $cell(1),
            'regno' => $cell(2),
            'nama' => $cell(3),
            'tanggalreg' => $cell(4),
            'dpjp' => $cell(5),
            'id_pasien_lokal' => $cell(6),
            'id_reguniq' => $cell(7),
            'id_patient' => $cell(8),
            'id_practitioner' => $cell(9),
            'id_encounter' => $id_encounter,
            'id_encounter_lokal' => $cell(11),
            'class' => $cell(12),
            'status' => $cell(13),
        );
    }

    protected function http($method, $url, $form, $with_cookie)
    {
        $ch = curl_init();
        $headers = array('X-Requested-With: XMLHttpRequest');
        if ($with_cookie && !empty($this->cookies)) {
            $pairs = array();
            foreach ($this->cookies as $name => $value) $pairs[] = $name . '=' . $value;
            $headers[] = 'Cookie: ' . implode('; ', $pairs);
        }

        curl_setopt_array($ch, array(
            CURLOPT_URL => $url,
            CURLOPT_RETURNTRANSFER => true,
            CURLOPT_FOLLOWLOCATION => false,
            CURLOPT_CONNECTTIMEOUT => $this->timeout,
            CURLOPT_TIMEOUT => $this->timeout,
            CURLOPT_CUSTOMREQUEST => $method,
            CURLOPT_HTTPHEADER => $headers,
            CURLOPT_POSTFIELDS => http_build_query($form),
            CURLOPT_HEADERFUNCTION => array($this, 'capture_header'),
        ));

        $body = curl_exec($ch);
        $error = curl_error($ch);
        $status = (int) curl_getinfo($ch, CURLINFO_HTTP_CODE);
        curl_close($ch);

        if ($body === false) {
            return array('success' => false, 'status' => 0, 'body' => '', 'error' => $error ?: 'curl error');
        }

        return array('success' => true, 'status' => $status, 'body' => (string) $body, 'error' => '');
    }

    public function capture_header($ch, $header)
    {
        $len = strlen($header);
        if (stripos($header, 'set-cookie:') === 0) {
            $value = trim(substr($header, 11));
            // Header gabungan dapat berisi beberapa cookie dipisah koma.
            foreach (explode(',', $value) as $part) {
                $first = trim(explode(';', $part, 2)[0]);
                $eq = strpos($first, '=');
                if ($eq === false) continue;
                $name = trim(substr($first, 0, $eq));
                if ($name === '' || !preg_match('/^[A-Za-z0-9_.\-]+$/', $name)) continue;
                $this->cookies[$name] = trim(substr($first, $eq + 1));
            }
        }
        return $len;
    }

    protected function normalize_date_ymd($value)
    {
        $value = trim((string) $value);
        if (preg_match('/^(\d{4})-(\d{2})-(\d{2})/', $value, $m)) return $m[1] . $m[2] . $m[3];
        if (preg_match('/^(\d{1,2})\/(\d{1,2})\/(\d{4})$/', $value, $m)) {
            return sprintf('%04d%02d%02d', (int) $m[3], (int) $m[2], (int) $m[1]);
        }
        return '';
    }

    protected function ymd_to_dmy($ymd)
    {
        return substr($ymd, 6, 2) . '/' . substr($ymd, 4, 2) . '/' . substr($ymd, 0, 4);
    }

    protected function add_days_ymd($ymd, $days)
    {
        $dt = DateTime::createFromFormat('Ymd', $ymd);
        if (!$dt) return $ymd;
        $dt->modify(($days >= 0 ? '+' : '') . (int) $days . ' day');
        return $dt->format('Ymd');
    }
}
