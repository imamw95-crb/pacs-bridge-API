use std::path::PathBuf;

/// Folder basis konfigurasi bridge (`setting.txt`, `data/`).
///
/// Di server, jalankan proses dari folder aplikasi (seperti `php -S ... -t public`) atau
/// set `PACS_BASE_DIR` ke folder yang berisi `setting.txt` dan `data/`.
pub fn base_dir() -> PathBuf {
    match std::env::var("PACS_BASE_DIR") {
        Ok(value) if !value.trim().is_empty() => PathBuf::from(value),
        _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    }
}

pub fn setting_file() -> PathBuf {
    base_dir().join("setting.txt")
}

pub fn data_dir() -> PathBuf {
    base_dir().join("data")
}

pub fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn audit_file() -> PathBuf {
    data_dir().join("audit.log")
}

pub fn callback_log_file() -> PathBuf {
    data_dir().join("callback.log")
}

pub fn notify_state_file() -> PathBuf {
    data_dir().join("notify-state.json")
}

pub fn satusehat_state_file() -> PathBuf {
    data_dir().join("satusehat-sent.json")
}

pub fn resend_encounter_state_file() -> PathBuf {
    data_dir().join("resend-encounters-state.json")
}

pub fn resend_resource_state_file() -> PathBuf {
    data_dir().join("resend-resources-state.json")
}

pub fn generate_resource_state_file() -> PathBuf {
    data_dir().join("generate-resources-state.json")
}

pub fn patient_directory_file() -> PathBuf {
    data_dir().join("patient-directory.json")
}

pub fn prognas_tb_file() -> PathBuf {
    data_dir().join("prognas-tb.json")
}

pub fn hiv_register_file() -> PathBuf {
    data_dir().join("hiv-register.json")
}

pub fn gizi_orders_file() -> PathBuf {
    data_dir().join("gizi-orders.json")
}

pub fn radiologi_service_requests_file() -> PathBuf {
    data_dir().join("radiologi-service-requests.json")
}

pub fn radiologi_loinc_map_file() -> PathBuf {
    data_dir().join("radiologi-loinc-map.json")
}

pub fn eresume_file() -> PathBuf {
    data_dir().join("e-resume.json")
}

pub fn immunization_file() -> PathBuf {
    data_dir().join("immunization.json")
}

pub fn medication_file() -> PathBuf {
    data_dir().join("medication.json")
}

pub fn kfa_master_file() -> PathBuf {
    data_dir().join("kfa-master.json")
}

pub fn practitioner_map_file() -> PathBuf {
    data_dir().join("practitioner-map.json")
}

pub fn patient_ihs_cache_file() -> PathBuf {
    data_dir().join("patient-ihs-cache.json")
}

pub fn nik_not_found_file() -> PathBuf {
    data_dir().join("nik-not-found.json")
}

pub fn expertise_dir() -> PathBuf {
    data_dir().join("expertise")
}

pub fn dashboard_file() -> PathBuf {
    base_dir().join("public").join("dashboard.html")
}

pub fn ollama_hint_file() -> PathBuf {
    data_dir().join("integrasiollama").join("ip ollama")
}

pub fn ensure_parent(path: &std::path::Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
}

pub fn ensure_dir(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
}
