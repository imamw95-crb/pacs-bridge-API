<?php
defined('BASEPATH') OR exit('No direct script access allowed');

/**
 * Model modul Prognas - Register Pasien TB (SITB).
 * Memperluas tabel rm_regtb + tabel log prognas_tb_sync_log.
 */
class Prognas_tb_model extends CI_Model
{
    protected $table = 'rm_regtb';
    protected $log_table = 'prognas_tb_sync_log';
    protected $patient_table = 'mas_pasien';
    protected $visit_table = 'reg_uniq';
    protected $patient_cols = array();
    protected $visit_cols = array();
    protected $CI;

    public function __construct()
    {
        parent::__construct();
        $this->CI =& get_instance();
        $this->CI->load->config('prognas_tb');
        $this->table = $this->cfg('prognas_tb_table', 'rm_regtb');
        $this->log_table = $this->cfg('prognas_tb_log_table', 'prognas_tb_sync_log');
        $this->patient_table = $this->cfg('prognas_tb_patient_table', 'mas_pasien');
        $this->visit_table = $this->cfg('prognas_tb_visit_table', 'reg_uniq');

        $this->patient_cols = $this->cfg('prognas_tb_patient_columns', array(
            'id' => 'id_pasien', 'rm' => 'rm', 'nama' => 'nama', 'nik' => 'ktp',
            'jenis_kelamin' => 'jk', 'tanggal_lahir' => 'tgl_lahir', 'alamat' => 'alamat',
        ));
        $this->visit_cols = $this->cfg('prognas_tb_visit_columns', array(
            'id' => 'id_reguniq', 'id_pasien' => 'id_pasien', 'rm' => 'rm',
            'regno' => 'regno', 'tanggal' => 'tanggalreg', 'rawat' => 'rajal',
        ));
    }

    protected function cfg($key, $default = null)
    {
        $value = $this->CI->config->item($key);
        return $value === null || $value === '' ? $default : $value;
    }

    protected function ident($name)
    {
        $name = preg_replace('/[^A-Za-z0-9_]/', '', (string) $name);
        return $name !== '' ? '`' . $name . '`' : '';
    }

    protected function col($map, $key)
    {
        return isset($map[$key]) ? $this->ident($map[$key]) : '';
    }

    public function patient_column($key)
    {
        return isset($this->patient_cols[$key]) ? $this->patient_cols[$key] : '';
    }

    public function visit_column($key)
    {
        return isset($this->visit_cols[$key]) ? $this->visit_cols[$key] : '';
    }

    /**
     * Query dasar daftar register TB dengan snapshot dari rm_regtb + master pasien.
     */
    protected function build_base_sql($filters)
    {
        $p = $this->patient_cols;
        $v = $this->visit_cols;
        $pt = $this->ident($this->patient_table);
        $vt = $this->ident($this->visit_table);
        $rt = $this->ident($this->table);

        $p_id = $this->col($p, 'id');
        $p_rm = $this->col($p, 'rm');
        $p_nama = $this->col($p, 'nama');
        $p_nik = $this->col($p, 'nik');
        $p_jk = $this->col($p, 'jenis_kelamin');
        $p_tgl = $this->col($p, 'tanggal_lahir');
        $p_alamat = $this->col($p, 'alamat');

        $v_id = $this->col($v, 'id');
        $v_tgl = $this->col($v, 'tanggal');
        $v_rawat = $this->col($v, 'rawat');

        $expr_rm = "COALESCE(NULLIF(r.`rm`, ''), " . ($p_rm ? "p.$p_rm" : "''") . ")";
        $expr_nama = "COALESCE(NULLIF(r.`nama_pasien`, ''), " . ($p_nama ? "p.$p_nama" : "''") . ")";
        $expr_nik = "COALESCE(NULLIF(r.`nik`, ''), " . ($p_nik ? "p.$p_nik" : "''") . ")";
        $expr_jk = "COALESCE(NULLIF(r.`jenis_kelamin`, ''), " . ($p_jk ? "p.$p_jk" : "''") . ")";
        $expr_tgl_lahir = "COALESCE(r.`tanggal_lahir`, " . ($p_tgl ? "p.$p_tgl" : "NULL") . ")";
        $expr_alamat = "COALESCE(NULLIF(r.`alamat`, ''), " . ($p_alamat ? "p.$p_alamat" : "''") . ")";
        $expr_tgl_reg = "COALESCE(r.`tanggal_reg`, DATE(r.`tanggal_input`), " . ($v_tgl ? "v.$v_tgl" : "NULL") . ")";
        $expr_jenis = "COALESCE(NULLIF(r.`jenis_layanan`, ''), CASE " . ($v_rawat ? "v.$v_rawat" : "'Y'") . " WHEN 'N' THEN 'RANAP' ELSE 'RAJAL' END)";

        $join_p = $p_id ? "LEFT JOIN $pt p ON p.$p_id = r.`id_pasien`" : '';
        $join_v = $v_id ? "LEFT JOIN $vt v ON v.$v_id = r.`id_reguniq`" : '';

        $select = "
            r.`id_regtb`, r.`id_pasien`, r.`id_reguniq`, r.`no_sitb`, r.`icd`, r.`diagnosa`,
            r.`anti_hiv`, r.`status_anti_hiv`, r.`status_pengobatan`,
            r.`tanggal_mulai_pengobatan`, r.`tanggal_selesai_pengobatan`,
            r.`satusehat_patient_id`, r.`satusehat_encounter_id`,
            r.`satusehat_condition_id`, r.`satusehat_episode_of_care_id`,
            r.`satusehat_sync_status`, r.`satusehat_sync_message`, r.`satusehat_synced_at`,
            r.`tanggal_input`, r.`datecreated`, r.`lastchange`,
            $expr_rm AS rm,
            $expr_nama AS nama,
            $expr_nik AS nik,
            $expr_jk AS jenis_kelamin,
            $expr_tgl_lahir AS tanggal_lahir,
            $expr_alamat AS alamat,
            $expr_tgl_reg AS tanggal_reg,
            $expr_jenis AS jenis_layanan
        ";

        $where = array("r.`aktif` = 1");
        $binds = array();

        if (!empty($filters['tgl_awal'])) {
            $where[] = "$expr_tgl_reg >= ?";
            $binds[] = $filters['tgl_awal'];
        }
        if (!empty($filters['tgl_akhir'])) {
            $where[] = "$expr_tgl_reg <= ?";
            $binds[] = $filters['tgl_akhir'];
        }
        if (!empty($filters['jenis_layanan']) && in_array(strtoupper($filters['jenis_layanan']), array('RAJAL', 'RANAP'), true)) {
            $where[] = "$expr_jenis = ?";
            $binds[] = strtoupper($filters['jenis_layanan']);
        }
        if (!empty($filters['status_sync'])) {
            $sync = strtolower($filters['status_sync']);
            $map = array(
                'belum' => 'pending', 'pending' => 'pending',
                'terkirim' => 'synced', 'synced' => 'synced',
                'gagal' => 'error', 'error' => 'error', 'syncing' => 'syncing',
            );
            if (isset($map[$sync])) {
                $where[] = "r.`satusehat_sync_status` = ?";
                $binds[] = $map[$sync];
            }
        }
        if (!empty($filters['search'])) {
            $term = '%' . $filters['search'] . '%';
            $where[] = "($expr_rm LIKE ? OR $expr_nama LIKE ? OR $expr_nik LIKE ? OR COALESCE(r.`no_sitb`,'') LIKE ? OR COALESCE(r.`diagnosa`,'') LIKE ?)";
            array_push($binds, $term, $term, $term, $term, $term);
        }

        $sql = "FROM $rt r $join_p $join_v WHERE " . implode(' AND ', $where);
        return array('select' => $select, 'from' => $sql, 'binds' => $binds, 'expr_tgl_reg' => $expr_tgl_reg);
    }

    public function count_all()
    {
        $rt = $this->ident($this->table);
        $row = $this->db->query("SELECT COUNT(*) AS n FROM $rt WHERE `aktif` = 1")->row_array();
        return (int) (isset($row['n']) ? $row['n'] : 0);
    }

    public function datatable($filters, $start = 0, $length = 10, $order_col = 'tanggal_reg', $order_dir = 'desc')
    {
        $base = $this->build_base_sql($filters);

        $count_sql = "SELECT COUNT(*) AS n " . $base['from'];
        $count_row = $this->db->query($count_sql, $base['binds'])->row_array();
        $filtered = (int) (isset($count_row['n']) ? $count_row['n'] : 0);

        $allowed = array(
            'tanggal_reg' => $base['expr_tgl_reg'],
            'rm' => 'rm', 'nama' => 'nama', 'nik' => 'nik', 'no_sitb' => 'r.`no_sitb`',
            'jenis_layanan' => 'jenis_layanan', 'satusehat_sync_status' => 'r.`satusehat_sync_status`',
            'id_regtb' => 'r.`id_regtb`',
        );
        $order_key = strtolower((string) $order_col);
        $order_expr = isset($allowed[$order_key]) ? $allowed[$order_key] : $base['expr_tgl_reg'];
        $order_dir = strtolower((string) $order_dir) === 'asc' ? 'ASC' : 'DESC';

        $limit = (int) $length;
        $offset = (int) $start;
        if ($limit <= 0) $limit = 10;
        if ($offset < 0) $offset = 0;

        $sql = "SELECT " . $base['select'] . " " . $base['from'] . " ORDER BY $order_expr $order_dir, r.`id_regtb` DESC LIMIT $offset, $limit";
        return array(
            'rows' => $this->db->query($sql, $base['binds'])->result_array(),
            'filtered' => $filtered,
            'total' => $this->count_all(),
        );
    }

    public function export_rows($filters)
    {
        $base = $this->build_base_sql($filters);
        $sql = "SELECT " . $base['select'] . " " . $base['from'] . " ORDER BY " . $base['expr_tgl_reg'] . " DESC, r.`id_regtb` DESC";
        return $this->db->query($sql, $base['binds'])->result_array();
    }

    public function get_row($id)
    {
        $row = $this->db->get_where($this->table, array('id_regtb' => (int) $id, 'aktif' => 1))->row_array();
        if (!$row) return null;
        $base = $this->build_base_sql(array('id_regtb' => (int) $id));
        // Ambil snapshot & nilai gabungan yang ditampilkan di UI.
        $sql = "SELECT " . $base['select'] . " " . $base['from'] . " AND r.`id_regtb` = ? LIMIT 1";
        $binds = $base['binds'];
        $binds[] = (int) $id;
        $joined = $this->db->query($sql, $binds)->row_array();
        if ($joined) return array_merge($row, $joined);
        return $row;
    }

    public function exists_no_sitb($no_sitb, $exclude_id = 0)
    {
        $no_sitb = trim((string) $no_sitb);
        if ($no_sitb === '') return false;
        $t = $this->ident($this->table);
        $sql = "SELECT id_regtb FROM $t WHERE `no_sitb` = ? AND `aktif` = 1";
        $binds = array($no_sitb);
        if ((int) $exclude_id > 0) {
            $sql .= " AND `id_regtb` <> ?";
            $binds[] = (int) $exclude_id;
        }
        $sql .= " LIMIT 1";
        return $this->db->query($sql, $binds)->num_rows() > 0;
    }

    public function get_logs($id_regtb, $limit = 20)
    {
        $limit = max(1, min(100, (int) $limit));
        $t = $this->ident($this->log_table);
        return $this->db->query("SELECT * FROM $t WHERE `id_regtb` = ? ORDER BY `id_log` DESC LIMIT $limit", array((int) $id_regtb))->result_array();
    }

    public function add($data, $user)
    {
        $now = date('Y-m-d H:i:s');
        $row = array(
            'id_pasien' => (int) $data['id_pasien'],
            'id_reguniq' => (int) $data['id_reguniq'],
            'no_sitb' => trim((string) $data['no_sitb']),
            'icd' => trim((string) $data['icd']),
            'diagnosa' => trim((string) $data['diagnosa']),
            'tanggal_input' => $now,
            'tanggal_reg' => $data['tanggal_reg'],
            'jenis_layanan' => strtoupper((string) $data['jenis_layanan']) === 'RANAP' ? 'RANAP' : 'RAJAL',
            'rm' => trim((string) $data['rm']),
            'nik' => trim((string) $data['nik']),
            'nama_pasien' => trim((string) $data['nama_pasien']),
            'jenis_kelamin' => trim((string) $data['jenis_kelamin']),
            'tanggal_lahir' => $data['tanggal_lahir'] !== '' ? $data['tanggal_lahir'] : null,
            'alamat' => trim((string) $data['alamat']),
            'status_anti_hiv' => $this->normalize_hiv($data['status_anti_hiv']),
            'status_pengobatan' => $this->normalize_status($data['status_pengobatan']),
            'tanggal_mulai_pengobatan' => $data['tanggal_mulai_pengobatan'] !== '' ? $data['tanggal_mulai_pengobatan'] : null,
            'tanggal_selesai_pengobatan' => $data['tanggal_selesai_pengobatan'] !== '' ? $data['tanggal_selesai_pengobatan'] : null,
            'satusehat_sync_status' => 'pending',
            'aktif' => 1,
            'id_usercreated' => isset($user['id']) ? (int) $user['id'] : 0,
            'usercreated' => isset($user['nama']) ? $user['nama'] : '',
            'datecreated' => $now,
        );
        $this->db->insert($this->table, $row);
        return (int) $this->db->insert_id();
    }

    public function update($id, $data, $user)
    {
        $row = array(
            'no_sitb' => trim((string) $data['no_sitb']),
            'icd' => trim((string) $data['icd']),
            'diagnosa' => trim((string) $data['diagnosa']),
            'tanggal_reg' => $data['tanggal_reg'],
            'jenis_layanan' => strtoupper((string) $data['jenis_layanan']) === 'RANAP' ? 'RANAP' : 'RAJAL',
            'status_pengobatan' => $this->normalize_status($data['status_pengobatan']),
            'tanggal_mulai_pengobatan' => $data['tanggal_mulai_pengobatan'] !== '' ? $data['tanggal_mulai_pengobatan'] : null,
            'tanggal_selesai_pengobatan' => $data['tanggal_selesai_pengobatan'] !== '' ? $data['tanggal_selesai_pengobatan'] : null,
            'status_anti_hiv' => $this->normalize_hiv($data['status_anti_hiv']),
            'lastchange' => date('Y-m-d H:i:s'),
            'userchange' => isset($user['nama']) ? $user['nama'] : '',
        );
        // Data episode berubah → perlu sync ulang (PUT bila episode ID sudah ada).
        $row['satusehat_sync_status'] = 'pending';
        $row['satusehat_sync_message'] = null;
        $this->db->where('id_regtb', (int) $id)->update($this->table, $row);
        return true;
    }

    public function update_ktp($id, $nik, $user)
    {
        $nik = preg_replace('/\D/', '', trim((string) $nik));
        if (strlen($nik) !== 16) return array('success' => false, 'message' => 'NIK/KTP harus 16 digit angka.');
        $this->db->where('id_regtb', (int) $id)->update($this->table, array(
            'nik' => $nik,
            'satusehat_patient_id' => null,
            'satusehat_sync_status' => 'pending',
            'satusehat_sync_message' => null,
            'lastchange' => date('Y-m-d H:i:s'),
            'userchange' => isset($user['nama']) ? $user['nama'] : '',
        ));
        return array('success' => true, 'message' => 'No. KTP/NIK diperbarui.');
    }

    public function update_antihiv($id, $status, $user)
    {
        $status = $this->normalize_hiv($status);
        $this->db->where('id_regtb', (int) $id)->update($this->table, array(
            'status_anti_hiv' => $status,
            'lastchange' => date('Y-m-d H:i:s'),
            'userchange' => isset($user['nama']) ? $user['nama'] : '',
        ));
        return array('success' => true, 'message' => 'Status ANTI HIV diperbarui.');
    }

    protected function normalize_status($value)
    {
        $value = strtolower(trim((string) $value));
        return in_array($value, array('active', 'on-hold', 'finished', 'cancelled'), true) ? $value : 'active';
    }

    protected function normalize_hiv($value)
    {
        $value = strtoupper(trim((string) $value));
        return in_array($value, array('BELUM_TES', 'NEGATIF', 'POSITIF', 'TIDAK_DIKETAHUI'), true) ? $value : 'BELUM_TES';
    }

    /**
     * Cari pasien dari master pasien atau kunjungan (reg_uniq).
     */
    public function lookup_pasien($mode, $keyword, $jenis = '', $limit = 25)
    {
        $pt = $this->ident($this->patient_table);
        $vt = $this->ident($this->visit_table);
        $p = $this->patient_cols;
        $v = $this->visit_cols;
        $p_id = $this->col($p, 'id');
        $p_rm = $this->col($p, 'rm');
        $p_nama = $this->col($p, 'nama');
        $p_nik = $this->col($p, 'nik');
        $p_jk = $this->col($p, 'jenis_kelamin');
        $p_tgl = $this->col($p, 'tanggal_lahir');
        $p_alamat = $this->col($p, 'alamat');
        $v_id = $this->col($v, 'id');
        $v_pid = $this->col($v, 'id_pasien');
        $v_tgl = $this->col($v, 'tanggal');
        $v_rawat = $this->col($v, 'rawat');
        $v_regno = $this->col($v, 'regno');

        $keyword = trim((string) $keyword);
        $like = '%' . $this->db->escape_like_str($keyword) . '%';
        $limit = max(1, min(100, (int) $limit));

        $select_patient = "
            p.$p_id AS id_pasien,
            p.$p_rm AS rm,
            p.$p_nama AS nama,
            " . ($p_nik ? "p.$p_nik" : "''") . " AS nik,
            " . ($p_jk ? "p.$p_jk" : "''") . " AS jenis_kelamin,
            " . ($p_tgl ? "p.$p_tgl" : "NULL") . " AS tanggal_lahir,
            " . ($p_alamat ? "p.$p_alamat" : "''") . " AS alamat
        ";

        $params = array();
        if ($mode === 'kunjungan') {
            if (!$v_id || !$v_pid) return array();
            $search_sql = "1=1";
            if ($keyword !== '') {
                $search_sql = "(p.$p_rm LIKE ? OR p.$p_nama LIKE ?" . ($p_nik ? " OR p.$p_nik LIKE ?" : "") . ")";
                $params[] = $like;
                $params[] = $like;
                if ($p_nik) $params[] = $like;
            }
            $jenis_sql = '';
            $jenis_up = strtoupper(trim((string) $jenis));
            if ($jenis_up === 'RAJAL' || $jenis_up === 'RANAP') {
                if ($v_rawat) {
                    $jenis_sql = " AND v.$v_rawat = ?";
                    $params[] = $jenis_up === 'RANAP' ? 'N' : 'Y';
                }
            }

            $diag_sql = '';
            $diag_table = $this->cfg('prognas_tb_diagnosis_table', '');
            if ($diag_table !== '' && $this->db->table_exists($diag_table)) {
                $dcols = $this->cfg('prognas_tb_diagnosis_columns', array('id_reguniq' => 'id_reguniq', 'icd' => 'icd'));
                $d_id = $this->col($dcols, 'id_reguniq');
                $d_icd = $this->col($dcols, 'icd');
                if ($d_id && $d_icd) {
                    $dt = $this->ident($diag_table);
                    $diag_sql = " AND EXISTS (SELECT 1 FROM $dt d WHERE d.$d_id = v.$v_id AND (d.$d_icd LIKE 'A15%' OR d.$d_icd LIKE 'A16%' OR d.$d_icd LIKE 'A17%' OR d.$d_icd LIKE 'A18%' OR d.$d_icd LIKE 'A19%'))";
                }
            }

            $sql = "
                SELECT $select_patient,
                       v.$v_id AS id_reguniq,
                       " . ($v_regno ? "v.$v_regno" : "''") . " AS regno,
                       " . ($v_tgl ? "v.$v_tgl" : "NULL") . " AS tanggalreg,
                       " . ($v_rawat ? "v.$v_rawat" : "'Y'") . " AS rajal
                FROM $vt v
                JOIN $pt p ON p.$p_id = v.$v_pid
                WHERE $search_sql $jenis_sql $diag_sql
                ORDER BY v.$v_tgl DESC, v.$v_id DESC
                LIMIT $limit
            ";
            return $this->db->query($sql, $params)->result_array();
        }

        if ($keyword === '') return array();
        $sql = "
            SELECT $select_patient
            FROM $pt p
            WHERE (p.$p_rm LIKE ? OR p.$p_nama LIKE ?" . ($p_nik ? " OR p.$p_nik LIKE ?" : "") . ")
            ORDER BY p.$p_nama ASC
            LIMIT $limit
        ";
        $params[] = $like;
        $params[] = $like;
        if ($p_nik) $params[] = $like;
        return $this->db->query($sql, $params)->result_array();
    }

    /**
     * Ambil data registrasi + validasi kelengkapan untuk sinkron EpisodeOfCare.
     */
    public function sync_episode_of_care($id, $user)
    {
        $this->CI->load->library('simrs_satusehat_monitoring');
        $this->CI->load->library('satusehat_episode_of_care');

        $id = (int) $id;
        $row = $this->get_row($id);
        if (!$row) return array('success' => false, 'message' => 'Data registrasi TB tidak ditemukan.');

        $this->db->where('id_regtb', $id)->update($this->table, array(
            'satusehat_sync_status' => 'syncing',
            'satusehat_sync_message' => null,
        ));

        try {
            $no_sitb = trim((string) $row['no_sitb']);
            if ($no_sitb === '') throw new Exception('No. Reg SITB wajib diisi sebelum sinkron SATUSEHAT.');

            $nik = preg_replace('/\D/', '', trim((string) $row['nik']));
            if (strlen($nik) !== 16) {
                throw new Exception('NIK/KTP pasien belum valid (harus 16 digit). Perbaiki lewat tombol "Edit No KTP".');
            }

            $ihs = '';
            $encounter_id = trim((string) $row['satusehat_encounter_id']);
            $monitoring_row = null;
            if ($encounter_id === '') {
                $mon = $this->find_encounter_via_monitoring($row);
                if ($mon === null) {
                    throw new Exception('Encounter SATUSEHAT belum tersedia. Pastikan kunjungan sudah berstatus "Terkirim" di monitoring SATUSEHAT SIMRS (menu IT → Satu Sehat → Monitoring).');
                }
                $monitoring_row = $mon;
                $encounter_id = trim((string) $mon['id_encounter']);
                if (!empty($mon['id_patient'])) $ihs = trim((string) $mon['id_patient']);
            }
            if ($ihs === '') {
                // Fallback: IHS ID yang tersimpan/di tabel mapping (bila monitoring tidak mengembalikan id_patient).
                $ihs = trim((string) $row['satusehat_patient_id']);
            }
            if ($ihs === '') {
                $ihs = $this->find_ihs_by_nik((int) $row['id_pasien'], $nik);
            }
            if ($ihs === '') {
                throw new Exception('IHS ID SATUSEHAT belum tersedia untuk NIK ' . $nik . '. Pastikan data pasien sudah tersinkron ke SATUSEHAT / monitoring SIMRS memuat ID patient.');
            }

            $condition_id = trim((string) $row['satusehat_condition_id']);
            if ($condition_id === '') {
                // Ambil Condition ICD-10 TB dari SATUSEHAT memakai Encounter ID (tanpa baca DB SIMRS).
                $condition_id = $this->CI->satusehat_episode_of_care->find_condition_by_encounter($encounter_id, $ihs);
            }
            if ($condition_id === '') {
                $condition_id = $this->find_tb_condition_id((int) $row['id_pasien'], (int) $row['id_reguniq'], $encounter_id);
            }
            if ($condition_id === '') {
                throw new Exception('Condition ICD-10 TB (A15–A19) belum tersedia untuk encounter ini di SATUSEHAT.');
            }

            $result = $this->CI->satusehat_episode_of_care->sync($row, $ihs, $condition_id, $encounter_id);
            $sync_id = !empty($result['id']) ? $result['id'] : $row['satusehat_episode_of_care_id'];
            $status = $result['success'] ? 'synced' : 'error';

            $update = array(
                'satusehat_patient_id' => $ihs,
                'satusehat_encounter_id' => $encounter_id,
                'satusehat_condition_id' => $condition_id,
                'satusehat_sync_status' => $status,
                'satusehat_sync_message' => $result['message'],
                'satusehat_synced_at' => $result['success'] ? date('Y-m-d H:i:s') : null,
                'lastchange' => date('Y-m-d H:i:s'),
                'userchange' => isset($user['nama']) ? $user['nama'] : '',
            );
            if ($result['success'] && $sync_id !== '' && $sync_id !== null) {
                $update['satusehat_episode_of_care_id'] = $sync_id;
            }
            $this->db->where('id_regtb', $id)->update($this->table, $update);

            $this->insert_sync_log($id, $result, $user);

            return array(
                'success' => $result['success'],
                'status' => $status,
                'message' => $result['message'],
                'episode_of_care_id' => $result['success'] ? $sync_id : ($row['satusehat_episode_of_care_id'] ?: ''),
                'http_status' => $result['http_status'],
                'action' => $result['action'],
            );
        } catch (Exception $e) {
            $message = $e->getMessage();
            $this->db->where('id_regtb', $id)->update($this->table, array(
                'satusehat_sync_status' => 'error',
                'satusehat_sync_message' => $message,
                'lastchange' => date('Y-m-d H:i:s'),
                'userchange' => isset($user['nama']) ? $user['nama'] : '',
            ));
            $result = array(
                'success' => false,
                'action' => empty($row['satusehat_episode_of_care_id']) ? 'POST' : 'PUT',
                'http_status' => 0,
                'id' => isset($row['satusehat_episode_of_care_id']) ? $row['satusehat_episode_of_care_id'] : '',
                'request' => null,
                'response' => null,
                'message' => $message,
            );
            $this->insert_sync_log($id, $result, $user);
            return array('success' => false, 'status' => 'error', 'message' => $message, 'http_status' => 0, 'action' => $result['action']);
        }
    }

    protected function insert_sync_log($id_regtb, $result, $user)
    {
        $this->db->insert($this->log_table, array(
            'id_regtb' => (int) $id_regtb,
            'action' => isset($result['action']) ? $result['action'] : 'POST',
            'resource' => 'EpisodeOfCare',
            'episode_of_care_id' => isset($result['id']) ? (string) $result['id'] : '',
            'http_status' => isset($result['http_status']) ? (int) $result['http_status'] : 0,
            'success' => !empty($result['success']) ? 1 : 0,
            'message' => isset($result['message']) ? $result['message'] : '',
            'request_json' => !empty($result['request']) ? json_encode($result['request'], JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES) : null,
            'response_json' => !empty($result['response']) ? (is_string($result['response']) ? $result['response'] : json_encode($result['response'], JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES)) : null,
            'created_by' => isset($user['nama']) ? $user['nama'] : '',
        ));
    }

    protected function find_ihs_by_nik($id_pasien, $nik)
    {
        if (!$this->db->table_exists('mas_pasien_satusehat')) return '';
        $row = $this->db->query(
            "SELECT id_ihs FROM mas_pasien_satusehat WHERE id_pasien = ? AND ktp = ? AND aktif = 1 ORDER BY id_ihs DESC LIMIT 1",
            array((int) $id_pasien, $nik)
        )->row_array();
        return $row && !empty($row['id_ihs']) ? trim((string) $row['id_ihs']) : '';
    }

    protected function find_encounter_via_monitoring($row)
    {
        $regno = '';
        $v_id = $this->col($this->visit_cols, 'id');
        $v_regno = $this->col($this->visit_cols, 'regno');
        if ($v_id && $v_regno && !empty($row['id_reguniq'])) {
            $vt = $this->ident($this->visit_table);
            $r = $this->db->query("SELECT $v_regno AS regno FROM $vt WHERE $v_id = ? LIMIT 1", array((int) $row['id_reguniq']))->row_array();
            if ($r) $regno = trim((string) $r['regno']);
        }

        $rm = trim((string) $row['rm']);
        $tgl = !empty($row['tanggal_reg']) ? $row['tanggal_reg'] : '';
        $res = $this->CI->simrs_satusehat_monitoring->find_encounter($rm, $regno, $tgl, $row['jenis_layanan']);
        if (empty($res['success'])) {
            throw new Exception(isset($res['message']) ? $res['message'] : 'Gagal mengambil data monitoring SATUSEHAT SIMRS.');
        }
        return !empty($res['row']) ? $res['row'] : null;
    }

    protected function find_tb_condition_id($id_pasien, $id_reguniq, $id_encounter)
    {
        if (!$this->db->table_exists('tra_condition_satusehat')) return '';
        $params = array((int) $id_pasien, (int) $id_reguniq);
        if ($id_encounter !== '') {
            // utamakan condition pada encounter yang sama
            $sql = "SELECT id_condition FROM tra_condition_satusehat
                    WHERE id_pasien = ? AND id_reguniq = ? AND aktif = 1 AND id_condition IS NOT NULL AND id_condition <> ''
                      AND id_encounter = ?
                      AND (coding_code LIKE 'A15%' OR coding_code LIKE 'A16%' OR coding_code LIKE 'A17%' OR coding_code LIKE 'A18%' OR coding_code LIKE 'A19%'
                           OR code_coding_code LIKE 'A15%' OR code_coding_code LIKE 'A16%' OR code_coding_code LIKE 'A17%' OR code_coding_code LIKE 'A18%' OR code_coding_code LIKE 'A19%')
                    ORDER BY lastchange_dttm DESC LIMIT 1";
            $r = $this->db->query($sql, array((int) $id_pasien, (int) $id_reguniq, $id_encounter))->row_array();
            if ($r && !empty($r['id_condition'])) return trim((string) $r['id_condition']);
        }
        $sql = "SELECT id_condition FROM tra_condition_satusehat
                WHERE id_pasien = ? AND id_reguniq = ? AND aktif = 1 AND id_condition IS NOT NULL AND id_condition <> ''
                  AND (coding_code LIKE 'A15%' OR coding_code LIKE 'A16%' OR coding_code LIKE 'A17%' OR coding_code LIKE 'A18%' OR coding_code LIKE 'A19%'
                       OR code_coding_code LIKE 'A15%' OR code_coding_code LIKE 'A16%' OR code_coding_code LIKE 'A17%' OR code_coding_code LIKE 'A18%' OR code_coding_code LIKE 'A19%')
                ORDER BY lastchange_dttm DESC LIMIT 1";
        $r = $this->db->query($sql, $params)->row_array();
        return $r && !empty($r['id_condition']) ? trim((string) $r['id_condition']) : '';
    }
}
