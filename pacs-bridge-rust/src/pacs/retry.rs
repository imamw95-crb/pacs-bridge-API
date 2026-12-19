/// Deteksi galat permanen (data master SIMRS / duplikasi / validasi tetap) yang
/// tidak akan sembuh dengan retry otomatis. Record tetap berstatus `error` dan
/// dilewati `auto_sync` sampai data diperbaiki atau operator menekan Sync manual.
pub fn is_permanent_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    const PATTERNS: &[&str] = &[
        "nik tidak valid",
        "nik/ktp pasien belum valid",
        "tidak sesuai",
        "demografi pasien belum lengkap",
        "patient tidak ditemukan di mpi",
        "invalid_nik",
        "incomplete_demographics",
        "nik_not_found_mpi",
        "practitioner ihs id dokter",
        "tidak ditemukan di satusehat",
        "diagnosa (icd-10) e-resume kosong",
        "duplicated episodeofcare",
        "found duplicate",
        "belum bisa ditentukan otomatis",
        "no. rm / no. reg / tanggal registrasi gizi kosong",
        "diet gizi belum diisi",
        "icd-10 tb kosong",
        "tanggal register/no. rm tb kosong",
        "wajib diisi",
    ];
    PATTERNS.iter().any(|pattern| lower.contains(pattern))
}

#[cfg(test)]
mod tests {
    use super::is_permanent_error;

    #[test]
    fn galat_data_master_dianggap_permanen() {
        assert!(is_permanent_error(
            "Patient tidak ditemukan di MPI SatuSehat dan pendaftaran otomatis ditolak: nama_lengkap TIDAK SESUAI"
        ));
        assert!(is_permanent_error("NIK tidak valid (harus 16 digit numerik dan bukan angka dummy)"));
        assert!(is_permanent_error(
            "Patient IHS gagal (INCOMPLETE_DEMOGRAPHICS): Data demografi pasien belum lengkap untuk pendaftaran Patient baru"
        ));
        assert!(is_permanent_error(
            "Practitioner IHS ID dokter \"dr. Kiki Mario, Sp.B\" tidak ditemukan di SATUSEHAT."
        ));
        assert!(is_permanent_error("Diagnosa (ICD-10) E-Resume kosong — Encounter finished wajib memiliki diagnosis."));
        assert!(is_permanent_error("found duplicated EpisodeOfCare Type with status active. (Rule Number: 10109)"));
        assert!(is_permanent_error("Kode KFA obat \"KUMORIN CAPS\" belum bisa ditentukan otomatis; pilih mapping manual."));
    }

    #[test]
    fn galat_sementara_tetap_diretry() {
        assert!(!is_permanent_error(
            "Encounter SATUSEHAT belum tersedia untuk Regno A261200289 (No. RM A052432)."
        ));
        assert!(!is_permanent_error("Autentikasi API SatuSehat gagal (HTTP 429)."));
        assert!(!is_permanent_error(
            "Error transport/API SatuSehat: POST /Patient HTTP 500: {\"resourceType\":\"OperationOutcome\"}"
        ));
        assert!(!is_permanent_error("Koneksi ke API SATUSEHAT gagal: timeout"));
    }
}
