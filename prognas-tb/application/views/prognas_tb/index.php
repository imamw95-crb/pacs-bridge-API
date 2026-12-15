<!DOCTYPE html>
<html lang="id">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title><?php echo html_escape(isset($title) ? $title : 'Prognas - Register Pasien TB (SITB)'); ?></title>
    <link rel="stylesheet" href="<?php echo base_url('asset/css/bootstrap.min.css'); ?>">
    <link rel="stylesheet" href="<?php echo base_url('asset/css/font-awesome.min.css'); ?>">
    <link rel="stylesheet" href="<?php echo base_url('asset/prognas_tb/prognas_tb.css'); ?>">
</head>
<body>
<div class="container-fluid prognas-wrap">
    <div class="page-head">
        <div>
            <h2>Prognas - Register Pasien TB (SITB)</h2>
            <p class="text-muted">Register pasien TB dan sinkronisasi <strong>EpisodeOfCare</strong> ke SATUSEHAT.</p>
        </div>
        <div class="text-right">
            <a class="btn btn-default btn-sm" href="<?php echo site_url('rawatjalan'); ?>">Kembali</a>
        </div>
    </div>

    <div id="prognasAlert" class="alert" style="display:none"></div>

    <div class="panel panel-default">
        <div class="panel-heading"><strong>Filter Data</strong></div>
        <div class="panel-body">
            <form id="prognasFilter" class="form-inline" onsubmit="return false;">
                <div class="form-group">
                    <label>Tgl. Reg Awal</label>
                    <input type="date" id="fTglAwal" class="form-control input-sm">
                </div>
                <div class="form-group">
                    <label>Tgl. Reg Akhir</label>
                    <input type="date" id="fTglAkhir" class="form-control input-sm">
                </div>
                <div class="form-group">
                    <label>Jenis Layanan</label>
                    <select id="fJenis" class="form-control input-sm">
                        <option value="">SEMUA</option>
                        <option value="RAJAL">RAJAL</option>
                        <option value="RANAP">RANAP</option>
                    </select>
                </div>
                <div class="form-group">
                    <label>Status SATUSEHAT</label>
                    <select id="fStatusSync" class="form-control input-sm">
                        <option value="">SEMUA</option>
                        <option value="pending">Belum Sinkron</option>
                        <option value="synced">Terkirim</option>
                        <option value="error">Gagal</option>
                    </select>
                </div>
                <div class="form-group">
                    <label>Cari</label>
                    <input type="text" id="fSearch" class="form-control input-sm" placeholder="RM / Nama / NIK/KTP / No. Reg SITB" style="min-width:260px">
                </div>
                <div class="form-group">
                    <button type="button" id="btnFilter" class="btn btn-primary btn-sm"><i class="fa fa-filter"></i> Filter</button>
                    <button type="button" id="btnReset" class="btn btn-default btn-sm">Reset</button>
                    <button type="button" id="btnAdd" class="btn btn-success btn-sm"><i class="fa fa-plus"></i> Tambah</button>
                    <button type="button" id="btnExport" class="btn btn-warning btn-sm"><i class="fa fa-download"></i> Export Excel</button>
                </div>
            </form>
        </div>
    </div>

    <div class="panel panel-default">
        <div class="panel-body table-responsive">
            <table id="dt_prognas_tb" class="table table-striped table-bordered table-hover" width="100%">
                <thead>
                <tr>
                    <th width="34">No</th>
                    <th>Tgl. Reg</th>
                    <th>RM</th>
                    <th>Nama</th>
                    <th>KTP/NIK</th>
                    <th>JenKel</th>
                    <th>Tgl. Lahir</th>
                    <th>Usia</th>
                    <th>Alamat</th>
                    <th>ICD</th>
                    <th>Diagnosa</th>
                    <th>No. Reg SITB</th>
                    <th>Jenis</th>
                    <th>Status ANTI HIV</th>
                    <th>Status SATUSEHAT</th>
                    <th width="190">Aksi</th>
                </tr>
                </thead>
                <tbody></tbody>
            </table>
        </div>
    </div>
</div>

<!-- MODAL TAMBAH -->
<div class="modal fade" id="modalAddTb" tabindex="-1" role="dialog" data-backdrop="static">
    <div class="modal-dialog modal-lg" role="document">
        <div class="modal-content">
            <div class="modal-header">
                <button type="button" class="close" data-dismiss="modal">&times;</button>
                <h4 class="modal-title">Tambah Register Pasien TB (SITB)</h4>
            </div>
            <div class="modal-body">
                <div class="well well-sm">
                    <div class="form-inline">
                        <label>Pilih dari</label>
                        <select id="addLookupMode" class="form-control input-sm">
                            <option value="master">Master Pasien</option>
                            <option value="kunjungan">Kunjungan</option>
                        </select>
                        <select id="addLookupJenis" class="form-control input-sm" style="display:none">
                            <option value="">Semua Layanan</option>
                            <option value="RAJAL">RAJAL</option>
                            <option value="RANAP">RANAP</option>
                        </select>
                        <input type="text" id="addLookupQ" class="form-control input-sm" placeholder="Cari RM / Nama / NIK" style="min-width:230px">
                        <button type="button" id="btnLookupPasien" class="btn btn-primary btn-sm">Cari Pasien</button>
                    </div>
                    <div id="lookupResult" class="lookup-result" style="margin-top:8px"></div>
                </div>

                <form id="formAddTb">
                    <input type="hidden" id="addIdPasien" name="id_pasien">
                    <input type="hidden" id="addIdReguniq" name="id_reguniq">
                    <div class="row">
                        <div class="col-sm-4"><div class="form-group"><label>No. RM</label><input id="addRm" name="rm" class="form-control input-sm" readonly></div></div>
                        <div class="col-sm-8"><div class="form-group"><label>Nama Pasien</label><input id="addNama" name="nama_pasien" class="form-control input-sm" readonly></div></div>
                        <div class="col-sm-4"><div class="form-group"><label>KTP/NIK</label><input id="addNik" name="nik" class="form-control input-sm" maxlength="16"></div></div>
                        <div class="col-sm-2"><div class="form-group"><label>JenKel</label><input id="addJk" name="jenis_kelamin" class="form-control input-sm" readonly></div></div>
                        <div class="col-sm-3"><div class="form-group"><label>Tgl. Lahir</label><input id="addTglLahir" name="tanggal_lahir" type="date" class="form-control input-sm"></div></div>
                        <div class="col-sm-9"><div class="form-group"><label>Alamat</label><input id="addAlamat" name="alamat" class="form-control input-sm"></div></div>

                        <div class="col-sm-4"><div class="form-group"><label>No. Reg SITB <span class="text-danger">*</span></label><input id="addNoSitb" name="no_sitb" class="form-control input-sm" required></div></div>
                        <div class="col-sm-3"><div class="form-group"><label>Tgl. Reg <span class="text-danger">*</span></label><input id="addTglReg" name="tanggal_reg" type="date" class="form-control input-sm" required></div></div>
                        <div class="col-sm-2"><div class="form-group"><label>Jenis Layanan</label><select id="addJenis" name="jenis_layanan" class="form-control input-sm"><option value="RAJAL">RAJAL</option><option value="RANAP">RANAP</option></select></div></div>
                        <div class="col-sm-3"><div class="form-group"><label>Status ANTI HIV</label><select id="addHiv" name="status_anti_hiv" class="form-control input-sm">
                            <option value="BELUM_TES">Belum Tes</option><option value="NEGATIF">Negatif</option><option value="POSITIF">Positif</option><option value="TIDAK_DIKETAHUI">Tidak Diketahui</option>
                        </select></div></div>
                        <div class="col-sm-3"><div class="form-group"><label>ICD-10 TB <span class="text-danger">*</span></label><input id="addIcd" name="icd" class="form-control input-sm" placeholder="A15.0"></div></div>
                        <div class="col-sm-5"><div class="form-group"><label>Diagnosa</label><input id="addDiagnosa" name="diagnosa" class="form-control input-sm" placeholder="Tuberkulosis paru ..."></div></div>
                        <div class="col-sm-4"><div class="form-group"><label>Status Pengobatan Awal</label><select id="addStatusPengobatan" name="status_pengobatan" class="form-control input-sm">
                            <option value="active">Active</option><option value="on-hold">On-hold</option><option value="finished">Finished</option><option value="cancelled">Cancelled</option>
                        </select></div></div>
                        <div class="col-sm-4"><div class="form-group"><label>Tgl. Mulai Pengobatan</label><input id="addTglMulai" name="tanggal_mulai_pengobatan" type="date" class="form-control input-sm"></div></div>
                        <div class="col-sm-4"><div class="form-group"><label>Tgl. Selesai Pengobatan</label><input id="addTglSelesai" name="tanggal_selesai_pengobatan" type="date" class="form-control input-sm"></div></div>
                    </div>
                </form>
            </div>
            <div class="modal-footer">
                <button type="button" class="btn btn-default" data-dismiss="modal">Batal</button>
                <button type="button" id="btnSaveAdd" class="btn btn-primary">Simpan</button>
            </div>
        </div>
    </div>
</div>

<!-- MODAL EDIT -->
<div class="modal fade" id="modalEditTb" tabindex="-1" role="dialog" data-backdrop="static">
    <div class="modal-dialog modal-lg" role="document">
        <div class="modal-content">
            <div class="modal-header">
                <button type="button" class="close" data-dismiss="modal">&times;</button>
                <h4 class="modal-title">Edit Register Pasien TB (SITB)</h4>
            </div>
            <div class="modal-body">
                <form id="formEditTb">
                    <input type="hidden" id="editIdRegtb" name="id_regtb">
                    <input type="hidden" id="editIdPasien" name="id_pasien">
                    <input type="hidden" id="editIdReguniq" name="id_reguniq">
                    <input type="hidden" id="editRm" name="rm">
                    <input type="hidden" id="editNama" name="nama_pasien">
                    <input type="hidden" id="editNik" name="nik">
                    <input type="hidden" id="editJk" name="jenis_kelamin">
                    <input type="hidden" id="editTglLahir" name="tanggal_lahir">
                    <input type="hidden" id="editAlamat" name="alamat">
                    <div class="row">
                        <div class="col-sm-4"><div class="form-group"><label>No. Reg SITB <span class="text-danger">*</span></label><input id="editNoSitb" name="no_sitb" class="form-control input-sm"></div></div>
                        <div class="col-sm-3"><div class="form-group"><label>Tgl. Reg <span class="text-danger">*</span></label><input id="editTglReg" name="tanggal_reg" type="date" class="form-control input-sm"></div></div>
                        <div class="col-sm-2"><div class="form-group"><label>Jenis Layanan</label><select id="editJenis" name="jenis_layanan" class="form-control input-sm"><option value="RAJAL">RAJAL</option><option value="RANAP">RANAP</option></select></div></div>
                        <div class="col-sm-3"><div class="form-group"><label>Status ANTI HIV</label><select id="editHiv" name="status_anti_hiv" class="form-control input-sm">
                            <option value="BELUM_TES">Belum Tes</option><option value="NEGATIF">Negatif</option><option value="POSITIF">Positif</option><option value="TIDAK_DIKETAHUI">Tidak Diketahui</option>
                        </select></div></div>
                        <div class="col-sm-3"><div class="form-group"><label>ICD-10 TB <span class="text-danger">*</span></label><input id="editIcd" name="icd" class="form-control input-sm"></div></div>
                        <div class="col-sm-5"><div class="form-group"><label>Diagnosa</label><input id="editDiagnosa" name="diagnosa" class="form-control input-sm"></div></div>
                        <div class="col-sm-4"><div class="form-group"><label>Status Akhir Episode</label><select id="editStatusPengobatan" name="status_pengobatan" class="form-control input-sm">
                            <option value="active">active</option><option value="on-hold">on-hold</option><option value="finished">finished</option><option value="cancelled">cancelled</option>
                        </select></div></div>
                        <div class="col-sm-4"><div class="form-group"><label>Tgl. Mulai Pengobatan</label><input id="editTglMulai" name="tanggal_mulai_pengobatan" type="date" class="form-control input-sm"></div></div>
                        <div class="col-sm-4"><div class="form-group"><label>Tgl. Selesai Pengobatan</label><input id="editTglSelesai" name="tanggal_selesai_pengobatan" type="date" class="form-control input-sm"></div></div>
                    </div>
                </form>
            </div>
            <div class="modal-footer">
                <button type="button" class="btn btn-default" data-dismiss="modal">Batal</button>
                <button type="button" id="btnSaveEdit" class="btn btn-primary">Simpan Perubahan</button>
            </div>
        </div>
    </div>
</div>

<!-- MODAL KTP -->
<div class="modal fade" id="modalKtp" tabindex="-1" role="dialog" data-backdrop="static">
    <div class="modal-dialog modal-sm" role="document"><div class="modal-content">
        <div class="modal-header"><button type="button" class="close" data-dismiss="modal">&times;</button><h4 class="modal-title">Edit No. KTP / NIK</h4></div>
        <div class="modal-body">
            <input type="hidden" id="ktpIdRegtb">
            <div class="form-group"><label>No. KTP / NIK (16 digit)</label><input type="text" id="ktpNik" class="form-control input-sm" maxlength="16"></div>
            <div class="text-muted"><small>NIK dipakai untuk validasi IHS ID SATUSEHAT.</small></div>
        </div>
        <div class="modal-footer"><button type="button" class="btn btn-default" data-dismiss="modal">Batal</button><button type="button" id="btnSaveKtp" class="btn btn-primary">Simpan</button></div>
    </div></div>
</div>

<!-- MODAL ANTI HIV -->
<div class="modal fade" id="modalHiv" tabindex="-1" role="dialog" data-backdrop="static">
    <div class="modal-dialog modal-sm" role="document"><div class="modal-content">
        <div class="modal-header"><button type="button" class="close" data-dismiss="modal">&times;</button><h4 class="modal-title">Edit Status ANTI HIV</h4></div>
        <div class="modal-body">
            <input type="hidden" id="hivIdRegtb">
            <div class="form-group"><label>Status ANTI HIV</label><select id="hivStatus" class="form-control input-sm">
                <option value="BELUM_TES">Belum Tes</option><option value="NEGATIF">Negatif</option><option value="POSITIF">Positif</option><option value="TIDAK_DIKETAHUI">Tidak Diketahui</option>
            </select></div>
        </div>
        <div class="modal-footer"><button type="button" class="btn btn-default" data-dismiss="modal">Batal</button><button type="button" id="btnSaveHiv" class="btn btn-primary">Simpan</button></div>
    </div></div>
</div>

<script>
    window.PROGNAS_BASE = '<?php echo rtrim(site_url('prognas_tb'), '/'); ?>';
</script>
<script src="<?php echo base_url('asset/js/libs/jquery-2.0.2.min.js'); ?>"></script>
<script src="<?php echo base_url('asset/js/bootstrap/bootstrap.min.js'); ?>"></script>
<script src="<?php echo base_url('asset/js/plugin/datatables/jquery.dataTables.js'); ?>"></script>
<script src="<?php echo base_url('asset/js/plugin/datatables/dataTables.bootstrap.min.js'); ?>"></script>
<script src="<?php echo base_url('asset/prognas_tb/prognas_tb.js'); ?>"></script>
</body>
</html>
