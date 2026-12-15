<?php
defined('BASEPATH') OR exit('No direct script access allowed');

/**
 * Prognas - Register Pasien TB (SITB)
 * Backend AJAX/API untuk modul register TB + sinkronisasi EpisodeOfCare SATUSEHAT.
 */
class Prognas_tb extends CI_Controller
{
    public function __construct()
    {
        parent::__construct();
        $this->load->model('prognas_tb_model');
        $this->load->helper(array('url', 'form'));
        $this->load->config('prognas_tb');
    }

    protected function user()
    {
        $nama = $this->session->userdata('nama_sess');
        if (!$nama) $nama = $this->session->userdata('username_sess');
        $id = $this->session->userdata('id_login_sess');
        return array('nama' => $nama ?: 'system', 'id' => $id ?: 0);
    }

    protected function is_logged_in()
    {
        return (bool) ($this->session->userdata('logged_in') || $this->session->userdata('username_sess'));
    }

    protected function require_login()
    {
        if ($this->is_logged_in()) return true;
        if ($this->input->is_ajax_request() || $this->input->method() === 'post') {
            $this->_json(array('success' => false, 'message' => 'Sesi login berakhir. Silakan login ulang.'), 401);
            exit;
        }
        redirect(base_url('index.php'));
        exit;
    }

    protected function _json($data, $status = 200)
    {
        $this->output
            ->set_status_header($status)
            ->set_content_type('application/json', 'utf-8')
            ->set_output(json_encode($data, JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES));
    }

    public function index()
    {
        $this->require_login();
        $data = array(
            'title' => 'Prognas - Register Pasien TB (SITB)',
            'user' => $this->user(),
        );
        $this->load->view('prognas_tb/index', $data);
    }

    /**
     * DataTables server-side: GET/POST /prognas_tb/get_data
     */
    public function get_data()
    {
        $this->require_login();
        $source = $this->input->method() === 'post' ? $this->input->post() : $this->input->get();
        $filters = $this->_filters($source);

        $start = $this->_param($source, array('start', 'iDisplayStart'), 0);
        $length = $this->_param($source, array('length', 'iDisplayLength'), 10);
        if ((int) $length === -1) $length = 1000;

        $order_col = 'tanggal_reg';
        $order_dir = 'desc';
        if (!empty($source['order'][0]['column'])) {
            $columns = array('tanggal_reg', 'rm', 'nama', 'nik', 'no_sitb', 'jenis_layanan', 'satusehat_sync_status');
            $idx = (int) $source['order'][0]['column'];
            if (isset($columns[$idx])) $order_col = $columns[$idx];
            if (!empty($source['order'][0]['dir'])) $order_dir = $source['order'][0]['dir'];
        } elseif (!empty($source['iSortCol_0'])) {
            $columns = array('tanggal_reg', 'rm', 'nama', 'nik', 'no_sitb', 'jenis_layanan', 'satusehat_sync_status');
            $idx = (int) $source['iSortCol_0'];
            if (isset($columns[$idx])) $order_col = $columns[$idx];
            if (!empty($source['sSortDir_0'])) $order_dir = $source['sSortDir_0'];
        }

        $res = $this->prognas_tb_model->datatable($filters, (int) $start, (int) $length, $order_col, $order_dir);
        $rows = array();
        $no = (int) $start;
        foreach ($res['rows'] as $row) {
            $no++;
            $rows[] = $this->_format_row($row, $no);
        }

        $this->_json(array(
            'draw' => (int) $this->_param($source, array('draw', 'sEcho'), 1),
            'recordsTotal' => (int) $res['total'],
            'recordsFiltered' => (int) $res['filtered'],
            'data' => $rows,
        ));
    }

    /**
     * Detail satu baris + log sync SATUSEHAT (expand).
     * GET /prognas_tb/detail/{id}
     */
    public function detail($id = 0)
    {
        $this->require_login();
        $row = $this->prognas_tb_model->get_row($id);
        if (!$row) {
            $this->_json(array('success' => false, 'message' => 'Data registrasi TB tidak ditemukan.'), 404);
            return;
        }
        $logs = $this->prognas_tb_model->get_logs($id, 20);
        $log_rows = array();
        foreach ($logs as $log) {
            $log_rows[] = array(
                'id_log' => (int) $log['id_log'],
                'action' => $log['action'],
                'http_status' => (int) $log['http_status'],
                'success' => (int) $log['success'] === 1,
                'message' => $log['message'],
                'episode_of_care_id' => $log['episode_of_care_id'],
                'created_by' => $log['created_by'],
                'created_at' => $this->_format_dt($log['created_at']),
            );
        }
        $this->_json(array(
            'success' => true,
            'row' => $this->_format_row($row, 0, true),
            'logs' => $log_rows,
        ));
    }

    /**
     * Cari pasien master / kunjungan untuk form Tambah.
     * GET/POST /prognas_tb/lookup_pasien?mode=master|kunjungan&q=...&jenis=RAJAL|RANAP
     */
    public function lookup_pasien()
    {
        $this->require_login();
        $mode = strtolower(trim((string) $this->input->get_post('mode')));
        if ($mode !== 'kunjungan') $mode = 'master';
        $q = trim((string) $this->input->get_post('q'));
        $jenis = trim((string) $this->input->get_post('jenis'));
        $rows = $this->prognas_tb_model->lookup_pasien($mode, $q, $jenis, 50);
        $out = array();
        foreach ($rows as $r) {
            $out[] = array(
                'id_pasien' => isset($r['id_pasien']) ? (int) $r['id_pasien'] : 0,
                'id_reguniq' => isset($r['id_reguniq']) ? (int) $r['id_reguniq'] : 0,
                'rm' => isset($r['rm']) ? $r['rm'] : '',
                'nama' => isset($r['nama']) ? $r['nama'] : '',
                'nik' => isset($r['nik']) ? $r['nik'] : '',
                'jenis_kelamin' => isset($r['jenis_kelamin']) ? $r['jenis_kelamin'] : '',
                'tanggal_lahir' => isset($r['tanggal_lahir']) ? $this->_format_date($r['tanggal_lahir']) : '',
                'alamat' => isset($r['alamat']) ? $r['alamat'] : '',
                'regno' => isset($r['regno']) ? $r['regno'] : '',
                'tanggal_reg' => isset($r['tanggalreg']) ? $this->_format_date($r['tanggalreg']) : '',
                'jenis_layanan' => isset($r['rajal']) && strtoupper($r['rajal']) === 'N' ? 'RANAP' : 'RAJAL',
            );
        }
        $this->_json(array('success' => true, 'rows' => $out));
    }

    public function add()
    {
        $this->require_login();
        $data = $this->_collect_input();
        $err = $this->_validate_required($data);
        if ($err !== '') {
            $this->_json(array('success' => false, 'message' => $err), 400);
            return;
        }
        if ($this->prognas_tb_model->exists_no_sitb($data['no_sitb'])) {
            $this->_json(array('success' => false, 'message' => 'No. Reg SITB sudah terdaftar.'), 409);
            return;
        }
        $id = $this->prognas_tb_model->add($data, $this->user());
        $this->_json(array('success' => true, 'message' => 'Data register TB berhasil disimpan.', 'id_regtb' => $id));
    }

    public function edit()
    {
        $this->require_login();
        $id = (int) $this->input->post('id_regtb');
        if ($id <= 0) {
            $this->_json(array('success' => false, 'message' => 'ID registrasi TB tidak valid.'), 400);
            return;
        }
        $data = $this->_collect_input();
        $err = $this->_validate_required($data);
        if ($err !== '') {
            $this->_json(array('success' => false, 'message' => $err), 400);
            return;
        }
        if ($this->prognas_tb_model->exists_no_sitb($data['no_sitb'], $id)) {
            $this->_json(array('success' => false, 'message' => 'No. Reg SITB sudah dipakai data lain.'), 409);
            return;
        }
        $this->prognas_tb_model->update($id, $data, $this->user());
        $this->_json(array('success' => true, 'message' => 'Data registrasi TB diperbarui.'));
    }

    public function edit_ktp()
    {
        $this->require_login();
        $id = (int) $this->input->post('id_regtb');
        $nik = trim((string) $this->input->post('nik'));
        $res = $this->prognas_tb_model->update_ktp($id, $nik, $this->user());
        $this->_json($res, !empty($res['success']) ? 200 : 400);
    }

    public function edit_antihiv()
    {
        $this->require_login();
        $id = (int) $this->input->post('id_regtb');
        $status = trim((string) $this->input->post('status_anti_hiv'));
        $allowed = array('BELUM_TES', 'NEGATIF', 'POSITIF', 'TIDAK_DIKETAHUI');
        if (!in_array(strtoupper($status), $allowed, true)) {
            $this->_json(array('success' => false, 'message' => 'Status ANTI HIV tidak valid.'), 400);
            return;
        }
        $res = $this->prognas_tb_model->update_antihiv($id, $status, $this->user());
        $this->_json($res);
    }

    /**
     * POST /prognas_tb/sync_episode/{id}
     */
    public function sync_episode($id = 0)
    {
        $this->require_login();
        $res = $this->prognas_tb_model->sync_episode_of_care((int) $id, $this->user());
        $this->_json($res);
    }

    /**
     * Export Excel sesuai filter aktif (format .xls/HTML, tanpa dependency library).
     */
    public function export()
    {
        $this->require_login();
        $source = $this->input->method() === 'post' ? $this->input->post() : $this->input->get();
        $filters = $this->_filters($source);
        $rows = $this->prognas_tb_model->export_rows($filters);

        $filename = 'Register_Pasien_TB_SITB_' . date('Ymd_His') . '.xls';
        header('Content-Type: application/vnd.ms-excel; charset=utf-8');
        header('Content-Disposition: attachment; filename="' . $filename . '"');
        echo "\xEF\xBB\xBF";
        echo '<html><head><meta charset="utf-8"></head><body>';
        echo '<h3>Register Pasien TB (SITB)</h3>';
        echo '<table border="1" cellspacing="0" cellpadding="4"><thead><tr>';
        $heads = array('No', 'Tgl. Reg', 'RM', 'Nama', 'KTP/NIK', 'JenKel', 'Tgl. Lahir', 'Usia', 'Alamat', 'ICD', 'Diagnosa', 'No. Reg SITB', 'Jenis', 'Status ANTI HIV', 'Status SATUSEHAT', 'ID EpisodeOfCare');
        foreach ($heads as $h) echo '<th>' . html_escape($h) . '</th>';
        echo '</tr></thead><tbody>';
        $no = 0;
        foreach ($rows as $row) {
            $no++;
            echo '<tr>';
            echo '<td>' . $no . '</td>';
            echo '<td>' . html_escape($this->_format_date($row['tanggal_reg'])) . '</td>';
            echo '<td>' . html_escape($row['rm']) . '</td>';
            echo '<td>' . html_escape($row['nama']) . '</td>';
            echo '<td style="mso-number-format:\'@\'">' . html_escape($row['nik']) . '</td>';
            echo '<td>' . html_escape($this->_jk_label($row['jenis_kelamin'])) . '</td>';
            echo '<td>' . html_escape($this->_format_date($row['tanggal_lahir'])) . '</td>';
            echo '<td>' . html_escape($this->_usia($row['tanggal_lahir'])) . '</td>';
            echo '<td>' . html_escape($row['alamat']) . '</td>';
            echo '<td>' . html_escape($row['icd']) . '</td>';
            echo '<td>' . html_escape($row['diagnosa']) . '</td>';
            echo '<td>' . html_escape($row['no_sitb']) . '</td>';
            echo '<td>' . html_escape($row['jenis_layanan']) . '</td>';
            echo '<td>' . html_escape($this->_hiv_label($row['status_anti_hiv'])) . '</td>';
            echo '<td>' . html_escape($this->_sync_label($row['satusehat_sync_status'])) . '</td>';
            echo '<td>' . html_escape($row['satusehat_episode_of_care_id']) . '</td>';
            echo '</tr>';
        }
        echo '</tbody></table></body></html>';
        exit;
    }

    protected function _collect_input()
    {
        $raw = $this->input->post();
        $parse = function ($key) use ($raw) { return isset($raw[$key]) ? $this->_parse_date($raw[$key]) : ''; };
        return array(
            'id_pasien' => (int) $this->input->post('id_pasien'),
            'id_reguniq' => (int) $this->input->post('id_reguniq'),
            'no_sitb' => trim((string) $this->input->post('no_sitb')),
            'tanggal_reg' => $parse('tanggal_reg'),
            'jenis_layanan' => strtoupper(trim((string) $this->input->post('jenis_layanan'))),
            'icd' => trim((string) $this->input->post('icd')),
            'diagnosa' => trim((string) $this->input->post('diagnosa')),
            'rm' => trim((string) $this->input->post('rm')),
            'nik' => preg_replace('/\D/', '', trim((string) $this->input->post('nik'))),
            'nama_pasien' => trim((string) $this->input->post('nama_pasien')),
            'jenis_kelamin' => strtoupper(trim((string) $this->input->post('jenis_kelamin'))),
            'tanggal_lahir' => $parse('tanggal_lahir'),
            'alamat' => trim((string) $this->input->post('alamat')),
            'status_anti_hiv' => strtoupper(trim((string) $this->input->post('status_anti_hiv'))),
            'status_pengobatan' => strtolower(trim((string) $this->input->post('status_pengobatan'))),
            'tanggal_mulai_pengobatan' => $parse('tanggal_mulai_pengobatan'),
            'tanggal_selesai_pengobatan' => $parse('tanggal_selesai_pengobatan'),
        );
    }

    protected function _validate_required($data)
    {
        if (empty($data['id_pasien'])) return 'Pasien belum dipilih.';
        if ($data['no_sitb'] === '') return 'No. Reg SITB wajib diisi.';
        if ($data['tanggal_reg'] === '') return 'Tanggal registrasi wajib diisi (format dd/mm/yyyy).';
        if (!in_array($data['jenis_layanan'], array('RAJAL', 'RANAP'), true)) return 'Jenis layanan harus RAJAL atau RANAP.';
        if (!in_array($data['status_pengobatan'], array('active', 'on-hold', 'finished', 'cancelled'), true)) {
            return 'Status pengobatan tidak valid.';
        }
        if ($data['nik'] !== '' && strlen($data['nik']) !== 16) return 'NIK/KTP harus 16 digit.';
        if ($data['icd'] === '') return 'Kode ICD-10 TB wajib diisi (mis. A15.0).';
        if (!preg_match('/^A1[5-9](\.|$)/i', $data['icd'])) return 'ICD harus dalam rentang TB A15–A19.';
        return '';
    }

    protected function _filters($source)
    {
        $search = '';
        if (isset($source['search']) && is_array($source['search']) && isset($source['search']['value'])) {
            $search = trim((string) $source['search']['value']);
        } elseif (isset($source['sSearch'])) {
            $search = trim((string) $source['sSearch']);
        } elseif (isset($source['cari'])) {
            $search = trim((string) $source['cari']);
        }
        return array(
            'tgl_awal' => isset($source['tgl_awal']) ? $this->_parse_date($source['tgl_awal']) : '',
            'tgl_akhir' => isset($source['tgl_akhir']) ? $this->_parse_date($source['tgl_akhir']) : '',
            'jenis_layanan' => isset($source['jenis_layanan']) ? strtoupper(trim((string) $source['jenis_layanan'])) : '',
            'status_sync' => isset($source['status_sync']) ? strtolower(trim((string) $source['status_sync'])) : '',
            'search' => $search,
        );
    }

    protected function _param($source, $keys, $default = '')
    {
        foreach ($keys as $key) {
            if (isset($source[$key])) return $source[$key];
        }
        return $default;
    }

    protected function _parse_date($value)
    {
        $value = trim((string) $value);
        if ($value === '') return '';
        if (preg_match('/^(\d{4})-(\d{2})-(\d{2})/', $value, $m)) return $m[1] . '-' . $m[2] . '-' . $m[3];
        if (preg_match('/^(\d{1,2})\/(\d{1,2})\/(\d{4})$/', $value, $m)) {
            return sprintf('%04d-%02d-%02d', (int) $m[3], (int) $m[2], (int) $m[1]);
        }
        return '';
    }

    protected function _format_row($row, $no = 0, $detail = false)
    {
        $out = array(
            'no' => $no,
            'id_regtb' => isset($row['id_regtb']) ? (int) $row['id_regtb'] : 0,
            'id_pasien' => isset($row['id_pasien']) ? (int) $row['id_pasien'] : 0,
            'id_reguniq' => isset($row['id_reguniq']) ? (int) $row['id_reguniq'] : 0,
            'tanggal_reg' => $this->_format_date(isset($row['tanggal_reg']) ? $row['tanggal_reg'] : ''),
            'tanggal_reg_raw' => isset($row['tanggal_reg']) ? substr((string) $row['tanggal_reg'], 0, 10) : '',
            'rm' => isset($row['rm']) ? $row['rm'] : '',
            'nama' => isset($row['nama']) ? $row['nama'] : '',
            'nik' => isset($row['nik']) ? $row['nik'] : '',
            'jenis_kelamin' => isset($row['jenis_kelamin']) ? $row['jenis_kelamin'] : '',
            'jenis_kelamin_label' => $this->_jk_label(isset($row['jenis_kelamin']) ? $row['jenis_kelamin'] : ''),
            'tanggal_lahir' => $this->_format_date(isset($row['tanggal_lahir']) ? $row['tanggal_lahir'] : ''),
            'usia' => $this->_usia(isset($row['tanggal_lahir']) ? $row['tanggal_lahir'] : ''),
            'alamat' => isset($row['alamat']) ? $row['alamat'] : '',
            'icd' => isset($row['icd']) ? $row['icd'] : '',
            'diagnosa' => isset($row['diagnosa']) ? $row['diagnosa'] : '',
            'no_sitb' => isset($row['no_sitb']) ? $row['no_sitb'] : '',
            'jenis_layanan' => isset($row['jenis_layanan']) ? $row['jenis_layanan'] : '',
            'status_anti_hiv' => isset($row['status_anti_hiv']) ? $row['status_anti_hiv'] : 'BELUM_TES',
            'status_anti_hiv_label' => $this->_hiv_label(isset($row['status_anti_hiv']) ? $row['status_anti_hiv'] : ''),
            'status_pengobatan' => isset($row['status_pengobatan']) ? $row['status_pengobatan'] : 'active',
            'tanggal_mulai_pengobatan' => $this->_format_date(isset($row['tanggal_mulai_pengobatan']) ? $row['tanggal_mulai_pengobatan'] : ''),
            'tanggal_selesai_pengobatan' => $this->_format_date(isset($row['tanggal_selesai_pengobatan']) ? $row['tanggal_selesai_pengobatan'] : ''),
            'satusehat_episode_of_care_id' => isset($row['satusehat_episode_of_care_id']) ? $row['satusehat_episode_of_care_id'] : '',
            'satusehat_sync_status' => isset($row['satusehat_sync_status']) ? $row['satusehat_sync_status'] : 'pending',
            'satusehat_sync_status_label' => $this->_sync_label(isset($row['satusehat_sync_status']) ? $row['satusehat_sync_status'] : 'pending'),
            'satusehat_sync_message' => isset($row['satusehat_sync_message']) ? $row['satusehat_sync_message'] : '',
            'satusehat_synced_at' => isset($row['satusehat_synced_at']) && $row['satusehat_synced_at'] ? $this->_format_dt($row['satusehat_synced_at']) : '',
        );
        if ($detail) {
            $out['satusehat_patient_id'] = isset($row['satusehat_patient_id']) ? $row['satusehat_patient_id'] : '';
            $out['satusehat_encounter_id'] = isset($row['satusehat_encounter_id']) ? $row['satusehat_encounter_id'] : '';
            $out['satusehat_condition_id'] = isset($row['satusehat_condition_id']) ? $row['satusehat_condition_id'] : '';
            $out['tanggal_reg_raw'] = isset($row['tanggal_reg']) ? substr((string) $row['tanggal_reg'], 0, 10) : '';
        }
        return $out;
    }

    protected function _format_date($value)
    {
        if (!$value || $value === '0000-00-00' || strpos((string) $value, '1000-') === 0) return '';
        $ts = strtotime((string) $value);
        return $ts ? date('d/m/Y', $ts) : '';
    }

    protected function _format_dt($value)
    {
        if (!$value) return '';
        $ts = strtotime((string) $value);
        return $ts ? date('d/m/Y H:i', $ts) : '';
    }

    protected function _usia($tanggal_lahir)
    {
        if (!$tanggal_lahir || $tanggal_lahir === '0000-00-00') return '';
        $ts = strtotime((string) $tanggal_lahir);
        if (!$ts) return '';
        $diff = (new DateTime())->diff(new DateTime(date('Y-m-d', $ts)));
        return $diff->y . ' th';
    }

    protected function _jk_label($jk)
    {
        $jk = strtoupper(trim((string) $jk));
        if ($jk === 'L' || $jk === 'LAKI-LAKI' || $jk === '1') return 'L';
        if ($jk === 'P' || $jk === 'PEREMPUAN' || $jk === '2') return 'P';
        return (string) $jk;
    }

    protected function _hiv_label($status)
    {
        $map = array(
            'BELUM_TES' => 'Belum Tes', 'NEGATIF' => 'Negatif', 'POSITIF' => 'Positif',
            'TIDAK_DIKETAHUI' => 'Tidak Diketahui',
        );
        return isset($map[$status]) ? $map[$status] : $status;
    }

    protected function _sync_label($status)
    {
        $map = array(
            'pending' => 'Belum Sinkron', 'syncing' => 'Proses Sinkron',
            'synced' => 'Terkirim', 'error' => 'Gagal',
        );
        return isset($map[$status]) ? $map[$status] : $status;
    }
}
