(function ($) {
    'use strict';

    var BASE = (window.PROGNAS_BASE || '').replace(/\/$/, '');
    var table = null;

    function esc(v) {
        return String(v == null ? '' : v).replace(/[&<>"']/g, function (c) {
            return ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c];
        });
    }

    function todayYmd() {
        var d = new Date();
        return d.getFullYear() + '-' + String(d.getMonth() + 1).padStart(2, '0') + '-' + String(d.getDate()).padStart(2, '0');
    }

    function firstDayOfMonth() {
        var d = new Date();
        return d.getFullYear() + '-' + String(d.getMonth() + 1).padStart(2, '0') + '-01';
    }

    function inputToDmy(v) {
        if (!v) return '';
        var parts = String(v).split('-');
        if (parts.length !== 3) return v;
        return parts[2] + '/' + parts[1] + '/' + parts[0];
    }

    function showAlert(kind, message) {
        var $el = $('#prognasAlert');
        $el.removeClass('alert-success alert-danger alert-warning alert-info');
        $el.addClass(kind === 'ok' ? 'alert-success' : (kind === 'warn' ? 'alert-warning' : 'alert-danger'));
        $el.html(esc(message)).show();
        try { $('html, body').animate({ scrollTop: 0 }, 150); } catch (e) {}
    }

    function clearAlert() {
        $('#prognasAlert').hide().empty();
    }

    function getFilters() {
        return {
            tgl_awal: $('#fTglAwal').val() || '',
            tgl_akhir: $('#fTglAkhir').val() || '',
            jenis_layanan: $('#fJenis').val() || '',
            status_sync: $('#fStatusSync').val() || '',
            search: $.trim($('#fSearch').val() || '')
        };
    }

    function statusBadge(row) {
        var status = row.satusehat_sync_status || 'pending';
        var cls = 'label-default';
        if (status === 'synced') cls = 'label-success';
        else if (status === 'error') cls = 'label-danger';
        else if (status === 'syncing') cls = 'label-info';
        else cls = 'label-warning';
        var title = row.satusehat_sync_message ? ' title="' + esc(row.satusehat_sync_message) + '"' : '';
        return '<span class="label ' + cls + '"' + title + '>' + esc(row.satusehat_sync_status_label || status) + '</span>';
    }

    function initTable() {
        table = $('#dt_prognas_tb').DataTable({
            processing: true,
            serverSide: true,
            pageLength: 10,
            lengthMenu: [[10, 25, 50, 100], [10, 25, 50, 100]],
            order: [[1, 'desc']],
            searchDelay: 400,
            ajax: function (data, callback) {
                var f = getFilters();
                data.tgl_awal = f.tgl_awal;
                data.tgl_akhir = f.tgl_akhir;
                data.jenis_layanan = f.jenis_layanan;
                data.status_sync = f.status_sync;
                data.search = data.search || {};
                data.search.value = f.search;
                data.search.regex = false;
                $.ajax({
                    url: BASE + '/get_data',
                    type: 'POST',
                    data: data,
                    dataType: 'json',
                    success: function (json) { callback(json); },
                    error: function (xhr) {
                        var msg = 'Gagal memuat data (' + xhr.status + ')';
                        try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
                        showAlert('err', msg);
                        callback({ draw: data.draw, recordsTotal: 0, recordsFiltered: 0, data: [] });
                    }
                });
            },
            columns: [
                {
                    data: null, orderable: false, searchable: false, width: '55px',
                    render: function (data, type, row) {
                        return '<button type="button" class="btn btn-xs btn-default btn-expand" data-id="' + esc(row.id_regtb) + '" title="Lihat detail pengobatan & log SATUSEHAT">+</button> <span>' + esc(row.no) + '</span>';
                    }
                },
                { data: 'tanggal_reg' },
                { data: 'rm' },
                { data: 'nama' },
                { data: 'nik' },
                { data: 'jenis_kelamin_label' },
                { data: 'tanggal_lahir' },
                { data: 'usia' },
                { data: 'alamat' },
                { data: 'icd' },
                { data: 'diagnosa' },
                { data: 'no_sitb' },
                { data: 'jenis_layanan' },
                { data: 'status_anti_hiv_label' },
                { data: null, render: function (data, type, row) { return statusBadge(row); } },
                {
                    data: null, orderable: false, searchable: false,
                    render: function (data, type, row) {
                        var id = esc(row.id_regtb);
                        return '<div class="btn-group btn-group-xs">' +
                            '<button type="button" class="btn btn-primary btn-edit" data-id="' + id + '">Edit</button>' +
                            '<button type="button" class="btn btn-warning btn-ktp" data-id="' + id + '" data-nik="' + esc(row.nik) + '">Edit No KTP</button>' +
                            '<button type="button" class="btn btn-info btn-hiv" data-id="' + id + '" data-status="' + esc(row.status_anti_hiv) + '">Edit ANTI HIV</button>' +
                            '<button type="button" class="btn btn-success btn-sync" data-id="' + id + '">Sync SATUSEHAT</button>' +
                            '</div>';
                    }
                }
            ],
            language: {
                processing: 'Memuat data...',
                emptyTable: 'Belum ada data register pasien TB.',
                search: 'Cari:',
                lengthMenu: 'Tampilkan _MENU_ data',
                info: 'Menampilkan _START_ - _END_ dari _TOTAL_ data',
                paginate: { previous: 'Sebelumnya', next: 'Berikutnya' }
            }
        });
    }

    function reloadTable() {
        if (table) table.ajax.reload(null, false);
    }

    function loadDetailRow(btn) {
        var tr = $(btn).closest('tr');
        var row = table.row(tr);
        var id = $(btn).data('id');
        if (row.child.isShown()) {
            row.child.hide();
            $(btn).text('+');
            return;
        }
        $(btn).text('…');
        $.get(BASE + '/detail/' + encodeURIComponent(id))
            .done(function (res) {
                if (!res || !res.success) {
                    showAlert('err', (res && res.message) || 'Gagal memuat detail.');
                    $(btn).text('+');
                    return;
                }
                $(btn).text('−');
                row.child(buildDetailHtml(res)).show();
            })
            .fail(function (xhr) {
                var msg = 'Gagal memuat detail (' + xhr.status + ')';
                try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
                showAlert('err', msg);
                $(btn).text('+');
            });
    }

    function buildDetailHtml(res) {
        var r = res.row || {};
        var logs = res.logs || [];
        var logRows = '';
        if (logs.length) {
            logs.forEach(function (log) {
                logRows += '<tr>' +
                    '<td>' + esc(log.created_at) + '</td>' +
                    '<td>' + esc(log.action) + '</td>' +
                    '<td>' + (log.success ? '<span class="label label-success">OK</span>' : '<span class="label label-danger">GAGAL</span>') + '</td>' +
                    '<td>' + esc(log.http_status) + '</td>' +
                    '<td>' + esc(log.episode_of_care_id) + '</td>' +
                    '<td>' + esc(log.message) + '</td>' +
                    '<td>' + esc(log.created_by) + '</td>' +
                    '</tr>';
            });
        } else {
            logRows = '<tr><td colspan="7" class="text-center text-muted">Belum ada log sinkron SATUSEHAT.</td></tr>';
        }
        return '<div class="prognas-detail">' +
            '<div class="row">' +
            '<div class="col-sm-6">' +
            '<table class="table table-bordered table-condensed">' +
            '<tr><th width="180">Status Pengobatan</th><td>' + esc(r.status_pengobatan) + '</td></tr>' +
            '<tr><th>Tgl. Mulai Pengobatan</th><td>' + esc(r.tanggal_mulai_pengobatan) + '</td></tr>' +
            '<tr><th>Tgl. Selesai Pengobatan</th><td>' + esc(r.tanggal_selesai_pengobatan) + '</td></tr>' +
            '<tr><th>ID EpisodeOfCare</th><td><code>' + esc(r.satusehat_episode_of_care_id || '—') + '</code></td></tr>' +
            '<tr><th>ID Encounter</th><td><code>' + esc(r.satusehat_encounter_id || '—') + '</code></td></tr>' +
            '<tr><th>ID Condition</th><td><code>' + esc(r.satusehat_condition_id || '—') + '</code></td></tr>' +
            '<tr><th>IHS ID Patient</th><td><code>' + esc(r.satusehat_patient_id || '—') + '</code></td></tr>' +
            '</table>' +
            '</div>' +
            '<div class="col-sm-6">' +
            '<table class="table table-bordered table-condensed">' +
            '<tr><th width="180">Status SATUSEHAT</th><td>' + statusBadge(r) + '</td></tr>' +
            '<tr><th>Pesan Terakhir</th><td>' + esc(r.satusehat_sync_message || '—') + '</td></tr>' +
            '<tr><th>Terakhir Sync</th><td>' + esc(r.satusehat_synced_at || '—') + '</td></tr>' +
            '</table>' +
            '</div>' +
            '</div>' +
            '<div class="table-responsive"><table class="table table-bordered table-condensed table-hover">' +
            '<thead><tr><th>Waktu</th><th>Aksi</th><th>Status</th><th>HTTP</th><th>ID EpisodeOfCare</th><th>Pesan</th><th>User</th></tr></thead>' +
            '<tbody>' + logRows + '</tbody></table></div>' +
            '</div>';
    }

    function callAction(url, data, okMessage) {
        clearAlert();
        return $.ajax({
            url: url,
            type: 'POST',
            data: data || {},
            dataType: 'json'
        }).done(function (res) {
            if (res && res.success) {
                showAlert('ok', (res.message || okMessage || 'Berhasil.'));
            } else {
                showAlert('err', 'Gagal: ' + ((res && res.message) || 'Kesalahan tidak diketahui.'));
            }
            reloadTable();
            return res;
        }).fail(function (xhr) {
            var msg = 'Terjadi kesalahan (' + xhr.status + ')';
            try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
            showAlert('err', msg);
        });
    }

    /* ---------- Lookup pasien (modal Tambah) ---------- */
    function syncLookupMode() {
        var mode = $('#addLookupMode').val();
        $('#addLookupJenis').toggle(mode === 'kunjungan');
    }

    function doLookup() {
        var mode = $('#addLookupMode').val();
        var q = $.trim($('#addLookupQ').val());
        if (q === '') {
            $('#lookupResult').html('<div class="text-muted">Masukkan kata kunci RM / Nama / NIK.</div>');
            return;
        }
        $('#lookupResult').html('<div class="text-muted">Mencari pasien...</div>');
        $.get(BASE + '/lookup_pasien', { mode: mode, q: q, jenis: $('#addLookupJenis').val() })
            .done(function (res) {
                if (!res || !res.success) {
                    $('#lookupResult').html('<div class="text-danger">' + esc((res && res.message) || 'Gagal mencari pasien.') + '</div>');
                    return;
                }
                var rows = res.rows || [];
                if (!rows.length) {
                    $('#lookupResult').html('<div class="text-muted">Pasien / kunjungan tidak ditemukan.</div>');
                    return;
                }
                var html = '<div class="table-responsive"><table class="table table-bordered table-condensed table-hover">' +
                    '<thead><tr><th>RM</th><th>Nama</th><th>NIK</th><th>JK</th><th>Tgl Lahir</th>' +
                    (mode === 'kunjungan' ? '<th>No. Reg</th><th>Tgl Reg</th><th>Jenis</th>' : '') +
                    '<th></th></tr></thead><tbody>';
                rows.forEach(function (p, idx) {
                    html += '<tr>' +
                        '<td>' + esc(p.rm) + '</td><td>' + esc(p.nama) + '</td><td>' + esc(p.nik) + '</td>' +
                        '<td>' + esc(p.jenis_kelamin) + '</td><td>' + esc(p.tanggal_lahir) + '</td>' +
                        (mode === 'kunjungan' ? '<td>' + esc(p.regno) + '</td><td>' + esc(p.tanggal_reg) + '</td><td>' + esc(p.jenis_layanan) + '</td>' : '') +
                        '<td><button type="button" class="btn btn-xs btn-success btn-pilih-pasien" data-idx="' + idx + '">Pilih</button></td>' +
                        '</tr>';
                });
                html += '</tbody></table></div>';
                $('#lookupResult').html(html).data('rows', rows);
            })
            .fail(function (xhr) {
                var msg = 'Gagal mencari pasien (' + xhr.status + ')';
                try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
                $('#lookupResult').html('<div class="text-danger">' + esc(msg) + '</div>');
            });
    }

    function pilihPasien(idx) {
        var rows = $('#lookupResult').data('rows') || [];
        var p = rows[idx];
        if (!p) return;
        $('#addIdPasien').val(p.id_pasien || '');
        $('#addIdReguniq').val(p.id_reguniq || '');
        $('#addRm').val(p.rm || '');
        $('#addNama').val(p.nama || '');
        $('#addNik').val(p.nik || '');
        $('#addJk').val(p.jenis_kelamin || '');
        $('#addTglLahir').val(p.tanggal_lahir ? dmyToYmd(p.tanggal_lahir) : '');
        $('#addAlamat').val(p.alamat || '');
        if (p.tanggal_reg) $('#addTglReg').val(dmyToYmd(p.tanggal_reg));
        if (p.jenis_layanan) $('#addJenis').val(p.jenis_layanan);
        $('#lookupResult').html('<div class="text-success">Terpilih: <strong>' + esc(p.rm) + ' — ' + esc(p.nama) + '</strong></div>');
    }

    function dmyToYmd(v) {
        if (!v) return '';
        if (/^\d{4}-\d{2}-\d{2}/.test(v)) return v.substring(0, 10);
        var p = String(v).split('/');
        return p.length === 3 ? (p[2] + '-' + String(p[1]).padStart(2, '0') + '-' + String(p[0]).padStart(2, '0')) : v;
    }

    function resetAddForm() {
        $('#formAddTb')[0].reset();
        $('#addIdPasien, #addIdReguniq, #addRm, #addNama, #addNik, #addJk, #addTglLahir, #addAlamat').val('');
        $('#addTglReg').val(todayYmd());
        $('#addTglMulai').val(todayYmd());
        $('#addLookupQ').val('');
        $('#lookupResult').empty();
        $('#addLookupMode').val('master');
        syncLookupMode();
        $('#addJenis').val('RAJAL');
        $('#addHiv').val('BELUM_TES');
        $('#addStatusPengobatan').val('active');
    }

    function openEdit(id) {
        $.get(BASE + '/detail/' + encodeURIComponent(id))
            .done(function (res) {
                if (!res || !res.success) { showAlert('err', (res && res.message) || 'Data tidak ditemukan.'); return; }
                var r = res.row || {};
                $('#editIdRegtb').val(r.id_regtb || '');
                $('#editIdPasien').val(r.id_pasien || '');
                $('#editIdReguniq').val(r.id_reguniq || '');
                $('#editRm').val(r.rm || '');
                $('#editNama').val(r.nama || '');
                $('#editNik').val(r.nik || '');
                $('#editJk').val(r.jenis_kelamin || '');
                $('#editTglLahir').val(r.tanggal_lahir ? dmyToYmd(r.tanggal_lahir) : '');
                $('#editAlamat').val(r.alamat || '');
                $('#editNoSitb').val(r.no_sitb || '');
                $('#editTglReg').val(r.tanggal_reg_raw || (r.tanggal_reg ? dmyToYmd(r.tanggal_reg) : ''));
                $('#editJenis').val(r.jenis_layanan || 'RAJAL');
                $('#editHiv').val(r.status_anti_hiv || 'BELUM_TES');
                $('#editIcd').val(r.icd || '');
                $('#editDiagnosa').val(r.diagnosa || '');
                $('#editStatusPengobatan').val(r.status_pengobatan || 'active');
                $('#editTglMulai').val(r.tanggal_mulai_pengobatan ? dmyToYmd(r.tanggal_mulai_pengobatan) : '');
                $('#editTglSelesai').val(r.tanggal_selesai_pengobatan ? dmyToYmd(r.tanggal_selesai_pengobatan) : '');
                $('#modalEditTb').modal('show');
            })
            .fail(function (xhr) { showAlert('err', 'Gagal memuat data (' + xhr.status + ')'); });
    }

    /* ---------- Events ---------- */
    $(function () {
        $('#fTglAwal').val(firstDayOfMonth());
        $('#fTglAkhir').val(todayYmd());
        initTable();

        $('#btnFilter').on('click', function () { clearAlert(); reloadTable(); });
        $('#btnReset').on('click', function () {
            $('#fTglAwal').val(firstDayOfMonth());
            $('#fTglAkhir').val(todayYmd());
            $('#fJenis').val('');
            $('#fStatusSync').val('');
            $('#fSearch').val('');
            clearAlert();
            reloadTable();
        });

        $('#btnAdd').on('click', function () { resetAddForm(); $('#modalAddTb').modal('show'); });
        $('#addLookupMode').on('change', syncLookupMode);
        $('#btnLookupPasien').on('click', doLookup);
        $('#addLookupQ').on('keypress', function (e) { if (e.which === 13) { e.preventDefault(); doLookup(); } });

        $('#lookupResult').on('click', '.btn-pilih-pasien', function () {
            pilihPasien(parseInt($(this).data('idx'), 10));
        });

        $('#btnSaveAdd').on('click', function () {
            if (!$('#addIdPasien').val()) { showAlert('err', 'Pilih pasien terlebih dahulu.'); return; }
            if (!$('#addNoSitb').val().trim()) { showAlert('err', 'No. Reg SITB wajib diisi.'); return; }
            if (!$('#addIcd').val().trim()) { showAlert('err', 'ICD-10 TB wajib diisi (mis. A15.0).'); return; }
            var btn = $(this); btn.prop('disabled', true);
            $.ajax({
                url: BASE + '/add', type: 'POST', data: $('#formAddTb').serialize(), dataType: 'json'
            }).done(function (res) {
                if (res && res.success) {
                    $('#modalAddTb').modal('hide');
                    showAlert('ok', res.message || 'Data berhasil disimpan.');
                    reloadTable();
                } else {
                    showAlert('err', (res && res.message) || 'Gagal menyimpan data.');
                }
            }).fail(function (xhr) {
                var msg = 'Gagal menyimpan data (' + xhr.status + ')';
                try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
                showAlert('err', msg);
            }).always(function () { btn.prop('disabled', false); });
        });

        $('#dt_prognas_tb tbody').on('click', '.btn-expand', function () { loadDetailRow(this); });
        $('#dt_prognas_tb tbody').on('click', '.btn-edit', function () { openEdit($(this).data('id')); });
        $('#dt_prognas_tb tbody').on('click', '.btn-ktp', function () {
            $('#ktpIdRegtb').val($(this).data('id'));
            $('#ktpNik').val($(this).data('nik') || '');
            $('#modalKtp').modal('show');
        });
        $('#dt_prognas_tb tbody').on('click', '.btn-hiv', function () {
            $('#hivIdRegtb').val($(this).data('id'));
            $('#hivStatus').val($(this).data('status') || 'BELUM_TES');
            $('#modalHiv').modal('show');
        });
        $('#dt_prognas_tb tbody').on('click', '.btn-sync', function () {
            var id = $(this).data('id');
            var btn = $(this); btn.prop('disabled', true).text('Menyinkronkan...');
            clearAlert();
            $.ajax({
                url: BASE + '/sync_episode/' + encodeURIComponent(id), type: 'POST', data: {}, dataType: 'json'
            }).done(function (res) {
                if (res && res.success) {
                    showAlert('ok', res.message || 'EpisodeOfCare berhasil disinkronkan.');
                } else {
                    showAlert('err', 'Sync SATUSEHAT gagal: ' + ((res && res.message) || 'Kesalahan tidak diketahui.'));
                }
            }).fail(function (xhr) {
                var msg = 'Sync SATUSEHAT gagal (' + xhr.status + ')';
                try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
                showAlert('err', msg);
            }).always(function () {
                btn.prop('disabled', false).text('Sync SATUSEHAT');
                reloadTable();
            });
        });

        $('#btnSaveEdit').on('click', function () {
            var btn = $(this); btn.prop('disabled', true);
            $.ajax({ url: BASE + '/edit', type: 'POST', data: $('#formEditTb').serialize(), dataType: 'json' })
                .done(function (res) {
                    if (res && res.success) {
                        $('#modalEditTb').modal('hide');
                        showAlert('ok', res.message || 'Data diperbarui.');
                        reloadTable();
                    } else {
                        showAlert('err', (res && res.message) || 'Gagal memperbarui data.');
                    }
                })
                .fail(function (xhr) {
                    var msg = 'Gagal memperbarui data (' + xhr.status + ')';
                    try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
                    showAlert('err', msg);
                })
                .always(function () { btn.prop('disabled', false); });
        });

        $('#btnSaveKtp').on('click', function () {
            $.post(BASE + '/edit_ktp', { id_regtb: $('#ktpIdRegtb').val(), nik: $.trim($('#ktpNik').val()) }, function (res) {
                if (res && res.success) { $('#modalKtp').modal('hide'); showAlert('ok', res.message || 'KTP diperbarui.'); reloadTable(); }
                else { showAlert('err', (res && res.message) || 'Gagal memperbarui KTP.'); }
            }, 'json').fail(function (xhr) {
                var msg = 'Gagal memperbarui KTP';
                try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
                showAlert('err', msg);
            });
        });

        $('#btnSaveHiv').on('click', function () {
            $.post(BASE + '/edit_antihiv', { id_regtb: $('#hivIdRegtb').val(), status_anti_hiv: $('#hivStatus').val() }, function (res) {
                if (res && res.success) { $('#modalHiv').modal('hide'); showAlert('ok', res.message || 'Status ANTI HIV diperbarui.'); reloadTable(); }
                else { showAlert('err', (res && res.message) || 'Gagal memperbarui status ANTI HIV.'); }
            }, 'json').fail(function (xhr) {
                var msg = 'Gagal memperbarui status ANTI HIV';
                try { if (xhr.responseJSON && xhr.responseJSON.message) msg = xhr.responseJSON.message; } catch (e) {}
                showAlert('err', msg);
            });
        });

        $('#btnExport').on('click', function () {
            var f = getFilters();
            var qs = $.param({
                tgl_awal: inputToDmy(f.tgl_awal),
                tgl_akhir: inputToDmy(f.tgl_akhir),
                jenis_layanan: f.jenis_layanan,
                status_sync: f.status_sync,
                cari: f.search
            });
            window.open(BASE + '/export?' + qs, '_blank');
        });
    });
})(jQuery);
