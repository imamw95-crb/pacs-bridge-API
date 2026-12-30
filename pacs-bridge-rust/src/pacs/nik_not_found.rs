use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pacs::audit;
use crate::pacs::error::BridgeError;
use crate::pacs::patient_resolver::PatientIhsCache;
use crate::pacs::paths;
use crate::pacs::satusehat::{self, SatusehatConfig};

/// Setiap gagal resolve Patient/Practitioner IHS dicatat di sini dengan
/// `no_nik` untuk pasien dan `is_nakes` true untuk nakes/dokter.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NikNotFoundEntry {
    #[serde(default)]
    pub nama: String,
    #[serde(default)]
    pub no_rm: String,
    #[serde(default)]
    pub no_nik: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub is_nakes: bool,
    #[serde(default)]
    pub eselon: String,
    #[serde(default)]
    pub logged_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct NikNotFoundStore {
    #[serde(default)]
    records: Vec<NikNotFoundEntry>,
}

pub struct NikNotFoundService {
    path: PathBuf,
}

impl Default for NikNotFoundService {
    fn default() -> Self {
        Self::new()
    }
}

impl NikNotFoundService {
    pub fn new() -> Self {
        Self {
            path: paths::nik_not_found_file(),
        }
    }

    fn load(&self) -> NikNotFoundStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return NikNotFoundStore::default();
        };
        serde_json::from_str::<NikNotFoundStore>(&raw).unwrap_or_default()
    }

    fn save_store(&self, store: &NikNotFoundStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let body = serde_json::to_string_pretty(store).map_err(|error| {
            BridgeError::internal(format!("Gagal encode log NIK tidak ditemukan: {error}"))
        })?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{body}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis log NIK tidak ditemukan (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path)
                .map_err(|_| BridgeError::internal("Tidak bisa menyimpan log NIK tidak ditemukan"))?;
        }
        Ok(())
    }

    /// Catat satu gagal resolve: pasien (`is_nakes=false`) atau nakes (`is_nakes=true`).
    /// Nama dan No. RM selalu di-trim agar tidak ada koma/ whitespace.
    pub fn record(
        &self,
        nama: &str,
        no_rm: &str,
        no_nik: &str,
        status: &str,
        message: &str,
        is_nakes: bool,
        eselon: &str,
    ) -> Result<(), BridgeError> {
        let mut store = self.load();
        let entry = NikNotFoundEntry {
            nama: nama.trim().to_owned(),
            no_rm: no_rm.trim().to_owned(),
            no_nik: no_nik.trim().to_owned(),
            status: status.to_owned(),
            message: message.trim().to_owned(),
            is_nakes,
            eselon: eselon.trim().to_owned(),
            logged_at: audit::now_rfc3339(),
        };
        store.records.push(entry);
        self.save_store(&store)
    }

    pub fn count(&self) -> usize {
        self.load().records.len()
    }

    pub fn count_window(&self, from: &str, to: &str) -> usize {
        self.load()
            .records
            .iter()
            .filter(|entry| in_window(&entry.logged_at, from, to))
            .count()
    }

    /// Catat kegagalan dari pesan worker Encounter/resource SIMRS (mis. `Data IHS Nakes Tidak
    /// Ditemukan ... NIK ...`, `ID IHS Pasien Belum Ada`, `No KTP ... Masih Kosong`) supaya
    /// ikut masuk laporan NIK. `results` = array hasil worker (`regno`, `rm`, `nama`,
    /// `action`, `message`).
    pub async fn record_from_results(
        &self,
        config: &SatusehatConfig,
        results: &[Value],
    ) -> Result<usize, BridgeError> {
        let issues: Vec<(Value, NikIssue)> = results
            .iter()
            .filter(|row| {
                let action = text_of(row.get("action"));
                !matches!(
                    action.as_str(),
                    "sent" | "already" | "warning" | "dry-run" | ""
                )
            })
            .filter_map(|row| {
                let message = text_of(row.get("message"));
                classify_nik_message(&message).map(|issue| (row.clone(), issue))
            })
            .collect();
        if issues.is_empty() {
            return Ok(0);
        }
        let eselon_map = crate::pacs::eresume::ResumeService::new().eselon_by_regno();
        let cache = PatientIhsCache::new();
        let mut store = self.load();
        let mut recorded = 0usize;
        for (row, issue) in issues {
            let regno = text_of(row.get("regno"));
            let rm = {
                let value = text_of(row.get("rm"));
                if value.is_empty() { regno.clone() } else { value }
            };
            let eselon = eselon_map
                .get(&regno.to_uppercase())
                .cloned()
                .unwrap_or_default();
            let mut no_nik = issue.no_nik.clone();
            if !issue.is_nakes && no_nik.trim().is_empty() && !rm.trim().is_empty() {
                no_nik = resolve_nik(&cache, config, &rm).await;
            }
            if let Some(existing) = store.records.iter_mut().find(|entry| {
                entry.is_nakes == issue.is_nakes
                    && entry.status.trim() == issue.status
                    && if issue.is_nakes {
                        entry.nama.trim().eq_ignore_ascii_case(issue.nama.trim())
                    } else {
                        entry.no_rm.trim().eq_ignore_ascii_case(rm.trim())
                    }
            }) {
                if existing.no_nik.trim().is_empty() && !no_nik.trim().is_empty() {
                    existing.no_nik = no_nik.trim().to_owned();
                }
                if existing.eselon.trim().is_empty() && !eselon.is_empty() {
                    existing.eselon = eselon;
                }
                continue;
            }
            let nama = if issue.is_nakes {
                issue.nama.clone()
            } else {
                text_of(row.get("nama"))
            };
            let logged_at = {
                let value = text_of(row.get("logged_at"));
                if value.is_empty() {
                    audit::now_rfc3339()
                } else {
                    value
                }
            };
            store.records.push(NikNotFoundEntry {
                nama: nama.trim().to_owned(),
                no_rm: rm.trim().to_owned(),
                no_nik: no_nik.trim().to_owned(),
                status: issue.status.to_owned(),
                message: text_of(row.get("message")),
                is_nakes: issue.is_nakes,
                eselon,
                logged_at,
            });
            recorded += 1;
        }
        if recorded > 0 {
            store.records.sort_by(|a, b| a.logged_at.cmp(&b.logged_at));
            self.save_store(&store)?;
        }
        Ok(recorded)
    }

    /// Isi log dari kegagalan NIK yang tersimpan di state worker
    /// (`resend-encounters-state.json`, `resend-resources-state.json`,
    /// `generate-resources-state.json`) sebelum hook `record_from_results` ada.
    pub async fn backfill_from_worker_state(
        &self,
        config: &SatusehatConfig,
    ) -> Result<usize, BridgeError> {
        let mut results: Vec<Value> = Vec::new();
        for path in [
            paths::resend_encounter_state_file(),
            paths::resend_resource_state_file(),
            paths::generate_resource_state_file(),
        ] {
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let Some(records) = value.get("records").and_then(Value::as_object) else {
                continue;
            };
            for (key, entry) in records {
                let message = text_of(entry.get("message"));
                if classify_nik_message(&message).is_none() {
                    continue;
                }
                let regno = key.rsplit('|').next().unwrap_or(key);
                let last_attempt = entry
                    .get("last_attempt")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let logged_at = if last_attempt > 0 {
                    audit::rfc3339_from_unix(last_attempt)
                } else {
                    String::new()
                };
                results.push(json!({
                    "regno": regno,
                    "rm": text_of(entry.get("rm")),
                    "nama": text_of(entry.get("nama")),
                    "action": text_of(entry.get("action")),
                    "message": message,
                    "logged_at": logged_at,
                }));
            }
        }
        self.record_from_results(config, &results).await
    }

    /// Isi log dari kegagalan NIK yang sudah tersimpan di `data/e-resume.json` (sebelum modul
    /// ini ada). NIK diambil dari cache Patient IHS lalu SIMRS (`registrasi_v2`) per No. RM.
    pub async fn backfill_from_eresume(
        &self,
        config: &SatusehatConfig,
    ) -> Result<Value, BridgeError> {
        let raw = std::fs::read_to_string(paths::eresume_file()).unwrap_or_default();
        let store: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let records = store
            .get("records")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut log = self.load();
        let cache = PatientIhsCache::new();
        let mut added = 0usize;
        let mut skipped = 0usize;
        let mut with_nik = 0usize;
        for record in records {
            let status = text_of(record.get("satusehat_bridge_status"));
            if !is_nik_status(&status) {
                continue;
            }
            let rm = text_of(record.get("rm"));
            let nama = text_of(record.get("nama"));
            let eselon = text_of(record.get("eselon"));
            let message = text_of(record.get("satusehat_bridge_message"));
            let logged_at = text_of(record.get("satusehat_bridge_logged_at"));
            let no_nik = resolve_nik(&cache, config, &rm).await;
            if let Some(existing) = log.records.iter_mut().find(|entry| {
                !entry.is_nakes
                    && entry.no_rm.trim().eq_ignore_ascii_case(rm.trim())
                    && entry.status.trim() == status.trim()
            }) {
                if existing.no_nik.trim().is_empty() && !no_nik.is_empty() {
                    existing.no_nik = no_nik;
                }
                if existing.eselon.trim().is_empty() && !eselon.is_empty() {
                    existing.eselon = eselon;
                }
                skipped += 1;
                continue;
            }
            if !no_nik.is_empty() {
                with_nik += 1;
            }
            log.records.push(NikNotFoundEntry {
                nama: nama.trim().to_owned(),
                no_rm: rm.trim().to_owned(),
                no_nik: no_nik.trim().to_owned(),
                status,
                message: message.trim().to_owned(),
                is_nakes: false,
                eselon: eselon.trim().to_owned(),
                logged_at: if logged_at.is_empty() {
                    audit::now_rfc3339()
                } else {
                    logged_at
                },
            });
            added += 1;
        }
        log.records
            .sort_by(|a, b| a.logged_at.cmp(&b.logged_at));
        self.save_store(&log)?;
        Ok(json!({
            "total": log.records.len(),
            "added": added,
            "skipped": skipped,
            "with_nik": with_nik,
        }))
    }

    /// Daftar semua record untuk laporan; tiap item memuat `no_nik` dan `eselon`.
    pub fn list(&self) -> Vec<Value> {
        self.list_window("", "")
    }

    /// Daftar record pada rentang tanggal `from`..`to` (`YYYY-MM-DD`); kosong = semua.
    pub fn list_window(&self, from: &str, to: &str) -> Vec<Value> {
        let store = self.load();
        store
            .records
            .iter()
            .filter(|entry| in_window(&entry.logged_at, from, to))
            .map(|entry| {
                json!({
                    "nama": entry.nama,
                    "no_rm": entry.no_rm,
                    "no_nik": entry.no_nik,
                    "status": entry.status,
                    "message": entry.message,
                    "is_nakes": entry.is_nakes,
                    "eselon": entry.eselon,
                    "logged_at": entry.logged_at,
                })
            })
            .collect()
    }
}

fn in_window(logged_at: &str, from: &str, to: &str) -> bool {
    let date = logged_at.trim().get(..10).unwrap_or("");
    if date.is_empty() {
        return from.trim().is_empty() && to.trim().is_empty();
    }
    if !from.trim().is_empty() && date < from.trim() {
        return false;
    }
    if !to.trim().is_empty() && date > to.trim() {
        return false;
    }
    true
}

/// Hasil deteksi pesan kegagalan NIK dari SIMRS.
pub struct NikIssue {
    pub status: &'static str,
    pub is_nakes: bool,
    pub nama: String,
    pub no_nik: String,
}

/// Deteksi pesan worker SIMRS yang berarti NIK tidak ada / tidak ditemukan.
pub fn classify_nik_message(message: &str) -> Option<NikIssue> {
    let lower = message.to_lowercase();
    if lower.contains("nakes") && lower.contains("tidak ditemukan") {
        let (nama, no_nik) = parse_nakes_detail(message);
        return Some(NikIssue {
            status: "NIK_NOT_FOUND",
            is_nakes: true,
            nama,
            no_nik,
        });
    }
    if lower.contains("ktp nakes") && lower.contains("kosong") {
        return Some(NikIssue {
            status: "NIK_KOSONG",
            is_nakes: true,
            nama: parse_nakes_name(message),
            no_nik: String::new(),
        });
    }
    if lower.contains("ktp pasien") && lower.contains("kosong") {
        return Some(NikIssue {
            status: "NIK_KOSONG",
            is_nakes: false,
            nama: String::new(),
            no_nik: String::new(),
        });
    }
    if lower.contains("invalid_nik") || lower.contains("nik tidak valid") {
        return Some(NikIssue {
            status: "INVALID_NIK",
            is_nakes: false,
            nama: String::new(),
            no_nik: String::new(),
        });
    }
    if lower.contains("id ihs pasien belum ada")
        || lower.contains("ihs id pasien belum tersedia")
        || lower.contains("pasien belum ditemukan di satusehat lewat nik")
        || lower.contains("patient tidak ditemukan di mpi")
    {
        return Some(NikIssue {
            status: "NIK_NOT_FOUND_MPI",
            is_nakes: false,
            nama: String::new(),
            no_nik: String::new(),
        });
    }
    None
}

/// Pesan nakes: `...: NIK 321213650590007, Evy Sulfiani Komala., M.Psi., Psikolog (id_maskar 5994)`.
fn parse_nakes_detail(message: &str) -> (String, String) {
    let after = message.split_once(':').map(|(_, rest)| rest).unwrap_or("");
    let after = after.trim();
    let (nik_part, rest) = match after.split_once(',') {
        Some((left, right)) => (left, right),
        None => (after, ""),
    };
    let no_nik = nik_part
        .chars()
        .filter(|ch| ch.is_ascii_digit())
        .collect::<String>();
    let nama = rest
        .split("(id_maskar")
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches(',')
        .trim()
        .to_owned();
    (nama, no_nik)
}

/// Pesan `No KTP Nakes Masih Kosong: <nama> (id_maskar 0)`.
fn parse_nakes_name(message: &str) -> String {
    let after = message.split_once(':').map(|(_, rest)| rest).unwrap_or("");
    after
        .split("(id_maskar")
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches(',')
        .trim()
        .to_owned()
}

fn text_of(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn is_nik_status(status: &str) -> bool {
    matches!(
        status.trim(),
        "INVALID_NIK" | "INCOMPLETE_DEMOGRAPHICS" | "NIK_NOT_FOUND_MPI"
    )
}

async fn resolve_nik(cache: &PatientIhsCache, config: &SatusehatConfig, rm: &str) -> String {
    if let Some(nik) = cache.nik_of(rm) {
        return nik;
    }
    match satusehat::simrs_patient_nik(config, rm).await {
        Ok(nik) => nik.unwrap_or_default(),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::classify_nik_message;

    #[test]
    fn pesan_nakes_tidak_ditemukan_membawa_nik_dan_nama() {
        let issue = classify_nik_message(
            "Data IHS Nakes Tidak Ditemukan di SATUSEHAT: NIK 321213650590007, Evy Sulfiani Komala., M.Psi., Psikolog (id_maskar 5994)",
        )
        .expect("harus terdeteksi");
        assert!(issue.is_nakes);
        assert_eq!(issue.status, "NIK_NOT_FOUND");
        assert_eq!(issue.no_nik, "321213650590007");
        assert_eq!(issue.nama, "Evy Sulfiani Komala., M.Psi., Psikolog");
    }

    #[test]
    fn pesan_ktp_nakes_kosong_dan_pasien_kosong_dibedakan() {
        let nakes = classify_nik_message("No KTP Nakes Masih Kosong: (id_maskar )").unwrap();
        assert!(nakes.is_nakes);
        assert_eq!(nakes.status, "NIK_KOSONG");
        let pasien = classify_nik_message("No KTP Pasien Masih Kosong").unwrap();
        assert!(!pasien.is_nakes);
        assert_eq!(pasien.status, "NIK_KOSONG");
    }

    #[test]
    fn pesan_ihs_pasien_belum_ada_dan_pesan_lain() {
        let issue = classify_nik_message(
            "ID IHS Pasien Belum Ada (pasien belum ditemukan di SATUSEHAT lewat NIK). Periksa NIK pasien",
        )
        .unwrap();
        assert!(!issue.is_nakes);
        assert_eq!(issue.status, "NIK_NOT_FOUND_MPI");
        assert!(classify_nik_message("Code not found: 'O631'").is_none());
    }
}