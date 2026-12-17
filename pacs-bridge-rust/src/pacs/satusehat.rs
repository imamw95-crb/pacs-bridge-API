use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use laravel::http::HeaderMap;
use laravel::http::client;
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::config::is_truthy;
use crate::pacs::error::BridgeError;
use crate::pacs::lock::FileLock;
use crate::pacs::orthanc::OrthancClient;
use crate::pacs::paths;
use crate::pacs::settings::Settings;
use crate::pacs::studies::query_one;

const DEFAULT_SIMRS_URL: &str = "http://10.4.0.22/simrs/index.php";
const DEFAULT_DCMROUTER: &str = "DCMROUTER";
const DEFAULT_DAYS: u32 = 7;
const PAGE_SIZE: usize = 1000;
const SIMRS_TIMEOUT: u64 = 30;
const SATUSEHAT_API_BASE: &str = "https://api-satusehat.kemkes.go.id";

/// Konfigurasi integrasi SatuSehat (SIMRS monitoring + DICOM Router Kemenkes).
#[derive(Debug, Clone)]
pub struct SatusehatConfig {
    pub simrs_url: String,
    pub simrs_user: String,
    pub simrs_password: String,
    pub dcmrouter_aet: String,
    pub client_id: String,
    pub client_secret: String,
    pub org_id: String,
    pub days: u32,
    pub enabled: bool,
}

impl Default for SatusehatConfig {
    fn default() -> Self {
        Self {
            simrs_url: DEFAULT_SIMRS_URL.to_owned(),
            simrs_user: String::new(),
            simrs_password: String::new(),
            dcmrouter_aet: DEFAULT_DCMROUTER.to_owned(),
            client_id: String::new(),
            client_secret: String::new(),
            org_id: String::new(),
            days: DEFAULT_DAYS,
            enabled: false,
        }
    }
}

impl SatusehatConfig {
    /// `data/settings.json` lalu override environment `PACS_*`.
    pub fn load() -> Self {
        let settings = Settings::default().all();
        let text = |key: &str| -> String {
            settings
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_owned()
        };

        let mut config = Self {
            simrs_url: {
                let value = text("simrs_url");
                if value.is_empty() {
                    DEFAULT_SIMRS_URL.to_owned()
                } else {
                    value
                }
            }
            .trim_end_matches('/')
            .to_owned(),
            simrs_user: text("simrs_user"),
            simrs_password: text("simrs_password"),
            dcmrouter_aet: {
                let value = text("dcmrouter_aet").to_uppercase();
                if value.is_empty() {
                    DEFAULT_DCMROUTER.to_owned()
                } else {
                    value
                }
            },
            client_id: text("satusehat_client_id"),
            client_secret: text("satusehat_client_secret"),
            org_id: text("satusehat_org_id"),
            days: settings
                .get("satusehat_days")
                .and_then(Value::as_u64)
                .map(|value| value as u32)
                .unwrap_or(DEFAULT_DAYS)
                .clamp(1, 30),
            enabled: settings
                .get("satusehat_enabled")
                .map(is_truthy)
                .unwrap_or(false),
        };

        let env = |name: &str| -> Option<String> {
            std::env::var(name).ok().and_then(|value| {
                let value = value.trim().to_owned();
                if value.is_empty() { None } else { Some(value) }
            })
        };

        if let Some(value) = env("PACS_SIMRS_URL") {
            config.simrs_url = value.trim_end_matches('/').to_owned();
        }
        if let Some(value) = env("PACS_SIMRS_USER") {
            config.simrs_user = value;
        }
        if let Some(value) = env("PACS_SIMRS_PASS") {
            config.simrs_password = value;
        }
        if let Some(value) = env("PACS_DCMROUTER_AET") {
            config.dcmrouter_aet = value.to_uppercase();
        }
        if let Some(value) = env("PACS_SATUSEHAT_CLIENT_ID") {
            config.client_id = value;
        }
        if let Some(value) = env("PACS_SATUSEHAT_CLIENT_SECRET") {
            config.client_secret = value;
        }
        if let Some(value) = env("PACS_SATUSEHAT_ORG_ID") {
            config.org_id = value;
        }
        if let Some(value) = env("PACS_SATUSEHAT_DAYS").and_then(|value| value.parse::<u32>().ok()) {
            config.days = value.clamp(1, 30);
        }
        if let Some(value) = env("PACS_SATUSEHAT_ENABLED") {
            config.enabled = is_truthy(&Value::String(value));
        }

        config
    }

    pub fn configured(&self) -> bool {
        !self.simrs_url.trim().is_empty()
            && !self.simrs_user.trim().is_empty()
            && !self.simrs_password.is_empty()
    }
}

/// Satu baris registrasi SIMRS (`registrasi_v2/listener_dt_mas_reg`).
#[derive(Debug, Clone, Default)]
pub struct SimrsRegistrationRow {
    pub nama: String,
    pub unit: String,
    pub dokter: String,
    pub rm: String,
    pub regno: String,
    pub tanggal_reg: String,
    pub kamar: String,
    pub id_pasien: String,
}

impl SimrsRegistrationRow {
    fn from_value(row: &Value) -> Option<Self> {
        let cells = row.as_array()?;
        let cell = |index: usize| -> String {
            cells
                .get(index)
                .map(value_text)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let regno = cell(5);
        if regno.is_empty() {
            return None;
        }
        Some(Self {
            nama: cell(1),
            unit: cell(2),
            dokter: cell(3),
            rm: cell(4),
            regno,
            tanggal_reg: cell(6),
            kamar: cell(15),
            id_pasien: cell(17),
        })
    }
}

/// Data identitas pasien SIMRS yang dipakai untuk membuat/menemukan Patient IHS SATUSEHAT.
#[derive(Debug, Clone, Default)]
pub struct SimrsPatientInfo {
    pub patient_id: String,
    pub rm: String,
    pub nama: String,
    pub nik: String,
    pub kk: String,
    pub jenis_kelamin: String,
    pub tgl_lahir: String,
    pub tempat_lahir: String,
    pub alamat: String,
    pub rt: String,
    pub rw: String,
    pub provinsi_nama: String,
    pub kabupaten_nama: String,
    pub kecamatan_nama: String,
    pub kelurahan_nama: String,
    pub provinsi: String,
    pub kabupaten: String,
    pub kecamatan: String,
    pub kelurahan: String,
    pub kodepos: String,
    pub telepon: String,
    pub anak_ke: String,
    pub nama_ibu: String,
    pub is_newborn: bool,
}

#[derive(Debug, Clone, Default)]
struct SimrsPatientCandidate {
    id_pasien: String,
    rm: String,
    nama: String,
    jenis_kelamin: String,
    tgl_lahir: String,
}

/// Data pasien + registrasi SIMRS yang dipakai untuk membuat Encounter SATUSEHAT.
#[derive(Debug, Clone, Default)]
pub struct SimrsEncounterSource {
    pub patient_id: String,
    pub nik: String,
    pub registrations: Vec<SimrsRegistrationRow>,
    pub patient: SimrsPatientInfo,
    pub mother: Option<SimrsPatientInfo>,
    pub is_newborn: bool,
}

/// Satu baris data monitoring SatuSehat di SIMRS.
#[derive(Debug, Clone, Default)]
pub struct SimrsRow {
    pub rm: String,
    pub regno: String,
    pub nama: String,
    pub tanggal_reg: String,
    pub dpjp: String,
    pub patient_ihs: String,
    pub id_encounter: String,
    pub class: String,
    pub status: String,
}

impl SimrsRow {
    fn from_value(row: &Value) -> Option<Self> {
        let cells = row.as_array()?;
        let cell = |index: usize| -> String {
            cells
                .get(index)
                .map(value_text)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };

        let id_encounter = cell(10);
        if id_encounter.is_empty() || id_encounter.eq_ignore_ascii_case("null") {
            // Hanya baris yang sudah punya ID Encounter (status "Terkirim") yang dipakai.
            return None;
        }

        Some(Self {
            rm: cell(1),
            regno: cell(2),
            nama: cell(3),
            tanggal_reg: cell(4),
            dpjp: cell(5),
            patient_ihs: cell(8),
            id_encounter,
            class: cell(12),
            status: cell(13),
        })
    }
}

/// Satu baris obat dari E-Resume SIMRS (`e_rekammedik/loadlistobat_resume`).
#[derive(Debug, Clone, Default)]
pub struct SimrsDrugRow {
    pub jenis: String,
    pub nama: String,
    pub jumlah: String,
    pub dosis: String,
    pub frekuensi: String,
    pub cara_pemberian: String,
}

/// Satu baris Register Pasien TB (SITB) dari halaman SIMRS `rm_report/register_pasientb`.
#[derive(Debug, Clone, Default)]
pub struct SimrsTbRow {
    pub tanggal_reg: String,
    pub rm: String,
    pub nama: String,
    pub nik: String,
    pub jenis_kelamin: String,
    pub tanggal_lahir: String,
    pub alamat: String,
    pub icd: String,
    pub diagnosa: String,
    pub no_sitb: String,
    pub jenis_layanan: String,
    pub anti_hiv: String,
}

impl SimrsTbRow {
    fn from_value(row: &Value) -> Option<Self> {
        let cells = row.as_array()?;
        let cell = |index: usize| -> String {
            cells
                .get(index)
                .map(value_text)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let no_sitb = cell(11);
        if no_sitb.is_empty()
            || no_sitb.eq_ignore_ascii_case("null")
            || no_sitb.eq_ignore_ascii_case("none")
        {
            return None;
        }
        let rm = cell(2);
        let tanggal_reg = cell(1);
        if rm.is_empty() || tanggal_reg.is_empty() {
            return None;
        }
        let icd = pick_tb_icd(&cell(9));
        if icd.is_empty() {
            return None;
        }
        let raw_layanan = cell(12).to_uppercase();
        Some(Self {
            tanggal_reg,
            rm,
            nama: cell(3),
            nik: cell(4),
            jenis_kelamin: cell(5).to_uppercase(),
            tanggal_lahir: cell(6),
            alamat: cell(8),
            icd,
            diagnosa: cell(10),
            no_sitb,
            jenis_layanan: if raw_layanan.contains("RANAP") {
                "RANAP".to_owned()
            } else {
                "RAJAL".to_owned()
            },
            anti_hiv: cell(18),
        })
    }
}

fn pick_tb_icd(value: &str) -> String {
    value
        .split(',')
        .map(str::trim)
        .find(|code| {
            let upper = code.to_uppercase();
            let b = upper.as_bytes();
            b.len() >= 3 && b[0] == b'A' && b[1] == b'1' && (b'5'..=b'9').contains(&b[2])
        })
        .unwrap_or_default()
        .to_uppercase()
}

/// Satu baris Register Pasien HIV SIMRS (`rm_report/listener_dt_register_pasienhiv/`).
#[derive(Debug, Clone, Default)]
pub struct SimrsHivRow {
    pub tanggal_reg: String,
    pub rm: String,
    pub nama: String,
    pub nik: String,
    pub jenis_kelamin: String,
    pub tanggal_lahir: String,
    pub umur: String,
    pub alamat: String,
    pub icd: String,
    pub diagnosa: String,
    pub noreg_siha: String,
    pub jenis_layanan: String,
    pub tanggal_input: String,
    pub id_reguniq: String,
    pub id_pasien: String,
    pub id_pasienhiv: String,
}

impl SimrsHivRow {
    fn from_value(row: &Value) -> Option<Self> {
        let cells = row.as_array()?;
        let cell = |index: usize| -> String {
            cells
                .get(index)
                .map(value_text)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let rm = cell(2);
        let tanggal_reg = cell(1);
        if rm.is_empty() || tanggal_reg.is_empty() || tanggal_reg.eq_ignore_ascii_case("null") {
            return None;
        }
        let raw_layanan = cell(12).to_uppercase();
        Some(Self {
            tanggal_reg,
            rm,
            nama: cell(3),
            nik: cell(4),
            jenis_kelamin: cell(5).to_uppercase(),
            tanggal_lahir: cell(6),
            umur: cell(7),
            alamat: cell(8),
            icd: cell(9),
            diagnosa: cell(10),
            noreg_siha: cell(11),
            jenis_layanan: if raw_layanan.contains("RANAP") {
                "RANAP".to_owned()
            } else {
                "RAJAL".to_owned()
            },
            tanggal_input: cell(13),
            id_reguniq: cell(15),
            id_pasien: cell(16),
            id_pasienhiv: cell(17),
        })
    }
}

/// Satu baris order diet aktif dari halaman SIMRS `gizi/transaksi_gizi`.
#[derive(Debug, Clone, Default)]
pub struct SimrsGiziRow {
    pub nama: String,
    pub umur: String,
    pub ranap: String,
    pub ruangan: String,
    pub diet_raw: String,
    pub rm: String,
    pub regno: String,
    pub tanggal_reg: String,
    pub jam_reg: String,
    pub dpjp: String,
    pub penjamin: String,
    pub id_reguniq: String,
    pub id_gizmaspasien: String,
    pub id_tradiet: String,
    pub ket: String,
}

impl SimrsGiziRow {
    fn from_value(row: &Value) -> Option<Self> {
        let cells = row.as_array()?;
        let cell = |index: usize| -> String {
            cells
                .get(index)
                .map(value_text)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let rm = cell(6);
        let regno = cell(7);
        if rm.is_empty() || regno.is_empty() {
            return None;
        }
        Some(Self {
            nama: cell(1),
            umur: cell(2),
            ranap: cell(3),
            ruangan: cell(4),
            diet_raw: cell(5),
            rm,
            regno,
            tanggal_reg: cell(8),
            jam_reg: cell(9),
            dpjp: cell(10),
            penjamin: cell(11),
            id_reguniq: cell(13),
            id_gizmaspasien: cell(14),
            id_tradiet: cell(15),
            ket: cell(16),
        })
    }
}

/// Satu baris transaksi radiologi SIMRS (registrasi + nota + tindakan).
#[derive(Debug, Clone, Default)]
pub struct SimrsRadiologiRow {
    pub nama: String,
    pub rm: String,
    pub regno: String,
    pub tanggal_reg: String,
    pub dokter_pengirim: String,
    pub id_pendaftaran: String,
    pub id_pasien: String,
    pub nota: String,
    pub tanggal_periksa: String,
    pub tindakan: String,
    pub radiografer: String,
    pub id_tindakan: String,
    pub id_mastersuin: String,
    pub selesai: String,
}

/// Kandidat study Orthanc yang cocok dengan encounter SIMRS yang sudah terkirim.
#[derive(Debug, Clone, Default)]
pub struct Candidate {
    pub encounter_id: String,
    pub regno: String,
    pub rm: String,
    pub patient_name: String,
    pub patient_ihs: String,
    pub tanggal_reg: String,
    pub dpjp: String,
    pub class: String,
    pub encounter_status: String,
    pub study_id: String,
    pub study_instance_uid: String,
    pub accession_number: String,
    pub study_date: String,
    pub study_description: String,
    pub sent: bool,
    pub skip_reason: String,
}

impl Candidate {
    pub fn state(&self) -> &'static str {
        if self.sent {
            "sent"
        } else if !self.skip_reason.is_empty() {
            "skipped"
        } else {
            "ready"
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "study_id": self.study_id,
            "study_instance_uid": self.study_instance_uid,
            "accession_number": self.accession_number,
            "study_date": self.study_date,
            "study_description": self.study_description,
            "rm": self.rm,
            "patient_id": self.rm,
            "patient_name": self.patient_name,
            "patient_ihs": self.patient_ihs,
            "regno": self.regno,
            "encounter_id": self.encounter_id,
            "tanggal_reg": self.tanggal_reg,
            "dpjp": self.dpjp,
            "class": self.class,
            "encounter_status": self.encounter_status,
            "state": self.state(),
            "sent": self.sent,
            "skip_reason": self.skip_reason,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct CandidateReport {
    pub days: u32,
    pub from: String,
    pub to: String,
    pub dcmrouter: String,
    pub encounters: usize,
    pub matched: usize,
    pub ready: usize,
    pub already_sent: usize,
    pub skipped_no_accession: usize,
    pub items: Vec<Candidate>,
}

impl CandidateReport {
    pub fn summary(&self) -> Value {
        json!({
            "encounters": self.encounters,
            "matched": self.matched,
            "ready": self.ready,
            "already_sent": self.already_sent,
            "skipped_no_accession": self.skipped_no_accession,
        })
    }

    pub fn to_value(&self) -> Value {
        json!({
            "dcmrouter": self.dcmrouter,
            "window": {
                "days": self.days,
                "from": self.from,
                "to": self.to,
            },
            "summary": self.summary(),
            "items": self.items.iter().map(Candidate::to_value).collect::<Vec<_>>(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct SendOptions {
    pub days: Option<u32>,
    pub dry_run: bool,
    pub limit: usize,
    pub timeout: u64,
    pub study_ids: Vec<String>,
}

impl Default for SendOptions {
    fn default() -> Self {
        Self {
            days: None,
            dry_run: false,
            limit: 0,
            timeout: 120,
            study_ids: Vec::new(),
        }
    }
}

/// Service kirim study Orthanc ke DICOM Router Kemenkes berdasarkan data terkirim SIMRS.
#[derive(Debug, Clone)]
pub struct SatusehatService {
    config: SatusehatConfig,
    orthanc: OrthancClient,
}

impl SatusehatService {
    pub fn new(config: SatusehatConfig, orthanc: OrthancClient) -> Self {
        Self { config, orthanc }
    }

    pub fn config(&self) -> &SatusehatConfig {
        &self.config
    }

    pub async fn candidates(&self, days: Option<u32>) -> Result<CandidateReport, BridgeError> {
        if !self.config.configured() {
            return Err(BridgeError::new(
                400,
                "SIMRS_NOT_CONFIGURED",
                "URL, username, dan password SIMRS SatuSehat belum diisi di Pengaturan.",
            ));
        }

        let days = days.unwrap_or(self.config.days).clamp(1, 30);
        let (from, to) = date_window(days);
        let mut simrs = SimrsClient::new(&self.config);
        simrs.login(&self.config.simrs_user, &self.config.simrs_password).await?;

        let mut rows = Vec::new();
        for jenis in ["Y", "N"] {
            rows.extend(simrs.fetch_monitoring(jenis, &from, &to).await?);
        }

        // Satu encounter bisa muncul lebih dari sekali (data ganda antar halaman).
        let mut seen_encounters = HashSet::new();
        rows.retain(|row| seen_encounters.insert((row.id_encounter.clone(), row.rm.clone())));
        let encounter_count = rows.len();

        let sent_state = read_sent_state();
        let mut studies_by_date: HashMap<String, Vec<Value>> = HashMap::new();
        let mut seen_studies = HashSet::new();
        let mut items = Vec::new();

        for row in &rows {
            let Some(ymd) = simrs_date_to_ymd(&row.tanggal_reg) else {
                continue;
            };

            if !studies_by_date.contains_key(&ymd) {
                let studies = self
                    .orthanc
                    .find(&query_one("StudyDate", &ymd), "Study", 0, true, &[])
                    .await
                    .map_err(BridgeError::from)?;
                studies_by_date.insert(ymd.clone(), studies);
            }

            let Some(studies) = studies_by_date.get(&ymd) else {
                continue;
            };

            for study in studies {
                let study_id = text(study.get("ID"));
                if study_id.is_empty() {
                    continue;
                }

                let patient_id = text_of_map(study.get("PatientMainDicomTags"), "PatientID");
                if !patient_id.eq_ignore_ascii_case(row.rm.trim()) {
                    continue;
                }
                if !seen_studies.insert(study_id.clone()) {
                    continue;
                }

                let main = study.get("MainDicomTags");
                let mut accession = text_of_map(main, "AccessionNumber");
                if accession.eq_ignore_ascii_case("(null)") {
                    accession.clear();
                }
                let mut study_date = text_of_map(main, "StudyDate");
                if study_date.is_empty() {
                    study_date = ymd.clone();
                }

                let sent = sent_state.contains_key(&study_id);
                let skip_reason = if sent {
                    "sudah_dikirim".to_owned()
                } else if accession.is_empty() {
                    "tanpa_accession".to_owned()
                } else {
                    String::new()
                };

                items.push(Candidate {
                    encounter_id: row.id_encounter.clone(),
                    regno: row.regno.clone(),
                    rm: row.rm.clone(),
                    patient_name: row.nama.clone(),
                    patient_ihs: row.patient_ihs.clone(),
                    tanggal_reg: row.tanggal_reg.clone(),
                    dpjp: row.dpjp.clone(),
                    class: row.class.clone(),
                    encounter_status: row.status.clone(),
                    study_id,
                    study_instance_uid: text_of_map(main, "StudyInstanceUID"),
                    accession_number: accession,
                    study_date,
                    study_description: text_of_map(main, "StudyDescription"),
                    sent,
                    skip_reason,
                });
            }
        }

        items.sort_by(|a, b| {
            (a.study_date.as_str(), a.rm.as_str(), a.accession_number.as_str()).cmp(&(
                b.study_date.as_str(),
                b.rm.as_str(),
                b.accession_number.as_str(),
            ))
        });

        let matched = items.len();
        let already_sent = items.iter().filter(|item| item.sent).count();
        let skipped_no_accession = items
            .iter()
            .filter(|item| !item.sent && !item.skip_reason.is_empty())
            .count();
        let ready = items
            .iter()
            .filter(|item| !item.sent && item.skip_reason.is_empty())
            .count();

        Ok(CandidateReport {
            days,
            from,
            to,
            dcmrouter: self.config.dcmrouter_aet.clone(),
            encounters: encounter_count,
            matched,
            ready,
            already_sent,
            skipped_no_accession,
            items,
        })
    }

    pub async fn send(&self, options: SendOptions) -> Result<Value, BridgeError> {
        let lock_path = paths::data_dir().join("satusehat-send.lock");
        let Some(_lock) = FileLock::try_acquire(&lock_path) else {
            return Err(BridgeError::new(
                409,
                "SATUSEHAT_BUSY",
                "Pengiriman ke DICOM Router lain sedang berjalan.",
            ));
        };

        let report = self.candidates(options.days).await?;
        let selected: HashSet<String> = options
            .study_ids
            .iter()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .collect();
        let timeout = options.timeout.max(10);
        let mut state = read_sent_state();
        let mut state_changed = false;
        let mut results: Vec<Value> = Vec::new();
        let mut sent = 0usize;
        let mut failed = 0usize;
        let mut skipped = 0usize;
        let mut deferred = 0usize;
        let mut attempted = 0usize;
        let satusehat_api = SatusehatApi::from_config(&self.config);
        let mut token: Option<String> = None;

        for item in &report.items {
            if !selected.is_empty() && !selected.contains(&item.study_id) {
                continue;
            }

            if item.sent {
                skipped += 1;
                results.push(result_row(item, "skipped", "sudah_dikirim", ""));
                continue;
            }
            if !item.skip_reason.is_empty() {
                skipped += 1;
                results.push(result_row(
                    item,
                    "skipped",
                    &item.skip_reason,
                    "Study tanpa AccessionNumber tidak bisa dipetakan ke ServiceRequest SatuSehat.",
                ));
                continue;
            }
            if options.limit > 0 && attempted >= options.limit {
                deferred += 1;
                results.push(result_row(
                    item,
                    "deferred",
                    "batas_limit",
                    "Ditunda ke pengiriman berikutnya.",
                ));
                continue;
            }
            attempted += 1;

            // DICOM Router menghapus file dan gagal permanen bila ServiceRequest untuk
            // AccessionNumber belum ada di SatuSehat; cek dulu supaya tidak menandai "sent".
            if let Some(api) = &satusehat_api {
                let current_token = match token.clone() {
                    Some(value) => value,
                    None => match api.token().await {
                        Ok(value) => {
                            token = Some(value.clone());
                            value
                        }
                        Err(error) => {
                            failed += 1;
                            results.push(result_row(
                                item,
                                "failed",
                                "servicerequest_check",
                                &error.message,
                            ));
                            continue;
                        }
                    },
                };
                match api
                    .service_request_exists(&current_token, &item.accession_number)
                    .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        skipped += 1;
                        results.push(result_row(
                            item,
                            "skipped",
                            "tanpa_servicerequest",
                            "ServiceRequest belum ada di SatuSehat (SIMRS belum mengirim order radiologi).",
                        ));
                        continue;
                    }
                    Err(error) => {
                        failed += 1;
                        results.push(result_row(
                            item,
                            "failed",
                            "servicerequest_check",
                            &error.message,
                        ));
                        continue;
                    }
                }
            }

            if options.dry_run {
                results.push(result_row(item, "dry-run", "", ""));
                continue;
            }

            match self.store_study_retry(&item.study_id, timeout).await {
                Ok(()) => {
                    mark_sent(&mut state, item);
                    state_changed = true;
                    sent += 1;
                    results.push(result_row(item, "sent", "", ""));
                }
                Err(error) => {
                    failed += 1;
                    results.push(result_row(item, "failed", "", &error.message));
                }
            }
        }

        if state_changed {
            save_sent_state(&state)?;
        }

        Ok(json!({
            "dry_run": options.dry_run,
            "dcmrouter": report.dcmrouter,
            "window": {
                "days": report.days,
                "from": report.from,
                "to": report.to,
            },
            "summary": {
                "encounters": report.encounters,
                "matched": report.matched,
                "ready": report.ready,
                "already_sent": report.already_sent,
                "skipped_no_accession": report.skipped_no_accession,
                "sent": sent,
                "failed": failed,
                "skipped": skipped,
                "deferred": deferred,
            },
            "results": results,
        }))
    }

    /// DICOM Router kadang menolak asosiasi saat masih memproses study sebelumnya
    /// (`Error in the network protocol`); ulangi beberapa kali dengan jeda singkat.
    async fn store_study_retry(
        &self,
        study_id: &str,
        timeout: u64,
    ) -> Result<(), BridgeError> {
        let mut last_error = None;
        for attempt in 1..=3u64 {
            match self
                .store_study(&self.config.dcmrouter_aet, study_id, timeout)
                .await
            {
                Ok(()) => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    return Ok(());
                }
                Err(error) => {
                    let retryable = is_transient_store_error(&error);
                    last_error = Some(error);
                    if !retryable || attempt == 3 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(attempt * 2)).await;
                }
            }
        }

        Err(last_error.unwrap_or_else(|| {
            BridgeError::new(502, "ORTHANC_STORE_FAILED", "C-STORE ke DICOM Router gagal.")
        }))
    }

    async fn store_study(
        &self,
        aet: &str,
        study_id: &str,
        timeout: u64,
    ) -> Result<(), BridgeError> {
        let job_id = self
            .orthanc
            .modality_store(aet, vec![Value::String(study_id.to_owned())], timeout)
            .await
            .map_err(|error| {
                if error.status == 404 {
                    BridgeError::new(
                        502,
                        "DCMROUTER_NOT_REGISTERED",
                        format!("Modality {aet} belum terdaftar di Orthanc."),
                    )
                } else {
                    BridgeError::new(
                        502,
                        "ORTHANC_STORE_FAILED",
                        format!("Gagal mengirim study ke {aet}: {}", error.message),
                    )
                }
            })?;

        if job_id.is_empty() {
            return Err(BridgeError::new(
                502,
                "ORTHANC_STORE_FAILED",
                "Orthanc tidak mengembalikan ID job C-STORE.",
            ));
        }

        let job = self
            .orthanc
            .wait_job(&job_id, timeout)
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "ORTHANC_STORE_FAILED",
                    format!("Job C-STORE ke {aet} gagal: {}", error.message),
                )
            })?;

        let state = job.get("State").and_then(Value::as_str).unwrap_or("");
        let error_code = job.get("ErrorCode").and_then(Value::as_i64).unwrap_or(-1);
        let failed_instances = job_failed_instances(&job);
        if state == "Success" && error_code == 0 && failed_instances == 0 {
            return Ok(());
        }

        let description = job
            .get("ErrorDescription")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        Err(BridgeError::new(
            502,
            "ORTHANC_STORE_FAILED",
            if !description.is_empty() {
                format!("C-STORE ke {aet} gagal: {description}")
            } else if failed_instances > 0 {
                format!("C-STORE ke {aet}: {failed_instances} instance gagal dikirim.")
            } else {
                format!(
                    "C-STORE ke {aet} gagal (state={state}, error={error_code})."
                )
            },
        ))
    }
}

/// Ambil baris monitoring SATUSEHAT SIMRS untuk satu/rentang tanggal (dd/mm/yyyy).
pub async fn simrs_monitoring_rows(
    config: &SatusehatConfig,
    jenis: &str,
    from: &str,
    to: &str,
) -> Result<Vec<SimrsRow>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let mut client = SimrsClient::new(config);
    client.login(&config.simrs_user, &config.simrs_password).await?;
    client.fetch_monitoring(jenis, from, to).await
}

/// Ambil baris Register Pasien TB (SITB) dari halaman SIMRS untuk rentang tanggal (dd/mm/yyyy).
pub(crate) async fn simrs_tb_registrations(
    config: &SatusehatConfig,
    from: &str,
    to: &str,
) -> Result<Vec<SimrsTbRow>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = match client.login(&config.simrs_user, &config.simrs_password).await {
            Ok(()) => client.fetch_tb_register(from, to).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(rows) => return Ok(rows),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(700));
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(502, "SIMRS_CONNECTION", "Gagal mengambil data Register TB SIMRS.")
    }))
}

/// Ambil baris Register Pasien HIV dari halaman SIMRS untuk rentang tanggal (dd/mm/yyyy).
pub(crate) async fn simrs_hiv_registrations(
    config: &SatusehatConfig,
    from: &str,
    to: &str,
) -> Result<Vec<SimrsHivRow>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = match client.login(&config.simrs_user, &config.simrs_password).await {
            Ok(()) => client.fetch_hiv_register(from, to).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(rows) => return Ok(rows),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(502, "SIMRS_CONNECTION", "Gagal mengambil data Register HIV SIMRS.")
    }))
}

/// Ambil order diet aktif rawat inap dari halaman SIMRS `gizi/transaksi_gizi`.
pub(crate) async fn simrs_gizi_orders(
    config: &SatusehatConfig,
) -> Result<Vec<SimrsGiziRow>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = match client.login(&config.simrs_user, &config.simrs_password).await {
            Ok(()) => client.fetch_gizi_orders().await,
            Err(error) => Err(error),
        };
        match result {
            Ok(rows) => return Ok(rows),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(502, "SIMRS_CONNECTION", "Gagal mengambil data Instruksi Gizi SIMRS.")
    }))
}

/// Ambil transaksi radiologi SIMRS (halaman `radiologi2/transaksi_radiologi`) untuk
/// pasangan (RM, tanggal) yang dibutuhkan saja.
pub(crate) async fn simrs_radiologi_transactions(
    config: &SatusehatConfig,
    from: &str,
    to: &str,
    targets: &[(String, String)],
) -> Result<Vec<SimrsRadiologiRow>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = match client.login(&config.simrs_user, &config.simrs_password).await {
            Ok(()) => client.fetch_radiologi_transactions(from, to, targets).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(rows) => return Ok(rows),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(
            502,
            "SIMRS_CONNECTION",
            "Gagal mengambil data radiologi SIMRS.",
        )
    }))
}

/// Ambil daftar E-Resume Rawat Inap (halaman SIMRS `e_rekammedik/tra_e_rekammedik`) untuk rentang
/// tanggal registrasi `dd/mm/yyyy`.
pub(crate) async fn simrs_eresume_rows(
    config: &SatusehatConfig,
    from: &str,
    to: &str,
) -> Result<Vec<Value>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = match client.login(&config.simrs_user, &config.simrs_password).await {
            Ok(()) => client.fetch_resume_rows(from, to).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(rows) => return Ok(rows),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(502, "SIMRS_CONNECTION", "Gagal mengambil daftar E-Resume SIMRS.")
    }))
}

/// Ambil HTML detail (modal) satu E-Resume dari SIMRS.
pub(crate) async fn simrs_eresume_detail_html(
    config: &SatusehatConfig,
    resume_id: &str,
) -> Result<String, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = match client.login(&config.simrs_user, &config.simrs_password).await {
            Ok(()) => client.fetch_resume_detail(resume_id).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(html) => return Ok(html),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(502, "SIMRS_CONNECTION", "Gagal mengambil detail E-Resume SIMRS.")
    }))
}

/// Ambil PDF Kajian Awal Rawat Inap milik `regno` pada rentang tanggal registrasi SIMRS.
pub(crate) async fn simrs_kajian_awal_pdf(
    config: &SatusehatConfig,
    regno: &str,
    from: &str,
    to: &str,
) -> Result<Option<Vec<u8>>, BridgeError> {
    if !config.configured() || regno.trim().is_empty() {
        return Ok(None);
    }
    let mut client = SimrsClient::new(config);
    client.login(&config.simrs_user, &config.simrs_password).await?;
    let Some(id) = client.fetch_kajian_awal_id(from, to, regno).await? else {
        return Ok(None);
    };
    let pdf = client.fetch_kajian_awal_pdf(&id).await?;
    Ok(Some(pdf))
}

/// Ambil daftar obat E-Resume (terapi, obat pulang, rekonsiliasi) untuk satu resume SIMRS.
pub(crate) async fn simrs_eresume_drugs(
    config: &SatusehatConfig,
    resume_id: &str,
) -> Result<Vec<SimrsDrugRow>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = async {
            client.login(&config.simrs_user, &config.simrs_password).await?;
            let html = client.fetch_resume_detail(resume_id).await?;
            let Some(reguniq) = extract_reguniq(&html) else {
                return Ok(Vec::new());
            };
            let mut rows = Vec::new();
            for (jenis, label) in [(1u32, "terapi"), (2, "pulang"), (3, "rekon")] {
                let body = client.fetch_resume_drugs(&reguniq, jenis).await?;
                rows.extend(parse_drug_rows(&body, label));
            }
            Ok::<Vec<SimrsDrugRow>, BridgeError>(rows)
        }
        .await;
        match result {
            Ok(rows) => return Ok(rows),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(
            502,
            "SIMRS_CONNECTION",
            "Gagal mengambil daftar obat E-Resume SIMRS.",
        )
    }))
}

fn extract_reguniq(html: &str) -> Option<String> {
    let marker = "loadlistobat_resume('";
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        Some(digits)
    }
}

fn parse_drug_rows(html: &str, jenis: &str) -> Vec<SimrsDrugRow> {
    let mut rows = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("<tr") {
        let after = &rest[pos..];
        let Some(end) = after.find("</tr>") else {
            break;
        };
        let chunk = &after[..end];
        rest = &after[end + 5..];
        let Some(td_start) = chunk.find("<td") else {
            continue;
        };
        let td = &chunk[td_start..];
        let Some(td_open_end) = td.find('>') else {
            continue;
        };
        let td_content = &td[td_open_end + 1..];
        let Some(td_close) = td_content.find("</td>") else {
            continue;
        };
        let nama = html_text(&td_content[..td_close]);
        if nama.is_empty() {
            continue;
        }
        rows.push(SimrsDrugRow {
            jenis: jenis.to_owned(),
            nama,
            jumlah: input_value(chunk, "jumlah_obat"),
            dosis: input_value(chunk, "dosis_obat"),
            frekuensi: input_value(chunk, "frekuensi_obat"),
            cara_pemberian: input_value(chunk, "carapemberian_obat"),
        });
    }
    rows
}

fn input_value(chunk: &str, prefix: &str) -> String {
    let mut rest = chunk;
    while let Some(pos) = rest.find("id='") {
        let after = &rest[pos + 4..];
        let Some(end) = after.find('\'') else {
            break;
        };
        let id = &after[..end];
        let after_id = &after[end + 1..];
        if id.starts_with(prefix) {
            if let Some(value_pos) = after_id.find("value='") {
                let value_rest = &after_id[value_pos + 7..];
                if let Some(value_end) = value_rest.find('\'') {
                    return html_text(&value_rest[..value_end]);
                }
            }
        }
        rest = after_id;
    }
    String::new()
}

fn html_text(value: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in value.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Satu baris riwayat resep/obat pasien dari RM Digital SIMRS (`rm_digital/transaksi_rm_digital`).
#[derive(Debug, Clone, Default)]
pub struct SimrsRmDrugRow {
    pub tanggal: String,
    pub nota: String,
    pub obat: String,
    pub dosis: String,
    pub qty: String,
    pub farmasi: String,
    pub dokter: String,
}

/// Ambil riwayat obat pasien dari RM Digital SIMRS berdasarkan RM + Regno kunjungan.
pub(crate) async fn simrs_rm_digital_drugs(
    config: &SatusehatConfig,
    rm: &str,
    regno: &str,
) -> Result<Vec<SimrsRmDrugRow>, BridgeError> {
    if !config.configured() || rm.trim().is_empty() || regno.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = async {
            client.login(&config.simrs_user, &config.simrs_password).await?;
            let Some(id_pasien) = client.rm_digital_patient_id(rm).await? else {
                return Ok(Vec::new());
            };
            client.rm_digital_drug_rows(regno, &id_pasien).await
        }
        .await;
        match result {
            Ok(rows) => return Ok(rows),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(
            500,
            "SIMRS_RM_DIGITAL_ERROR",
            "Gagal mengambil riwayat obat RM Digital SIMRS.",
        )
    }))
}

fn doctor_name_key(value: &str) -> String {
    let cleaned: String = value
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { ' ' })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doctor_name_score(target: &str, candidate: &str) -> i32 {
    if target.is_empty() || candidate.is_empty() {
        return 0;
    }
    if target == candidate {
        return 1000;
    }
    if candidate.contains(target) || target.contains(candidate) {
        let shorter = target.len().min(candidate.len()) as i32;
        let longer = target.len().max(candidate.len()) as i32;
        return 500 + shorter * 2 - (longer - shorter);
    }
    let target_tokens: Vec<&str> = target.split_whitespace().collect();
    let candidate_tokens: Vec<&str> = candidate.split_whitespace().collect();
    if target_tokens.is_empty() || candidate_tokens.is_empty() {
        return 0;
    }
    let hits = target_tokens
        .iter()
        .filter(|token| candidate_tokens.contains(token))
        .count() as i32;
    if hits == 0 {
        return 0;
    }
    let missing = (target_tokens.len() + candidate_tokens.len()) as i32 - hits * 2;
    hits * 20 - missing.max(0) * 5
}

fn find_nik_value(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.len() == 16 && trimmed.chars().all(|ch| ch.is_ascii_digit()) {
                Some(trimmed.to_owned())
            } else {
                None
            }
        }
        Value::Number(number) => {
            let text = number.to_string();
            if text.len() == 16 && text.chars().all(|ch| ch.is_ascii_digit()) {
                Some(text)
            } else {
                None
            }
        }
        Value::Array(items) => items.iter().find_map(find_nik_value),
        Value::Object(map) => map.values().find_map(find_nik_value),
        _ => None,
    }
}

fn extract_form_value(body: &str, key: &str) -> Option<String> {
    let needle = format!("#{key}");
    let mut offset = 0usize;
    while let Some(pos) = body[offset..].find(&needle) {
        let index = offset + pos;
        let tail = &body[index + needle.len()..];
        if let Some(val_pos) = tail.find(".val(")
            && val_pos <= 80
        {
            let after = tail[val_pos + 5..].trim_start();
            let quote = after.chars().next()?;
            if quote == '\'' || quote == '"' {
                let rest = &after[quote.len_utf8()..];
                if let Some(end) = rest.find(quote) {
                    let value = rest[..end].trim();
                    if value.len() == 16 && value.chars().all(|ch| ch.is_ascii_digit()) {
                        return Some(value.to_owned());
                    }
                }
            }
        }
        offset = index + needle.len();
    }
    None
}

fn parse_simrs_patient_form(patient_id: &str, body: &str) -> SimrsPatientInfo {
    let field = |keys: &[&str]| -> String {
        keys.iter()
            .map(|key| extract_field_value(body, key))
            .find(|value| !value.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let select_or_field = |keys: &[&str]| -> String {
        keys.iter()
            .filter_map(|key| {
                if let Some((id, _text)) = extract_select2_data(body, key) {
                    if !id.trim().is_empty() {
                        return Some(id);
                    }
                }
                let (value, text) = extract_select_option(body, key);
                if !value.trim().is_empty() {
                    Some(value)
                } else if !text.trim().is_empty() {
                    Some(text)
                } else {
                    None
                }
            })
            .find(|value| !value.trim().is_empty())
            .or_else(|| {
                keys.iter()
                    .map(|key| extract_field_value(body, key))
                    .find(|value| !value.trim().is_empty())
            })
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let region = |keys: &[&str]| -> (String, String) {
        for key in keys {
            if let Some((_id, text)) = extract_select2_data(body, key) {
                if !text.trim().is_empty() {
                    // `id` select2 adalah ID internal SIMRS; kode Kemendagri di-resolve dari nama.
                    return (String::new(), text.trim().to_owned());
                }
            }
            let (value, text) = extract_select_option(body, key);
            if !value.trim().is_empty() || !text.trim().is_empty() {
                let value = value.trim().to_owned();
                let text = text.trim().to_owned();
                let name = if !text.is_empty() {
                    text
                } else if !value.chars().all(|ch| ch.is_ascii_digit()) {
                    value.clone()
                } else {
                    String::new()
                };
                return (value, name);
            }
        }
        let raw = keys
            .iter()
            .map(|key| extract_field_value(body, key))
            .find(|value| !value.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .to_owned();
        let name = if !raw.is_empty() && !raw.chars().all(|ch| ch.is_ascii_digit()) {
            raw.clone()
        } else {
            String::new()
        };
        (raw, name)
    };

    let nama = field(&["nama", "namapasien"]);
    let ktp = extract_form_value(body, "ktp")
        .or_else(|| {
            let raw = field(&["ktp"]);
            (!raw.is_empty()).then_some(raw)
        })
        .unwrap_or_default();
    let kk = extract_form_value(body, "nikk")
        .or_else(|| {
            let raw = field(&["nikk", "no_kk", "nokk"]);
            (!raw.is_empty()).then_some(raw)
        })
        .unwrap_or_default();
    let jenkel = select_or_field(&["jenkel", "jenis_kelamin", "jk"]);
    let tgl_lahir = field(&["tgllahir", "tgl_lahir", "tanggal_lahir"]);
    let tempat_lahir = field(&["tmplahir", "tempat_lahir"]);
    let alamat = field(&["alamat"]);
    let rt = field(&["rt"]);
    let rw = field(&["rw"]);
    let telepon = field(&["telpon", "telepon", "no_telp"]);
    let anak_ke = field(&["anakke", "anak_ke"]);
    let (prov_raw, prov_name) = region(&["id_provinsi", "provinsi"]);
    let (kab_raw, kab_name) = region(&["id_kabkota", "id_kabupaten", "kabkota", "kabupaten"]);
    let (kec_raw, kec_name) = region(&["id_kecamatan", "kecamatan"]);
    let (desa_raw, desa_name) = region(&["id_kelurahan", "id_desa", "kelurahan", "desa"]);
    let kodepos = extract_select2_data(body, "id_kodepos")
        .map(|(id, _text)| digits_only_text(&id))
        .filter(|value| value.len() == 5)
        .unwrap_or_else(|| {
            let selected = digits_only_text(&extract_select_option(body, "id_kodepos").0);
            if selected.len() == 5 {
                selected
            } else {
                let raw = field(&["id_kodepos", "kodepos", "kode_pos"]);
                let digits = digits_only_text(&raw);
                if digits.len() == 5 { digits } else { String::new() }
            }
        });

    let nik = {
        let digits = digits_only_text(&ktp);
        if digits.len() == 16 { digits } else { String::new() }
    };
    let kk = {
        let digits = digits_only_text(&kk);
        if digits.len() == 16 { digits } else { String::new() }
    };
    SimrsPatientInfo {
        patient_id: patient_id.trim().to_owned(),
        rm: String::new(),
        nama,
        nik,
        kk,
        jenis_kelamin: jenkel,
        tgl_lahir,
        tempat_lahir,
        alamat,
        rt,
        rw,
        provinsi_nama: prov_name,
        kabupaten_nama: kab_name,
        kecamatan_nama: kec_name,
        kelurahan_nama: desa_name,
        provinsi: normalize_region_code(&prov_raw, 2),
        kabupaten: normalize_region_code(&kab_raw, 4),
        kecamatan: normalize_region_code(&kec_raw, 6),
        kelurahan: normalize_region_code(&desa_raw, 10),
        kodepos,
        telepon,
        anak_ke,
        nama_ibu: String::new(),
        is_newborn: false,
    }
}

fn merge_patient_info(primary: SimrsPatientInfo, fallback: SimrsPatientInfo) -> SimrsPatientInfo {
    let pick = |a: String, b: String| if a.trim().is_empty() { b } else { a };
    SimrsPatientInfo {
        patient_id: pick(primary.patient_id, fallback.patient_id),
        rm: pick(primary.rm, fallback.rm),
        nama: pick(primary.nama, fallback.nama),
        nik: primary.nik,
        kk: pick(primary.kk, fallback.kk),
        jenis_kelamin: pick(primary.jenis_kelamin, fallback.jenis_kelamin),
        tgl_lahir: pick(primary.tgl_lahir, fallback.tgl_lahir),
        tempat_lahir: pick(primary.tempat_lahir, fallback.tempat_lahir),
        alamat: pick(primary.alamat, fallback.alamat),
        rt: pick(primary.rt, fallback.rt),
        rw: pick(primary.rw, fallback.rw),
        provinsi_nama: pick(primary.provinsi_nama, fallback.provinsi_nama),
        kabupaten_nama: pick(primary.kabupaten_nama, fallback.kabupaten_nama),
        kecamatan_nama: pick(primary.kecamatan_nama, fallback.kecamatan_nama),
        kelurahan_nama: pick(primary.kelurahan_nama, fallback.kelurahan_nama),
        provinsi: pick(primary.provinsi, fallback.provinsi),
        kabupaten: pick(primary.kabupaten, fallback.kabupaten),
        kecamatan: pick(primary.kecamatan, fallback.kecamatan),
        kelurahan: pick(primary.kelurahan, fallback.kelurahan),
        kodepos: pick(primary.kodepos, fallback.kodepos),
        telepon: pick(primary.telepon, fallback.telepon),
        anak_ke: pick(primary.anak_ke, fallback.anak_ke),
        nama_ibu: pick(primary.nama_ibu, fallback.nama_ibu),
        is_newborn: primary.is_newborn || fallback.is_newborn,
    }
}

fn looks_like_newborn_patient(info: &SimrsPatientInfo) -> bool {
    let upper = info.nama.to_uppercase();
    let suffix_newborn = upper.contains(", BY.")
        || upper.contains(", BY ")
        || upper.contains(" BY. NY")
        || upper.contains(" BY NY");
    if suffix_newborn {
        return true;
    }
    let birthdate = crate::pacs::patient_resolver::normalize_date(&info.tgl_lahir);
    let under_one = !birthdate.is_empty()
        && crate::pacs::patient_resolver::under_one_year(&birthdate);
    let nik = crate::pacs::patient_resolver::canonical_nik(&info.nik);
    let kk = crate::pacs::patient_resolver::canonical_nik(&info.kk);
    let nik_placeholder_atau_kk =
        !crate::pacs::patient_resolver::valid_nik(&nik) || (!kk.is_empty() && nik == kk);
    under_one && nik_placeholder_atau_kk
}

fn extract_mother_name(name: &str) -> String {
    let upper = name.to_uppercase();
    for marker in [
        ", BY. NY.",
        ", BY NY.",
        ", BY. NY ",
        ", BY NY ",
        " BY. NY.",
        " BY NY.",
        ", BY. ",
        ", BY ",
    ] {
        if let Some(index) = upper.find(marker) {
            let value = name[index + marker.len()..].trim();
            let value = value
                .trim_matches(|ch: char| ch == ',' || ch == '.' || ch.is_whitespace());
            if !value.is_empty() {
                return value.to_owned();
            }
        }
    }
    String::new()
}

fn baby_core_name(name: &str) -> String {
    let upper = name.to_uppercase();
    if let Some(index) = upper.find(", BY.") {
        return name[..index].trim().to_owned();
    }
    if let Some(index) = upper.find(", BY ") {
        return name[..index].trim().to_owned();
    }
    name.trim().to_owned()
}

fn candidate_older_than(mother_dob: &str, baby_dob: &str) -> bool {
    let mother = crate::pacs::patient_resolver::normalize_date(mother_dob);
    let baby = crate::pacs::patient_resolver::normalize_date(baby_dob);
    if mother.is_empty() || baby.is_empty() {
        return true;
    }
    mother < baby
}

fn is_female_gender(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_uppercase().as_str(),
        "P" | "PEREMPUAN" | "WANITA" | "FEMALE" | "F"
    )
}

fn normalize_region_code(value: &str, len: usize) -> String {
    let digits = digits_only_text(value);
    if digits.len() == len {
        digits
    } else {
        String::new()
    }
}

fn digits_only_text(value: &str) -> String {
    value.chars().filter(|ch| ch.is_ascii_digit()).collect()
}

fn extract_field_value(body: &str, key: &str) -> String {
    if let Some(value) = extract_html_input_value(body, key) {
        if !value.trim().is_empty() {
            return value;
        }
    }
    if let Some(value) = extract_js_field_value(body, key) {
        if !value.trim().is_empty() {
            return value;
        }
    }
    extract_html_textarea_value(body, key).unwrap_or_default()
}

fn extract_html_input_value(body: &str, key: &str) -> Option<String> {
    let needle_double = format!("id=\"{key}\"");
    let needle_single = format!("id='{key}'");
    let needle = [needle_double, needle_single]
        .into_iter()
        .find_map(|needle| body.find(&needle).map(|index| (needle, index)))?;
    let (needle, index) = needle;
    let tag_start = body[..index].rfind('<')?;
    let tag_end = body[tag_start..].find('>')? + tag_start;
    if body[tag_start..tag_end].to_ascii_lowercase().contains("select") {
        return None;
    }
    let tag = &body[tag_start..=tag_end];
    extract_html_attr(tag, "value").or_else(|| {
        let _ = needle;
        None
    })
}

fn extract_html_textarea_value(body: &str, key: &str) -> Option<String> {
    let needle_double = format!("id=\"{key}\"");
    let needle_single = format!("id='{key}'");
    let index = body
        .find(&needle_double)
        .or_else(|| body.find(&needle_single))?;
    let tag_start = body[..index].rfind('<')?;
    if !body[tag_start..].to_ascii_lowercase().starts_with("<textarea") {
        return None;
    }
    let open_end = body[tag_start..].find('>')? + tag_start + 1;
    let close = body[open_end..].to_ascii_lowercase().find("</textarea>")? + open_end;
    Some(body[open_end..close].trim().to_owned())
}

fn extract_html_attr(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr}=");
    let index = lower.find(&needle)?;
    let after = tag[index + needle.len()..].trim_start();
    let first = after.chars().next()?;
    if first == '"' || first == '\'' {
        let rest = &after[first.len_utf8()..];
        let end = rest.find(first)?;
        return Some(rest[..end].trim().to_owned());
    }
    let end = after
        .find(|ch: char| ch.is_whitespace() || ch == '>' || ch == '/')
        .unwrap_or(after.len());
    Some(after[..end].trim().to_owned())
}

fn extract_select_option(body: &str, key: &str) -> (String, String) {
    let needle_double = format!("id=\"{key}\"");
    let needle_single = format!("id='{key}'");
    let Some(index) = body
        .find(&needle_double)
        .or_else(|| body.find(&needle_single))
    else {
        return (String::new(), String::new());
    };
    let Some(tag_start) = body[..index].rfind('<') else {
        return (String::new(), String::new());
    };
    if !body[tag_start..].to_ascii_lowercase().starts_with("<select") {
        return (String::new(), String::new());
    }
    let Some(open_end) = body[tag_start..].find('>').map(|pos| pos + tag_start + 1) else {
        return (String::new(), String::new());
    };
    let Some(close_end) = body[open_end..]
        .to_ascii_lowercase()
        .find("</select>")
        .map(|pos| pos + open_end)
    else {
        return (String::new(), String::new());
    };
    let content = &body[open_end..close_end];
    let lower = content.to_ascii_lowercase();
    let mut offset = 0usize;
    let mut first_nonempty: Option<(String, String)> = None;
    while let Some(pos) = lower[offset..].find("<option") {
        let start = offset + pos;
        let Some(gt) = content[start..].find('>').map(|value| value + start) else {
            break;
        };
        let attrs = &content[start + 7..gt];
        let text_end = content[gt + 1..]
            .to_ascii_lowercase()
            .find("</option>")
            .map(|value| value + gt + 1)
            .unwrap_or(content.len());
        let text = content[gt + 1..text_end]
            .trim()
            .trim_start_matches('>')
            .trim()
            .to_owned();
        let value = extract_html_attr(attrs, "value").unwrap_or_default();
        let selected = attrs.to_ascii_lowercase().contains("selected");
        if selected && (!value.trim().is_empty() || !text.trim().is_empty()) {
            return (value, text);
        }
        if first_nonempty.is_none() && (!value.trim().is_empty() || !text.trim().is_empty()) {
            first_nonempty = Some((value, text));
        }
        offset = text_end.max(gt + 1);
        if offset >= content.len() {
            break;
        }
    }
    first_nonempty.unwrap_or_default()
}

fn extract_select2_data(body: &str, key: &str) -> Option<(String, String)> {
    let needle = format!("#{key}");
    let mut offset = 0usize;
    while let Some(pos) = body[offset..].find(&needle) {
        let start = offset + pos + needle.len();
        let rest = &body[start..];
        let tail_end = rest
            .find(';')
            .map(|value| value.min(400))
            .unwrap_or_else(|| rest.len().min(400));
        let tail = &rest[..tail_end];
        let Some(select2_pos) = tail.find(".select2(") else {
            offset = start;
            continue;
        };
        let after = &tail[select2_pos + ".select2(".len()..];
        let Some(open) = after.find('{') else {
            offset = start;
            continue;
        };
        if open > 100 {
            offset = start;
            continue;
        }
        let obj_rest = &after[open..];
        let Some(close) = obj_rest.find('}') else {
            offset = start;
            continue;
        };
        let object = &obj_rest[..=close];
        let id = js_object_field_value(object, "id").unwrap_or_default();
        let text = js_object_field_value(object, "text").unwrap_or_default();
        if !id.trim().is_empty() || !text.trim().is_empty() {
            return Some((id.trim().to_owned(), text.trim().to_owned()));
        }
        offset = start;
    }
    None
}

fn js_object_field_value(object: &str, field: &str) -> Option<String> {
    let lower = object.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(pos) = lower[search_from..].find(field) {
        let index = search_from + pos;
        let before_ok = index == 0
            || matches!(
                lower.as_bytes()[index - 1],
                b'{' | b',' | b' ' | b'\t' | b'\n' | b'"' | b'\''
            );
        let after_key = index + field.len();
        let rest = object[after_key..].trim_start();
        if before_ok && rest.starts_with(':') {
            let value = rest[1..].trim_start();
            let Some(first) = value.chars().next() else {
                return None;
            };
            if first == '\'' || first == '"' || first == '`' {
                let body = &value[first.len_utf8()..];
                let end = body.find(first)?;
                return Some(body[..end].trim().to_owned());
            }
            let end = value
                .find(|ch: char| ch == ',' || ch == '}' || ch.is_whitespace())
                .unwrap_or(value.len());
            return Some(value[..end].trim().to_owned());
        }
        search_from = after_key;
    }
    None
}

fn extract_js_field_value(body: &str, key: &str) -> Option<String> {
    let needles = [
        format!("#{key}"),
        format!("getElementById('{key}')"),
        format!("getElementById(\"{key}\")"),
    ];
    for needle in needles {
        let mut offset = 0usize;
        while let Some(pos) = body[offset..].find(&needle) {
            let start = offset + pos + needle.len();
            let tail_end = body[start..]
                .find(';')
                .map(|value| value.min(300))
                .unwrap_or_else(|| body[start..].len().min(300));
            let tail = &body[start..start + tail_end];
            for method in [
                ".val(",
                ".text(",
                ".html(",
                ".append(",
                ".select2(",
                ".attr(",
                "value =",
                "value=",
            ] {
                let Some(method_pos) = tail.find(method) else {
                    continue;
                };
                let after = &tail[method_pos + method.len()..];
                let mut literals = string_literals(after);
                if matches!(method, ".select2(" | ".attr(") {
                    literals = literals
                        .into_iter()
                        .filter(|item| {
                            !matches!(
                                item.trim().to_ascii_lowercase().as_str(),
                                "val" | "value" | "text" | "data" | "selected"
                            )
                        })
                        .collect();
                }
                for literal in literals {
                    let value = literal.trim().to_owned();
                    if !value.is_empty() {
                        return Some(value);
                    }
                }
            }
            offset = start;
        }
    }
    None
}

fn string_literals(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let quote = chars[index];
        if quote != '\'' && quote != '"' && quote != '`' {
            if quote == ')' || quote == ';' {
                if !result.is_empty() {
                    break;
                }
            }
            if quote == '}' {
                break;
            }
            index += 1;
            continue;
        }
        index += 1;
        let mut value = String::new();
        let mut closed = false;
        while index < chars.len() {
            let ch = chars[index];
            if ch == '\\' {
                index += 1;
                if let Some(next) = chars.get(index) {
                    value.push(*next);
                }
                index += 1;
                continue;
            }
            if ch == quote {
                closed = true;
                index += 1;
                break;
            }
            value.push(ch);
            index += 1;
        }
        if closed && !value.is_empty() {
            result.push(value);
        } else if !closed {
            break;
        }
    }
    result
}

fn region_options(value: &Value) -> Vec<(String, String)> {
    let mut result = Vec::new();
    match value {
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(map) => {
                        if let Some(pair) = option_from_object(map) {
                            result.push(pair);
                        } else {
                            result.extend(region_options(item));
                        }
                    }
                    Value::Array(cells) => {
                        if cells.len() >= 2 {
                            let id = cells.first().map(value_text).unwrap_or_default();
                            let text = cells.get(1).map(value_text).unwrap_or_default();
                            let id_digits = digits_only_text(&id);
                            if !id_digits.is_empty()
                                && !text.trim().is_empty()
                                && !text.trim().chars().all(|ch| ch.is_ascii_digit())
                            {
                                result.push((id_digits, text.trim().to_owned()));
                            } else {
                                result.extend(region_options(item));
                            }
                        } else {
                            result.extend(region_options(item));
                        }
                    }
                    _ => {}
                }
            }
        }
        Value::Object(map) => {
            if let Some(pair) = option_from_object(map) {
                result.push(pair);
                return result;
            }
            for key in [
                "results", "data", "aaData", "items", "rows", "result", "search", "list",
            ] {
                if let Some(child) = map.get(key)
                    && !child.is_null()
                {
                    result.extend(region_options(child));
                }
            }
        }
        _ => {}
    }
    result
}

fn option_from_object(map: &Map<String, Value>) -> Option<(String, String)> {
    let find = |keys: &[&str]| -> String {
        keys.iter()
            .find_map(|key| map.get(*key))
            .map(value_text)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let id = find(&[
        "id",
        "value",
        "kode",
        "id_wilayah",
        "kodewilayah",
        "kode_wilayah",
        "kode_provinsi",
        "kode_kabupaten",
        "kode_kecamatan",
        "kode_desa",
        "id_provinsi",
        "id_kabkota",
        "id_kecamatan",
        "id_desa",
    ]);
    let text = find(&[
        "text",
        "nama",
        "label",
        "name",
        "display",
        "nama_wilayah",
        "wilayah",
    ]);
    if !id.trim().is_empty() && !text.trim().is_empty() {
        Some((digits_only_text(&id), text))
    } else {
        None
    }
}

fn clean_rm_drug_name(value: &str) -> String {
    let mut text = value.trim().to_owned();
    loop {
        let trimmed = text.trim_end();
        if !trimmed.ends_with(')') {
            break;
        }
        let mut depth = 0usize;
        let mut start = None;
        for (index, ch) in trimmed.char_indices().rev() {
            if ch == ')' {
                depth += 1;
            } else if ch == '(' {
                if depth > 0 {
                    depth -= 1;
                }
                if depth == 0 {
                    start = Some(index);
                    break;
                }
            }
        }
        let Some(index) = start else {
            break;
        };
        let prefix = trimmed[..index].trim_end();
        if prefix.is_empty() {
            break;
        }
        text = prefix.to_owned();
    }
    text
}

/// Cari NIK dokter di SIMRS Personalia (`personalia_new/master_karyawan`) berdasarkan nama.
pub(crate) async fn simrs_doctor_nik(
    config: &SatusehatConfig,
    name: &str,
) -> Result<Option<String>, BridgeError> {
    if !config.configured() || name.trim().is_empty() {
        return Ok(None);
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = async {
            client.login(&config.simrs_user, &config.simrs_password).await?;
            client.master_karyawan_nik(name).await
        }
        .await;
        match result {
            Ok(value) => return Ok(value),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(
            500,
            "SIMRS_DOCTOR_LOOKUP_ERROR",
            "Gagal mencari data dokter di SIMRS Personalia.",
        )
    }))
}

/// Cari Practitioner IHS SATUSEHAT berdasarkan NIK (`identifier=https://fhir.kemkes.go.id/id/nik|NIK`).
pub(crate) async fn satusehat_practitioner_by_nik(
    token: &str,
    nik: &str,
) -> Result<Option<(String, String)>, BridgeError> {
    let nik = nik.chars().filter(|ch| ch.is_ascii_digit()).collect::<String>();
    if nik.len() != 16 {
        return Ok(None);
    }
    let identifier = format!("https://fhir.kemkes.go.id/id/nik|{nik}");
    let url = format!(
        "{SATUSEHAT_API_BASE}/fhir-r4/v1/Practitioner?identifier={}",
        crate::pacs::orthanc::encode(&identifier)
    );
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    let response = crate::pacs::ss_http::request("GET", &url, &headers, None, 30)
        .await
        .map_err(|error| {
            BridgeError::new(
                502,
                "SATUSEHAT_CONNECTION",
                format!("Koneksi ke API SatuSehat gagal: {error}"),
            )
        })?;
    if !(200..300).contains(&response.status) {
        return Ok(None);
    }
    let Ok(value) = serde_json::from_str::<Value>(&response.body) else {
        return Ok(None);
    };
    let Some(entry) = value
        .get("entry")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
    else {
        return Ok(None);
    };
    let Some(resource) = entry.get("resource") else {
        return Ok(None);
    };
    let Some(id) = resource
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let display = resource
        .get("name")
        .and_then(Value::as_array)
        .and_then(|names| names.first())
        .and_then(|name| {
            name.get("text")
                .and_then(Value::as_str)
                .or_else(|| name.get("family").and_then(Value::as_str))
        })
        .unwrap_or("")
        .trim()
        .to_owned();
    Ok(Some((id.to_owned(), display)))
}

/// Satu baris laporan Batch Number & Expire Date farmasi SIMRS.
#[derive(Debug, Clone, Default)]
pub struct SimrsBatchRow {
    pub nama: String,
    pub batch: String,
    pub jumlah: String,
    pub ed: String,
    pub pbf: String,
    pub no_faktur: String,
    pub tgl_faktur: String,
}

/// Ambil batch & tanggal kedaluwarsa obat dari laporan farmasi SIMRS
/// (`farmasiorderreport/laporan_farmasied`) untuk nama obat tertentu.
pub(crate) async fn simrs_farmasi_ed_for_names(
    config: &SatusehatConfig,
    names: &[String],
    from_dmy: &str,
    to_dmy: &str,
) -> Result<Vec<SimrsBatchRow>, BridgeError> {
    if !config.configured() || names.is_empty() {
        return Ok(Vec::new());
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = async {
            client.login(&config.simrs_user, &config.simrs_password).await?;
            let mut rows = Vec::new();
            let mut seen_ids = Vec::new();
            for name in names {
                let Some(id) = client.farmalkes_id(name).await? else {
                    continue;
                };
                if seen_ids.contains(&id) {
                    continue;
                }
                seen_ids.push(id.clone());
                let mut batch_rows = client.fetch_farmasi_ed(&id, from_dmy, to_dmy).await?;
                rows.append(&mut batch_rows);
            }
            Ok::<Vec<SimrsBatchRow>, BridgeError>(rows)
        }
        .await;
        match result {
            Ok(rows) => return Ok(rows),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(
            500,
            "SIMRS_BATCH_ERROR",
            "Gagal mengambil laporan batch & expire date farmasi SIMRS.",
        )
    }))
}

fn normalize_batch_name(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn batch_date_ymd(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        return value[0..10].to_owned();
    }
    let mut parts = value.split('/');
    let (Some(day), Some(month), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    let (Ok(day), Ok(month), Ok(year)) = (
        day.trim().parse::<u32>(),
        month.trim().parse::<u32>(),
        year.trim().parse::<i32>(),
    ) else {
        return String::new();
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return String::new();
    }
    format!("{year:04}-{month:02}-{day:02}")
}

/// Ambil file Excel laporan pengeluaran vaksin dari SIMRS (`apotekreport/report_pengeluaranvaksin`).
pub(crate) async fn simrs_pengeluaran_vaksin_xlsx(
    config: &SatusehatConfig,
    from: &str,
    to: &str,
) -> Result<Vec<u8>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = match client.login(&config.simrs_user, &config.simrs_password).await {
            Ok(()) => client.fetch_pengeluaran_vaksin(from, to).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(bytes) => return Ok(bytes),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(
            502,
            "SIMRS_CONNECTION",
            "Gagal mengambil laporan pengeluaran vaksin SIMRS.",
        )
    }))
}

/// Cari baris monitoring (Encounter + IHS ID) berdasarkan RM / Regno / tanggal.
pub async fn simrs_find_encounter(
    config: &SatusehatConfig,
    rm: &str,
    regno: &str,
    tanggal_reg: &str,
    jenis_layanan: &str,
) -> Result<Option<SimrsRow>, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
        ));
    }
    let rm = rm.trim();
    let regno = regno.trim();
    if rm.is_empty() && regno.is_empty() {
        return Ok(None);
    }
    let Some(ymd) = normalize_to_ymd(tanggal_reg) else {
        return Ok(None);
    };
    let (y, m, d) = (
        ymd[0..4].parse::<i32>().unwrap_or(0),
        ymd[4..6].parse::<u32>().unwrap_or(1),
        ymd[6..8].parse::<u32>().unwrap_or(1),
    );
    let jenis = if jenis_layanan.trim().eq_ignore_ascii_case("RANAP") { "N" } else { "Y" };
    let windows = [
        ((y, m, d), (y, m, d)),
        (subtract_days(y, m, d, 1), add_days(y, m, d, 2)),
        (subtract_days(y, m, d, 7), add_days(y, m, d, 7)),
    ];

    let mut client = SimrsClient::new(config);
    client.login(&config.simrs_user, &config.simrs_password).await?;
    for (from, to) in windows {
        let from_dmy = format!("{:02}/{:02}/{:04}", from.2, from.1, from.0);
        let to_dmy = format!("{:02}/{:02}/{:04}", to.2, to.1, to.0);
        let cache_key = format!(
            "{}|{}|{}|{}|{}",
            client.base, jenis, from_dmy, to_dmy, config.simrs_user.trim()
        );
        let rows = if let Some(cached) = simrs_monitoring_get(&cache_key) {
            cached
        } else {
            let rows = client.fetch_monitoring(jenis, &from_dmy, &to_dmy).await?;
            simrs_monitoring_put(cache_key, rows.clone());
            rows
        };
        let mut found = None;
        for row in rows {
            if !rm.is_empty() && !row.rm.eq_ignore_ascii_case(rm) {
                continue;
            }
            if !regno.is_empty() && !row.regno.eq_ignore_ascii_case(regno) {
                continue;
            }
            if row.id_encounter.trim().is_empty() {
                continue;
            }
            found = Some(row);
            break;
        }
        if let Some(row) = found {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

/// Ambil NIK pasien + daftar registrasi SIMRS untuk keperluan pembuatan Encounter.
pub async fn simrs_encounter_source(
    config: &SatusehatConfig,
    rm: &str,
    regno: &str,
    from_dmy: &str,
    to_dmy: &str,
) -> Result<SimrsEncounterSource, BridgeError> {
    if !config.configured() {
        return Err(BridgeError::new(
            400,
            "SIMRS_NOT_CONFIGURED",
            "URL, username, dan password SIMRS belum diisi di Pengaturan.",
        ));
    }
    let (from_default, to_default) = date_window(30);
    let from_dmy = if from_dmy.trim().is_empty() {
        from_default
    } else {
        from_dmy.trim().to_owned()
    };
    let to_dmy = if to_dmy.trim().is_empty() {
        to_default
    } else {
        to_dmy.trim().to_owned()
    };
    let mut last_error = None;
    for attempt in 0..2 {
        let mut client = SimrsClient::new(config);
        let result = async {
            client.login(&config.simrs_user, &config.simrs_password).await?;
            let registrations = client
                .registrasi_rows(regno, rm, &from_dmy, &to_dmy)
                .await?;
            let mut patient_id = registrations
                .iter()
                .map(|row| row.id_pasien.trim())
                .find(|value| !value.is_empty())
                .unwrap_or("")
                .to_owned();
            if patient_id.is_empty() && !rm.trim().is_empty() {
                patient_id = client
                    .registrasi_patient_id_by_rm(rm)
                    .await?
                    .unwrap_or_default();
            }
            let nik_lama = if patient_id.is_empty() {
                None
            } else {
                client.registrasi_patient_nik(&patient_id).await?
            };
            let regno_aktif = if regno.trim().is_empty() {
                registrations
                    .iter()
                    .map(|row| row.regno.trim())
                    .find(|value| !value.is_empty())
                    .unwrap_or(rm)
                    .to_owned()
            } else {
                regno.trim().to_owned()
            };
            let (patient, mother, is_newborn) = if patient_id.trim().is_empty() {
                (SimrsPatientInfo::default(), None, false)
            } else {
                client.patient_info(&patient_id, rm, &regno_aktif).await?
            };
            let nik = if patient.nik.trim().is_empty() {
                nik_lama.unwrap_or_default()
            } else {
                patient.nik.trim().to_owned()
            };
            Ok::<SimrsEncounterSource, BridgeError>(SimrsEncounterSource {
                patient_id,
                nik,
                registrations,
                patient,
                mother,
                is_newborn,
            })
        }
        .await;
        match result {
            Ok(source) => return Ok(source),
            Err(error) => {
                last_error = Some(error);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        BridgeError::new(
            502,
            "SIMRS_REGISTRATION_ERROR",
            "Gagal mengambil data pasien/registrasi dari SIMRS.",
        )
    }))
}

fn normalize_to_ymd(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        let y = &value[0..4];
        let m = &value[5..7];
        let d = &value[8..10];
        if y.chars().all(|c| c.is_ascii_digit())
            && m.chars().all(|c| c.is_ascii_digit())
            && d.chars().all(|c| c.is_ascii_digit())
        {
            return Some(format!("{y}{m}{d}"));
        }
    }
    let mut parts = value.split('/');
    let d = parts.next()?.trim().parse::<u32>().ok()?;
    let m = parts.next()?.trim().parse::<u32>().ok()?;
    let y = parts.next()?.trim().parse::<i32>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(format!("{y:04}{m:02}{d:02}"))
}

fn add_days(mut year: i32, mut month: u32, mut day: u32, count: u32) -> (i32, u32, u32) {
    for _ in 0..count {
        day += 1;
        if day > days_in_month(year, month) {
            day = 1;
            if month == 12 {
                year += 1;
                month = 1;
            } else {
                month += 1;
            }
        }
    }
    (year, month, day)
}

struct SimrsClient {
    base: String,
    cookies: BTreeMap<String, String>,
}

const DEFAULT_SIMRS_SESSION_TTL_SECS: u64 = 180;
const DEFAULT_SIMRS_MONITORING_TTL_SECS: u64 = 60;

#[derive(Clone)]
struct CachedSimrsSession {
    base: String,
    user: String,
    cookies: BTreeMap<String, String>,
    expires_at: Instant,
}

#[derive(Clone)]
struct CachedMonitoringRows {
    rows: Vec<SimrsRow>,
    expires_at: Instant,
}

fn simrs_cache_env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(default)
}

fn simrs_session_cache() -> &'static Mutex<Option<CachedSimrsSession>> {
    static CACHE: OnceLock<Mutex<Option<CachedSimrsSession>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn simrs_cached_session(base: &str, user: &str) -> Option<BTreeMap<String, String>> {
    let ttl = Duration::from_secs(simrs_cache_env_u64(
        "PACS_SIMRS_SESSION_TTL_SECS",
        DEFAULT_SIMRS_SESSION_TTL_SECS,
    ));
    if ttl.is_zero() {
        return None;
    }
    let mut guard = simrs_session_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let Some(cached) = guard.as_ref() else {
        return None;
    };
    if cached.expires_at <= Instant::now()
        || cached.base != base
        || !cached.user.eq_ignore_ascii_case(user)
    {
        *guard = None;
        return None;
    }
    Some(cached.cookies.clone())
}

fn simrs_store_session(base: &str, user: &str, cookies: &BTreeMap<String, String>) {
    let ttl = Duration::from_secs(simrs_cache_env_u64(
        "PACS_SIMRS_SESSION_TTL_SECS",
        DEFAULT_SIMRS_SESSION_TTL_SECS,
    ));
    if ttl.is_zero() {
        return;
    }
    let mut guard = simrs_session_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    *guard = Some(CachedSimrsSession {
        base: base.to_owned(),
        user: user.to_owned(),
        cookies: cookies.clone(),
        expires_at: Instant::now() + ttl,
    });
}

fn simrs_monitoring_cache() -> &'static Mutex<HashMap<String, CachedMonitoringRows>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedMonitoringRows>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn simrs_monitoring_get(key: &str) -> Option<Vec<SimrsRow>> {
    let mut guard = simrs_monitoring_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let now = Instant::now();
    guard.retain(|_, value| value.expires_at > now);
    guard.get(key).map(|entry| entry.rows.clone())
}

fn simrs_monitoring_put(key: String, rows: Vec<SimrsRow>) {
    let ttl = Duration::from_secs(simrs_cache_env_u64(
        "PACS_SIMRS_MONITORING_TTL_SECS",
        DEFAULT_SIMRS_MONITORING_TTL_SECS,
    ));
    if ttl.is_zero() {
        return;
    }
    let mut guard = simrs_monitoring_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if guard.len() >= 128 {
        let now = Instant::now();
        guard.retain(|_, value| value.expires_at > now);
    }
    guard.insert(
        key,
        CachedMonitoringRows {
            rows,
            expires_at: Instant::now() + ttl,
        },
    );
}

impl SimrsClient {
    fn new(config: &SatusehatConfig) -> Self {
        Self {
            base: config.simrs_url.trim_end_matches('/').to_owned(),
            cookies: BTreeMap::new(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base.trim_end_matches('/'), path)
    }

    async fn login(&mut self, username: &str, password: &str) -> Result<(), BridgeError> {
        if let Some(cookies) = simrs_cached_session(&self.base, username) {
            self.cookies = cookies;
            return Ok(());
        }
        let mut form = BTreeMap::new();
        form.insert("ipserver".to_owned(), host_of(&self.base));
        form.insert("username".to_owned(), username.to_owned());
        form.insert("password".to_owned(), password.to_owned());

        let response = client::post(self.url("/home/do_login"))
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;

        let status = response.status().as_u16();
        if !response.successful() {
            return Err(BridgeError::new(
                502,
                "SIMRS_LOGIN_FAILED",
                format!("Login SIMRS gagal (HTTP {status})."),
            ));
        }

        absorb_cookies(&mut self.cookies, response.headers());
        if self.cookies.is_empty() {
            return Err(BridgeError::new(
                502,
                "SIMRS_LOGIN_FAILED",
                "Login SIMRS tidak menghasilkan cookie sesi â€” periksa username/password.",
            ));
        }

        let logged_in = self
            .cookies
            .values()
            .any(|value| value.contains("logged_in"));
        if !logged_in {
            return Err(BridgeError::new(
                502,
                "SIMRS_LOGIN_FAILED",
                "Login SIMRS ditolak â€” periksa username/password SIMRS.",
            ));
        }
        simrs_store_session(&self.base, username, &self.cookies);
        Ok(())
    }

    async fn fetch_monitoring(
        &mut self,
        jenis: &str,
        from: &str,
        to: &str,
    ) -> Result<Vec<SimrsRow>, BridgeError> {
        let mut rows = Vec::new();
        let mut start = 0usize;
        let mut echo = 1u32;

        loop {
            let mut form: BTreeMap<String, String> = BTreeMap::new();
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            form.insert("iDisplayLength".to_owned(), PAGE_SIZE.to_string());
            form.insert("iColumns".to_owned(), "15".to_owned());
            form.insert("sColumns".to_owned(), String::new());
            form.insert("sSearch".to_owned(), String::new());
            form.insert("bRegex".to_owned(), "false".to_owned());
            form.insert("iSortingCols".to_owned(), "0".to_owned());
            form.insert("tgl_awal".to_owned(), from.to_owned());
            form.insert("tgl_akhir".to_owned(), to.to_owned());
            form.insert("jenis".to_owned(), jenis.to_owned());
            form.insert("eselon".to_owned(), String::new());
            form.insert("status".to_owned(), "Y".to_owned());
            for index in 0..15 {
                form.insert(format!("mDataProp_{index}"), index.to_string());
                form.insert(format!("sSearch_{index}"), String::new());
                form.insert(format!("bRegex_{index}"), "false".to_owned());
                form.insert(format!("bSearchable_{index}"), "true".to_owned());
                form.insert(format!("bSortable_{index}"), "true".to_owned());
            }

            let cookie = self.cookie_header();
            let response = client::post(self.url("/satusehat/listener_monitoring_data/"))
                .header("Cookie", cookie)
                .header("X-Requested-With", "XMLHttpRequest")
                .form(&form)
                .timeout(Duration::from_secs(SIMRS_TIMEOUT))
                .await
                .map_err(|error| {
                    BridgeError::new(
                        502,
                        "SIMRS_CONNECTION",
                        format!("Koneksi ke SIMRS gagal: {error}"),
                    )
                })?;

            absorb_cookies(&mut self.cookies, response.headers());
            let status = response.status().as_u16();
            let body = response.text().to_string();
            let value: Value = serde_json::from_str(&body).map_err(|_| {
                BridgeError::new(
                    502,
                    "SIMRS_LOGIN_FAILED",
                    format!(
                        "Respons monitoring SIMRS bukan JSON (HTTP {status}) â€” periksa login/username/password SIMRS."
                    ),
                )
            })?;

            let total = value
                .get("iTotalDisplayRecords")
                .and_then(Value::as_u64)
                .or_else(|| value.get("iTotalRecords").and_then(Value::as_u64))
                .unwrap_or(0);
            let page: Vec<SimrsRow> = value
                .get("aaData")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(SimrsRow::from_value).collect())
                .unwrap_or_default();
            let count = page.len();
            rows.extend(page);
            start += count;
            echo += 1;

            if count == 0 || echo > 100 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }

        Ok(rows)
    }

    async fn fetch_tb_register(
        &mut self,
        from: &str,
        to: &str,
    ) -> Result<Vec<SimrsTbRow>, BridgeError> {
        let mut rows = Vec::new();
        let mut start = 0usize;
        let mut echo = 1u32;

        loop {
            let mut form: BTreeMap<String, String> = BTreeMap::new();
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            form.insert("iDisplayLength".to_owned(), PAGE_SIZE.to_string());
            form.insert("iColumns".to_owned(), "19".to_owned());
            form.insert("sColumns".to_owned(), String::new());
            form.insert("sSearch".to_owned(), String::new());
            form.insert("bRegex".to_owned(), "false".to_owned());
            form.insert("iSortingCols".to_owned(), "0".to_owned());
            form.insert("cst_tglawal".to_owned(), from.to_owned());
            form.insert("cst_tglakhir".to_owned(), to.to_owned());
            form.insert("cst_id_status".to_owned(), String::new());
            form.insert("cst_id_jenis".to_owned(), String::new());
            form.insert("cst_ssearch_rekap".to_owned(), String::new());

            let cookie = self.cookie_header();
            let response = client::post(self.url("/rm_report/listener_dt_register_pasientb/"))
                .header("Cookie", cookie)
                .header("X-Requested-With", "XMLHttpRequest")
                .form(&form)
                .timeout(Duration::from_secs(SIMRS_TIMEOUT))
                .await
                .map_err(|error| {
                    BridgeError::new(
                        502,
                        "SIMRS_CONNECTION",
                        format!("Koneksi ke SIMRS gagal: {error}"),
                    )
                })?;

            absorb_cookies(&mut self.cookies, response.headers());
            let status = response.status().as_u16();
            let body = response.text().to_string();
            let value: Value = serde_json::from_str(&body).map_err(|_| {
                BridgeError::new(
                    502,
                    "SIMRS_LOGIN_FAILED",
                    format!(
                        "Respons register TB SIMRS bukan JSON (HTTP {status}) â€” periksa login/username/password SIMRS."
                    ),
                )
            })?;

            let total = value
                .get("iTotalDisplayRecords")
                .and_then(Value::as_u64)
                .or_else(|| value.get("iTotalRecords").and_then(Value::as_u64))
                .unwrap_or(0);
            let page: Vec<SimrsTbRow> = value
                .get("aaData")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(SimrsTbRow::from_value).collect())
                .unwrap_or_default();
            let raw_count = value
                .get("aaData")
                .and_then(Value::as_array)
                .map(|items| items.len())
                .unwrap_or(0);
            rows.extend(page);
            start += raw_count;
            echo += 1;

            if raw_count == 0 || echo > 100 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }

        Ok(rows)
    }

    async fn fetch_hiv_register(
        &mut self,
        from: &str,
        to: &str,
    ) -> Result<Vec<SimrsHivRow>, BridgeError> {
        let mut rows = Vec::new();
        let mut start = 0usize;
        let mut echo = 1u32;
        loop {
            let mut form: BTreeMap<String, String> = BTreeMap::new();
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            form.insert("iDisplayLength".to_owned(), PAGE_SIZE.to_string());
            form.insert("iColumns".to_owned(), "18".to_owned());
            form.insert("sColumns".to_owned(), String::new());
            form.insert("sSearch".to_owned(), String::new());
            form.insert("bRegex".to_owned(), "false".to_owned());
            form.insert("iSortingCols".to_owned(), "0".to_owned());
            form.insert("cst_tglawal".to_owned(), from.to_owned());
            form.insert("cst_tglakhir".to_owned(), to.to_owned());
            form.insert("cst_id_status".to_owned(), String::new());
            form.insert("cst_id_jenis".to_owned(), String::new());
            form.insert("cst_ssearch_rekap".to_owned(), String::new());
            let cookie = self.cookie_header();
            let response = client::post(self.url("/rm_report/listener_dt_register_pasienhiv/"))
                .header("Cookie", cookie)
                .header("X-Requested-With", "XMLHttpRequest")
                .form(&form)
                .timeout(Duration::from_secs(SIMRS_TIMEOUT))
                .await
                .map_err(|error| {
                    BridgeError::new(
                        502,
                        "SIMRS_CONNECTION",
                        format!("Koneksi ke SIMRS gagal: {error}"),
                    )
                })?;
            absorb_cookies(&mut self.cookies, response.headers());
            let status = response.status().as_u16();
            let body = response.text().to_string();
            let value: Value = serde_json::from_str(&body).map_err(|_| {
                BridgeError::new(
                    502,
                    "SIMRS_LOGIN_FAILED",
                    format!(
                        "Respons register HIV SIMRS bukan JSON (HTTP {status}) - periksa login/username/password SIMRS."
                    ),
                )
            })?;
            let total = value
                .get("iTotalDisplayRecords")
                .and_then(Value::as_u64)
                .or_else(|| value.get("iTotalRecords").and_then(Value::as_u64))
                .unwrap_or(0);
            let raw = value
                .get("aaData")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let raw_count = raw.len();
            rows.extend(raw.iter().filter_map(SimrsHivRow::from_value));
            start += raw_count;
            echo += 1;
            if raw_count == 0 || echo > 100 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }
        Ok(rows)
    }

    async fn fetch_gizi_orders(&mut self) -> Result<Vec<SimrsGiziRow>, BridgeError> {
        let mut rows = Vec::new();
        let mut start = 0usize;
        let mut echo = 1u32;
        loop {
            let mut form: BTreeMap<String, String> = BTreeMap::new();
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            form.insert("iDisplayLength".to_owned(), "500".to_owned());
            form.insert("iColumns".to_owned(), "17".to_owned());
            form.insert("sColumns".to_owned(), String::new());
            form.insert("sSearch".to_owned(), String::new());
            form.insert("bRegex".to_owned(), "false".to_owned());
            form.insert("iSortingCols".to_owned(), "1".to_owned());
            form.insert("iSortCol_0".to_owned(), "0".to_owned());
            form.insert("sSortDir_0".to_owned(), "desc".to_owned());
            form.insert("sSortCol_0".to_owned(), "0".to_owned());
            for index in 0..17 {
                form.insert(format!("mDataProp_{index}"), index.to_string());
                form.insert(format!("sSearch_{index}"), String::new());
                form.insert(format!("bRegex_{index}"), "false".to_owned());
                form.insert(format!("bSearchable_{index}"), "true".to_owned());
                form.insert(format!("bSortable_{index}"), "true".to_owned());
            }
            form.insert("cst_tglawal".to_owned(), String::new());
            form.insert("cst_id_mastersuin".to_owned(), String::new());
            form.insert("cst_id_ranapkelas".to_owned(), String::new());
            form.insert("cst_jenis".to_owned(), String::new());
            form.insert("cst_status".to_owned(), String::new());
            form.insert("cst_ssearch_gizi".to_owned(), String::new());

            let cookie = self.cookie_header();
            let response = client::post(self.url("/gizi/listener_dt_mas_gizi/"))
                .header("Cookie", cookie)
                .header("X-Requested-With", "XMLHttpRequest")
                .form(&form)
                .timeout(Duration::from_secs(SIMRS_TIMEOUT))
                .await
                .map_err(|error| {
                    BridgeError::new(
                        502,
                        "SIMRS_CONNECTION",
                        format!("Koneksi ke SIMRS gagal: {error}"),
                    )
                })?;
            absorb_cookies(&mut self.cookies, response.headers());
            let status = response.status().as_u16();
            let body = response.text().to_string();
            let json_body = body
                .find('{')
                .map(|index| &body[index..])
                .unwrap_or(body.as_str());
            let value: Value = serde_json::from_str(json_body.trim()).map_err(|_| {
                BridgeError::new(
                    502,
                    "SIMRS_LOGIN_FAILED",
                    format!(
                        "Respons transaksi gizi SIMRS bukan JSON (HTTP {status}) - periksa login/username/password SIMRS."
                    ),
                )
            })?;
            let total = value
                .get("iTotalDisplayRecords")
                .and_then(Value::as_u64)
                .or_else(|| value.get("iTotalRecords").and_then(Value::as_u64))
                .unwrap_or(0);
            let raw = value
                .get("aaData")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let raw_count = raw.len();
            rows.extend(raw.iter().filter_map(SimrsGiziRow::from_value));
            start += raw_count;
            echo += 1;
            if raw_count == 0 || echo > 50 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }
        Ok(rows)
    }

    async fn post_dt_json(
        &mut self,
        path: &str,
        form: &BTreeMap<String, String>,
        label: &str,
    ) -> Result<Value, BridgeError> {
        let cookie = self.cookie_header();
        let response = client::post(self.url(path))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        let status = response.status().as_u16();
        let body = response.text().to_string();
        let json_body = body
            .find('{')
            .map(|index| &body[index..])
            .unwrap_or(body.as_str());
        serde_json::from_str(json_body.trim()).map_err(|_| {
            BridgeError::new(
                502,
                "SIMRS_LOGIN_FAILED",
                format!(
                    "Respons {label} SIMRS bukan JSON (HTTP {status}) - periksa login/username/password SIMRS."
                ),
            )
        })
    }

    async fn post_radiologi_form(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
    ) -> Result<String, BridgeError> {
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        for (key, value) in fields {
            form.insert((*key).to_owned(), (*value).to_owned());
        }
        let cookie = self.cookie_header();
        let response = client::post(self.url(path))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        if !response.successful() {
            return Err(BridgeError::new(
                502,
                "SIMRS_CONNECTION",
                format!("Respons radiologi SIMRS gagal (HTTP {}).", response.status().as_u16()),
            ));
        }
        Ok(response.text().to_string())
    }

    async fn fetch_radiologi_transactions(
        &mut self,
        from: &str,
        to: &str,
        targets: &[(String, String)],
    ) -> Result<Vec<SimrsRadiologiRow>, BridgeError> {
        let wanted: HashSet<(String, String)> = targets
            .iter()
            .map(|(rm, ymd)| (rm.trim().to_uppercase(), ymd.trim().to_owned()))
            .collect();
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("sEcho".to_owned(), "1".to_owned());
        form.insert("iDisplayStart".to_owned(), "0".to_owned());
        form.insert("iDisplayLength".to_owned(), "500".to_owned());
        form.insert("iColumns".to_owned(), "19".to_owned());
        form.insert("sColumns".to_owned(), String::new());
        form.insert("sSearch".to_owned(), String::new());
        form.insert("bRegex".to_owned(), "false".to_owned());
        form.insert("iSortingCols".to_owned(), "0".to_owned());
        for index in 0..19 {
            form.insert(format!("mDataProp_{index}"), index.to_string());
            form.insert(format!("sSearch_{index}"), String::new());
            form.insert(format!("bRegex_{index}"), "false".to_owned());
            form.insert(format!("bSearchable_{index}"), "true".to_owned());
            form.insert(format!("bSortable_{index}"), "true".to_owned());
        }
        form.insert("cst_tglawal".to_owned(), from.to_owned());
        form.insert("cst_tglakhir".to_owned(), to.to_owned());
        form.insert("cst_selesai".to_owned(), String::new());
        form.insert("cst_rm".to_owned(), String::new());
        form.insert("cst_regno".to_owned(), String::new());

        let mut rows = Vec::new();
        let mut start = 0usize;
        let mut echo = 1u32;
        loop {
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            let value = self
                .post_dt_json("/radiologi2/listener_dt_reg_radiologi/", &form, "radiologi")
                .await?;
            let total = value
                .get("iTotalDisplayRecords")
                .and_then(Value::as_u64)
                .or_else(|| value.get("iTotalRecords").and_then(Value::as_u64))
                .unwrap_or(0);
            let raw = value
                .get("aaData")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let raw_count = raw.len();
            for row in &raw {
                let Some(cells) = row.as_array() else {
                    continue;
                };
                let cell = |index: usize| -> String {
                    cells
                        .get(index)
                        .map(value_text)
                        .unwrap_or_default()
                        .trim()
                        .to_owned()
                };
                let rm = cell(4);
                let tgl_reg = cell(6);
                let Some(ymd) = simrs_date_to_ymd(&tgl_reg) else {
                    continue;
                };
                if !wanted.is_empty()
                    && !wanted.iter().any(|(wanted_rm, wanted_ymd)| {
                        *wanted_rm == rm.to_uppercase()
                            && crate::pacs::radiologi::ymd_within_days(wanted_ymd, &ymd, 2)
                    })
                {
                    continue;
                }
                let regno = cell(5);
                let id_pendaftaran = cell(14);
                let nama = cell(1);
                let dokter_pengirim = cell(3);
                let tanggal_reg = format!(
                    "{}-{}-{}",
                    &ymd[0..4],
                    &ymd[4..6],
                    &ymd[6..8]
                );
                let id_pasien = cell(18);
                let selesai = cell(16);
                if id_pendaftaran.is_empty() {
                    continue;
                }
                let html = self
                    .post_radiologi_form(
                        "/radiologi2/transaksiglobal_radiologi",
                        &[("id_pendaftaran", &id_pendaftaran), ("regno", &regno)],
                    )
                    .await?;
                let mut notas: Vec<String> = Vec::new();
                let mut rest = html.as_str();
                while let Some(pos) = rest.find("<option") {
                    let after = &rest[pos..];
                    let Some(rel_end) = after.find('>') else {
                        break;
                    };
                    let tag = &after[..rel_end];
                    if let Some(value_pos) = tag.find("value=\"") {
                        let value_start = value_pos + 7;
                        if let Some(value_end) = tag[value_start..].find('"') {
                            let nota = tag[value_start..value_start + value_end].trim().to_owned();
                            if !nota.is_empty() && !notas.contains(&nota) {
                                notas.push(nota);
                            }
                        }
                    }
                    rest = &after[rel_end + 1..];
                }
                for nota in notas {
                    let mut tform: BTreeMap<String, String> = BTreeMap::new();
                    tform.insert("sEcho".to_owned(), "1".to_owned());
                    tform.insert("iDisplayStart".to_owned(), "0".to_owned());
                    tform.insert("iDisplayLength".to_owned(), "100".to_owned());
                    tform.insert("iColumns".to_owned(), "17".to_owned());
                    tform.insert("sColumns".to_owned(), String::new());
                    tform.insert("sSearch".to_owned(), String::new());
                    tform.insert("bRegex".to_owned(), "false".to_owned());
                    tform.insert("iSortingCols".to_owned(), "0".to_owned());
                    for index in 0..17 {
                        tform.insert(format!("mDataProp_{index}"), index.to_string());
                        tform.insert(format!("sSearch_{index}"), String::new());
                        tform.insert(format!("bRegex_{index}"), "false".to_owned());
                        tform.insert(format!("bSearchable_{index}"), "true".to_owned());
                        tform.insert(format!("bSortable_{index}"), "true".to_owned());
                    }
                    tform.insert("cst_nota".to_owned(), nota.clone());
                    let tindakan_value = self
                        .post_dt_json("/radiologi2/listener_dt_tra_tindakan/", &tform, "tindakan radiologi")
                        .await?;
                    let tindakan_raw = tindakan_value
                        .get("aaData")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    for trow in &tindakan_raw {
                        let Some(cells) = trow.as_array() else {
                            continue;
                        };
                        let cell = |index: usize| -> String {
                            cells
                                .get(index)
                                .map(value_text)
                                .unwrap_or_default()
                                .trim()
                                .to_owned()
                        };
                        let tindakan = cell(5);
                        if tindakan.is_empty() {
                            continue;
                        }
                        rows.push(SimrsRadiologiRow {
                            nama: nama.clone(),
                            rm: rm.clone(),
                            regno: regno.clone(),
                            tanggal_reg: tanggal_reg.clone(),
                            dokter_pengirim: dokter_pengirim.clone(),
                            id_pendaftaran: id_pendaftaran.clone(),
                            id_pasien: id_pasien.clone(),
                            nota: nota.clone(),
                            tanggal_periksa: cell(4),
                            tindakan,
                            radiografer: cell(12),
                            id_tindakan: cell(14),
                            id_mastersuin: cell(15),
                            selesai: if cell(16).is_empty() {
                                selesai.clone()
                            } else {
                                cell(16)
                            },
                        });
                    }
                }
            }
            start += raw_count;
            echo += 1;
            if raw_count == 0 || echo > 50 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }
        Ok(rows)
    }

    async fn fetch_resume_rows(
        &mut self,
        from: &str,
        to: &str,
    ) -> Result<Vec<Value>, BridgeError> {
        let mut rows = Vec::new();
        let mut start = 0usize;
        let mut echo = 1u32;

        loop {
            let mut form: BTreeMap<String, String> = BTreeMap::new();
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            form.insert("iDisplayLength".to_owned(), PAGE_SIZE.to_string());
            form.insert("iColumns".to_owned(), "18".to_owned());
            form.insert("sColumns".to_owned(), String::new());
            form.insert("sSearch".to_owned(), String::new());
            form.insert("bRegex".to_owned(), "false".to_owned());
            form.insert("iSortingCols".to_owned(), "1".to_owned());
            form.insert("iSortCol_0".to_owned(), "9".to_owned());
            form.insert("sSortDir_0".to_owned(), "desc".to_owned());
            for index in 0..18 {
                form.insert(format!("mDataProp_{index}"), index.to_string());
                form.insert(format!("sSearch_{index}"), String::new());
                form.insert(format!("bRegex_{index}"), "false".to_owned());
                form.insert(format!("bSearchable_{index}"), "true".to_owned());
                form.insert(format!("bSortable_{index}"), "true".to_owned());
            }
            form.insert("tglawal".to_owned(), from.to_owned());
            form.insert("tglakhir".to_owned(), to.to_owned());
            form.insert("statusresume".to_owned(), String::new());
            form.insert("id_mastersuin".to_owned(), String::new());
            form.insert("id_eselon".to_owned(), String::new());
            form.insert("cst_id_petugas".to_owned(), String::new());

            let cookie = self.cookie_header();
            let response = client::post(self.url("/e_rekammedik/listener_lap_resume_ranap/"))
                .header("Cookie", cookie)
                .header("X-Requested-With", "XMLHttpRequest")
                .form(&form)
                .timeout(Duration::from_secs(SIMRS_TIMEOUT))
                .await
                .map_err(|error| {
                    BridgeError::new(
                        502,
                        "SIMRS_CONNECTION",
                        format!("Koneksi ke SIMRS gagal: {error}"),
                    )
                })?;

            absorb_cookies(&mut self.cookies, response.headers());
            let status = response.status().as_u16();
            let body = response.text().to_string();
            let value: Value = serde_json::from_str(&body).map_err(|_| {
                BridgeError::new(
                    502,
                    "SIMRS_LOGIN_FAILED",
                    format!(
                        "Respons daftar E-Resume SIMRS bukan JSON (HTTP {status}) â€” periksa login/username/password SIMRS."
                    ),
                )
            })?;

            let total = value
                .get("iTotalDisplayRecords")
                .and_then(Value::as_u64)
                .or_else(|| value.get("iTotalRecords").and_then(Value::as_u64))
                .unwrap_or(0);
            let page = value
                .get("aaData")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let raw_count = page.len();
            rows.extend(page);
            start += raw_count;
            echo += 1;

            if raw_count == 0 || echo > 100 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }

        Ok(rows)
    }

    async fn fetch_resume_detail(&mut self, resume_id: &str) -> Result<String, BridgeError> {
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("id_resume_ranap_tra".to_owned(), resume_id.to_owned());

        let cookie = self.cookie_header();
        let response = client::post(self.url("/e_rekammedik/addtraresume_ranapedit"))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;

        absorb_cookies(&mut self.cookies, response.headers());
        let status = response.status().as_u16();
        let body = response.text().to_string();
        if status >= 400 || body.trim().is_empty() {
            return Err(BridgeError::new(
                502,
                "SIMRS_RESUME_DETAIL",
                format!("Gagal mengambil detail E-Resume SIMRS (HTTP {status})."),
            ));
        }

        Ok(body)
    }

    async fn fetch_kajian_awal_id(
        &mut self,
        from: &str,
        to: &str,
        regno: &str,
    ) -> Result<Option<String>, BridgeError> {
        let mut start = 0usize;
        let mut echo = 1u32;
        loop {
            let mut form: BTreeMap<String, String> = BTreeMap::new();
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            form.insert("iDisplayLength".to_owned(), PAGE_SIZE.to_string());
            form.insert("iColumns".to_owned(), "14".to_owned());
            form.insert("sColumns".to_owned(), String::new());
            form.insert("sSearch".to_owned(), regno.to_owned());
            form.insert("bRegex".to_owned(), "false".to_owned());
            form.insert("iSortingCols".to_owned(), "1".to_owned());
            form.insert("iSortCol_0".to_owned(), "9".to_owned());
            form.insert("sSortDir_0".to_owned(), "desc".to_owned());
            for index in 0..14 {
                form.insert(format!("mDataProp_{index}"), index.to_string());
            }
            form.insert("tglawal".to_owned(), from.to_owned());
            form.insert("tglakhir".to_owned(), to.to_owned());
            form.insert("id_mastersuin".to_owned(), String::new());
            form.insert("id_eselon".to_owned(), String::new());
            form.insert("cst_id_petugas".to_owned(), String::new());

            let cookie = self.cookie_header();
            let response =
                client::post(self.url("/e_rekammedik/listener_lap_resume_kajian_awal/"))
                    .header("Cookie", cookie)
                    .header("X-Requested-With", "XMLHttpRequest")
                    .form(&form)
                    .timeout(Duration::from_secs(SIMRS_TIMEOUT))
                    .await
                    .map_err(|error| {
                        BridgeError::new(
                            502,
                            "SIMRS_CONNECTION",
                            format!("Koneksi ke SIMRS gagal: {error}"),
                        )
                    })?;

            absorb_cookies(&mut self.cookies, response.headers());
            let status = response.status().as_u16();
            let body = response.text().to_string();
            let value: Value = serde_json::from_str(&body).map_err(|_| {
                BridgeError::new(
                    502,
                    "SIMRS_LOGIN_FAILED",
                    format!(
                        "Respons daftar Kajian Awal SIMRS bukan JSON (HTTP {status}) â€” periksa login/username/password SIMRS."
                    ),
                )
            })?;
            let total = value
                .get("iTotalDisplayRecords")
                .and_then(Value::as_u64)
                .or_else(|| value.get("iTotalRecords").and_then(Value::as_u64))
                .unwrap_or(0);
            let page = value
                .get("aaData")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let raw_count = page.len();
            for row in &page {
                let Some(cells) = row.as_array() else {
                    continue;
                };
                let cell = |index: usize| -> String {
                    cells
                        .get(index)
                        .map(value_text)
                        .unwrap_or_default()
                        .trim()
                        .to_owned()
                };
                if cell(1).eq_ignore_ascii_case(regno.trim()) {
                    let id = cell(8);
                    if !id.is_empty() && !id.eq_ignore_ascii_case("null") {
                        return Ok(Some(id));
                    }
                }
            }
            start += raw_count;
            echo += 1;
            if raw_count == 0 || echo > 50 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }
        Ok(None)
    }

    async fn fetch_kajian_awal_pdf(&mut self, id_reguniq: &str) -> Result<Vec<u8>, BridgeError> {
        let url = self.url(&format!(
            "/ermranap/cetak_ranapkajian_pdf/?idranapkajian=0&idreguniq={}",
            crate::pacs::orthanc::encode(id_reguniq.trim())
        ));
        let cookie = self.cookie_header();
        let response = client::get(url)
            .header("Cookie", cookie)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        let status = response.status().as_u16();
        if !response.successful() {
            return Err(BridgeError::new(
                502,
                "SIMRS_KAJIAN_PDF",
                format!("Gagal mengambil PDF Kajian Awal SIMRS (HTTP {status})."),
            ));
        }
        let bytes = response.bytes().to_vec();
        if bytes.is_empty() {
            return Err(BridgeError::new(
                502,
                "SIMRS_KAJIAN_PDF",
                "PDF Kajian Awal dari SIMRS kosong.",
            ));
        }
        Ok(bytes)
    }

    async fn fetch_resume_drugs(
        &mut self,
        id_reguniq: &str,
        jenis: u32,
    ) -> Result<String, BridgeError> {
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("id_reguniq".to_owned(), id_reguniq.to_owned());
        form.insert("jenis".to_owned(), jenis.to_string());
        let cookie = self.cookie_header();
        let response = client::post(self.url("/e_rekammedik/loadlistobat_resume"))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        let status = response.status().as_u16();
        let body = response.text().to_string();
        if status >= 400 || body.trim().is_empty() {
            return Err(BridgeError::new(
                502,
                "SIMRS_RESUME_DRUGS",
                format!("Gagal mengambil daftar obat E-Resume SIMRS (HTTP {status})."),
            ));
        }
        Ok(body)
    }

    async fn registrasi_rows(
        &mut self,
        regno: &str,
        rm: &str,
        from_dmy: &str,
        to_dmy: &str,
    ) -> Result<Vec<SimrsRegistrationRow>, BridgeError> {
        let columns = "no,namapasien,mastersuin,namadokter,rm,regno,tanggalreg,eselon,antrian,daftartelpon,kirimberkas,rujukan,userchange,lastchange,id,kamar,selesai,id_pasien,sep,id_eselon,status_datang,id_rujukinternal,id_mastersuin";
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("sEcho".to_owned(), "1".to_owned());
        form.insert("iDisplayStart".to_owned(), "0".to_owned());
        form.insert("iDisplayLength".to_owned(), "500".to_owned());
        form.insert("iColumns".to_owned(), "23".to_owned());
        form.insert("sColumns".to_owned(), columns.to_owned());
        form.insert("sSearch".to_owned(), String::new());
        form.insert("bRegex".to_owned(), "false".to_owned());
        form.insert("iSortingCols".to_owned(), "1".to_owned());
        form.insert("iSortCol_0".to_owned(), "6".to_owned());
        form.insert("sSortDir_0".to_owned(), "desc".to_owned());
        for index in 0..23 {
            form.insert(format!("mDataProp_{index}"), index.to_string());
            form.insert(format!("sSearch_{index}"), String::new());
            form.insert(format!("bRegex_{index}"), "false".to_owned());
            form.insert(format!("bSearchable_{index}"), "true".to_owned());
            form.insert(format!("bSortable_{index}"), "true".to_owned());
        }
        form.insert("cst_regno_ftp".to_owned(), regno.trim().to_owned());
        form.insert("cst_rm_ftp".to_owned(), rm.trim().to_owned());
        form.insert("cst_tglregawal".to_owned(), from_dmy.trim().to_owned());
        form.insert("cst_tglregakhir".to_owned(), to_dmy.trim().to_owned());
        let cookie = self.cookie_header();
        let response = client::post(self.url("/registrasi_v2/listener_dt_mas_reg"))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        if !response.successful() {
            return Ok(Vec::new());
        }
        let value: Value = serde_json::from_str(&response.text()).unwrap_or(Value::Null);
        let rows = value
            .get("aaData")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut result = Vec::new();
        for row in &rows {
            let Some(item) = SimrsRegistrationRow::from_value(row) else {
                continue;
            };
            if !regno.trim().is_empty() && !item.regno.eq_ignore_ascii_case(regno.trim()) {
                continue;
            }
            if !rm.trim().is_empty() && !item.rm.eq_ignore_ascii_case(rm.trim()) {
                continue;
            }
            result.push(item);
        }
        Ok(result)
    }

    async fn registrasi_patient_id_by_rm(&mut self, rm: &str) -> Result<Option<String>, BridgeError> {
        let columns = "no,rm,nama,jenkel,kecamatan,alamat,ket,alasanhapus,userchange,lastchange,aktif,id_pasien,tgllahir,umur,telp";
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("sEcho".to_owned(), "1".to_owned());
        form.insert("iDisplayStart".to_owned(), "0".to_owned());
        form.insert("iDisplayLength".to_owned(), "50".to_owned());
        form.insert("iColumns".to_owned(), "15".to_owned());
        form.insert("sColumns".to_owned(), columns.to_owned());
        form.insert("sSearch".to_owned(), String::new());
        form.insert("bRegex".to_owned(), "false".to_owned());
        form.insert("iSortingCols".to_owned(), "1".to_owned());
        form.insert("iSortCol_0".to_owned(), "11".to_owned());
        form.insert("sSortDir_0".to_owned(), "desc".to_owned());
        for index in 0..15 {
            form.insert(format!("mDataProp_{index}"), index.to_string());
            form.insert(format!("sSearch_{index}"), String::new());
            form.insert(format!("bRegex_{index}"), "false".to_owned());
            form.insert(format!("bSearchable_{index}"), "true".to_owned());
            form.insert(format!("bSortable_{index}"), "true".to_owned());
        }
        form.insert("cst_rm".to_owned(), rm.trim().to_owned());
        form.insert("cst_nama".to_owned(), String::new());
        form.insert("cst_alamat".to_owned(), String::new());
        form.insert("cst_ktp".to_owned(), String::new());
        form.insert("cst_bpjs".to_owned(), String::new());
        form.insert("cst_passport".to_owned(), String::new());
        form.insert("cst_tgllahir".to_owned(), String::new());
        form.insert("cst_tglinputawal".to_owned(), String::new());
        form.insert("cst_tglinputakhir".to_owned(), String::new());
        let cookie = self.cookie_header();
        let response = client::post(self.url("/registrasi_v2/listener_dt_mas_pasien"))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        if !response.successful() {
            return Ok(None);
        }
        let value: Value = serde_json::from_str(&response.text()).unwrap_or(Value::Null);
        let rows = value
            .get("aaData")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for row in &rows {
            let Some(cells) = row.as_array() else {
                continue;
            };
            let row_rm = cells.get(1).map(value_text).unwrap_or_default();
            if !row_rm.trim().eq_ignore_ascii_case(rm.trim()) {
                continue;
            }
            let id = cells.get(11).map(value_text).unwrap_or_default();
            let id = id.trim();
            if !id.is_empty() && !id.eq_ignore_ascii_case("null") {
                return Ok(Some(id.to_owned()));
            }
        }
        Ok(None)
    }

    async fn registrasi_patient_nik(
        &mut self,
        patient_id: &str,
    ) -> Result<Option<String>, BridgeError> {
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("parent_id".to_owned(), patient_id.trim().to_owned());
        let cookie = self.cookie_header();
        let response = client::post(self.url("/registrasi_v2/addpasienedit"))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        if !response.successful() {
            return Ok(None);
        }
        let body = response.text().to_string();
        Ok(extract_form_value(&body, "ktp").or_else(|| extract_form_value(&body, "nikk")))
    }

    async fn simrs_post_form(
        &mut self,
        path: &str,
        form: &BTreeMap<String, String>,
    ) -> Result<(u16, String), BridgeError> {
        let cookie = self.cookie_header();
        let response = client::post(self.url(path))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        let status = response.status().as_u16();
        Ok((status, response.text().to_string()))
    }

    async fn patient_detail_form(
        &mut self,
        patient_id: &str,
        regno: &str,
        baby_form: bool,
    ) -> Result<SimrsPatientInfo, BridgeError> {
        let path = if baby_form {
            "/registrasi_v2/addpasienedit_bayilahir"
        } else {
            "/registrasi_v2/addpasienedit"
        };
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("parent_id".to_owned(), patient_id.trim().to_owned());
        if baby_form && !regno.trim().is_empty() {
            form.insert("regno".to_owned(), regno.trim().to_owned());
        }
        let (status, body) = self.simrs_post_form(path, &form).await?;
        if status >= 400 || body.trim().is_empty() {
            return Ok(SimrsPatientInfo {
                patient_id: patient_id.trim().to_owned(),
                ..Default::default()
            });
        }
        Ok(parse_simrs_patient_form(patient_id, &body))
    }

    async fn patient_info(
        &mut self,
        patient_id: &str,
        rm: &str,
        regno: &str,
    ) -> Result<(SimrsPatientInfo, Option<SimrsPatientInfo>, bool), BridgeError> {
        let mut patient = self.patient_detail_form(patient_id, regno, false).await?;
        patient.patient_id = patient_id.trim().to_owned();
        if patient.rm.trim().is_empty() {
            patient.rm = rm.trim().to_owned();
        }
        let look_newborn = looks_like_newborn_patient(&patient);
        if look_newborn {
            let baby = self.patient_detail_form(patient_id, regno, true).await?;
            patient = merge_patient_info(patient, baby);
            patient.patient_id = patient_id.trim().to_owned();
            patient.rm = rm.trim().to_owned();
            patient.is_newborn = true;
        }
        let is_newborn = patient.is_newborn || looks_like_newborn_patient(&patient);
        patient.is_newborn = is_newborn;
        self.resolve_patient_regions(&mut patient).await;

        if is_newborn {
            if patient.nama_ibu.trim().is_empty() {
                patient.nama_ibu = extract_mother_name(&patient.nama);
            }
            let mother = self.find_mother(&patient).await?;
            if let Some(mother) = &mother {
                if patient.alamat.trim().is_empty() {
                    patient.alamat = mother.alamat.clone();
                }
                if patient.kodepos.trim().is_empty() {
                    patient.kodepos = mother.kodepos.clone();
                }
                if patient.provinsi.trim().is_empty() {
                    patient.provinsi = mother.provinsi.clone();
                }
                if patient.kabupaten.trim().is_empty() {
                    patient.kabupaten = mother.kabupaten.clone();
                }
                if patient.kecamatan.trim().is_empty() {
                    patient.kecamatan = mother.kecamatan.clone();
                }
                if patient.kelurahan.trim().is_empty() {
                    patient.kelurahan = mother.kelurahan.clone();
                }
                if patient.provinsi_nama.trim().is_empty() {
                    patient.provinsi_nama = mother.provinsi_nama.clone();
                }
                if patient.kabupaten_nama.trim().is_empty() {
                    patient.kabupaten_nama = mother.kabupaten_nama.clone();
                }
                if patient.kecamatan_nama.trim().is_empty() {
                    patient.kecamatan_nama = mother.kecamatan_nama.clone();
                }
                if patient.kelurahan_nama.trim().is_empty() {
                    patient.kelurahan_nama = mother.kelurahan_nama.clone();
                }
            }
            return Ok((patient, mother, true));
        }
        Ok((patient, None, false))
    }

    async fn registrasi_search_name(
        &mut self,
        name: &str,
    ) -> Result<Vec<SimrsPatientCandidate>, BridgeError> {
        if name.trim().is_empty() {
            return Ok(Vec::new());
        }
        let columns = "no,rm,nama,jenkel,kecamatan,alamat,ket,alasanhapus,userchange,lastchange,aktif,id_pasien,tgllahir,umur,telp";
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("sEcho".to_owned(), "1".to_owned());
        form.insert("iDisplayStart".to_owned(), "0".to_owned());
        form.insert("iDisplayLength".to_owned(), "100".to_owned());
        form.insert("iColumns".to_owned(), "15".to_owned());
        form.insert("sColumns".to_owned(), columns.to_owned());
        form.insert("sSearch".to_owned(), String::new());
        form.insert("bRegex".to_owned(), "false".to_owned());
        form.insert("iSortingCols".to_owned(), "1".to_owned());
        form.insert("iSortCol_0".to_owned(), "11".to_owned());
        form.insert("sSortDir_0".to_owned(), "desc".to_owned());
        for index in 0..15 {
            form.insert(format!("mDataProp_{index}"), index.to_string());
            form.insert(format!("sSearch_{index}"), String::new());
            form.insert(format!("bRegex_{index}"), "false".to_owned());
            form.insert(format!("bSearchable_{index}"), "true".to_owned());
            form.insert(format!("bSortable_{index}"), "true".to_owned());
        }
        form.insert("cst_rm".to_owned(), String::new());
        form.insert("cst_nama".to_owned(), name.trim().to_owned());
        form.insert("cst_alamat".to_owned(), String::new());
        form.insert("cst_ktp".to_owned(), String::new());
        form.insert("cst_bpjs".to_owned(), String::new());
        form.insert("cst_passport".to_owned(), String::new());
        form.insert("cst_tgllahir".to_owned(), String::new());
        form.insert("cst_tglinputawal".to_owned(), String::new());
        form.insert("cst_tglinputakhir".to_owned(), String::new());
        let (status, body) = self
            .simrs_post_form("/registrasi_v2/listener_dt_mas_pasien", &form)
            .await?;
        if status >= 400 {
            return Ok(Vec::new());
        }
        let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let rows = value
            .get("aaData")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut result = Vec::new();
        for row in rows {
            let Some(cells) = row.as_array() else {
                continue;
            };
            let cell = |index: usize| -> String {
                cells
                    .get(index)
                    .map(value_text)
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            };
            let id_pasien = cell(11);
            if id_pasien.is_empty() || id_pasien.eq_ignore_ascii_case("null") {
                continue;
            }
            let aktif = cell(10).to_ascii_lowercase();
            if matches!(aktif.as_str(), "0" | "tidak" | "nonaktif" | "hapus") {
                continue;
            }
            result.push(SimrsPatientCandidate {
                id_pasien,
                rm: cell(1),
                nama: cell(2),
                jenis_kelamin: cell(3),
                tgl_lahir: cell(12),
            });
        }
        Ok(result)
    }

    async fn find_mother(
        &mut self,
        baby: &SimrsPatientInfo,
    ) -> Result<Option<SimrsPatientInfo>, BridgeError> {
        let mut queries: Vec<String> = Vec::new();
        if !baby.nama_ibu.trim().is_empty() {
            queries.push(baby.nama_ibu.trim().to_owned());
        }
        let core = baby_core_name(&baby.nama);
        if !core.is_empty() && !queries.iter().any(|item| item.eq_ignore_ascii_case(&core)) {
            queries.push(core);
        }
        for query in queries {
            let candidates = self.registrasi_search_name(&query).await?;
            let mut best: Option<SimrsPatientInfo> = None;
            for candidate in candidates.into_iter().take(25) {
                if !candidate.jenis_kelamin.trim().is_empty()
                    && !is_female_gender(&candidate.jenis_kelamin)
                {
                    continue;
                }
                let mut info = self
                    .patient_detail_form(&candidate.id_pasien, &candidate.rm, false)
                    .await?;
                info.patient_id = candidate.id_pasien.clone();
                if info.rm.trim().is_empty() {
                    info.rm = candidate.rm.clone();
                }
                if info.nama.trim().is_empty() {
                    info.nama = candidate.nama.clone();
                }
                if info.jenis_kelamin.trim().is_empty() {
                    info.jenis_kelamin = candidate.jenis_kelamin.clone();
                }
                if info.tgl_lahir.trim().is_empty() {
                    info.tgl_lahir = candidate.tgl_lahir.clone();
                }
                let nik = crate::pacs::patient_resolver::canonical_nik(&info.nik);
                if !crate::pacs::patient_resolver::valid_nik(&nik) {
                    continue;
                }
                if !candidate_older_than(&info.tgl_lahir, &baby.tgl_lahir) {
                    continue;
                }
                let same_kk = !baby.kk.trim().is_empty()
                    && crate::pacs::patient_resolver::canonical_nik(&info.kk)
                        == crate::pacs::patient_resolver::canonical_nik(&baby.kk);
                if same_kk {
                    self.resolve_patient_regions(&mut info).await;
                    return Ok(Some(info));
                }
                if best.is_none() {
                    best = Some(info);
                }
            }
            if let Some(mut mother) = best {
                self.resolve_patient_regions(&mut mother).await;
                return Ok(Some(mother));
            }
        }
        Ok(None)
    }

    async fn resolve_patient_regions(&mut self, info: &mut SimrsPatientInfo) {
        let prov_code = normalize_region_code(&info.provinsi, 2);
        if prov_code.is_empty() && !info.provinsi_nama.trim().is_empty() {
            if let Some(code) = self
                .resolve_region_option(
                    "/satusehat/serverside_provinsi",
                    &info.provinsi_nama,
                    &[],
                    &info.provinsi_nama,
                )
                .await
            {
                info.provinsi = code;
            }
        } else {
            info.provinsi = prov_code;
        }

        let kab_code = normalize_region_code(&info.kabupaten, 4);
        if kab_code.is_empty() && !info.kabupaten_nama.trim().is_empty() {
            let prov = info.provinsi.clone();
            if let Some(code) = self
                .resolve_region_option(
                    "/satusehat/serverside_kabkota",
                    &info.kabupaten_nama,
                    &[("prov", &prov)],
                    &info.kabupaten_nama,
                )
                .await
            {
                info.kabupaten = code;
            }
        } else {
            info.kabupaten = kab_code;
        }

        let kec_code = normalize_region_code(&info.kecamatan, 6);
        if kec_code.is_empty() && !info.kecamatan_nama.trim().is_empty() {
            let kab = info.kabupaten.clone();
            if let Some(code) = self
                .resolve_region_option(
                    "/satusehat/serverside_kecamatan",
                    &info.kecamatan_nama,
                    &[("kabkota", &kab)],
                    &info.kecamatan_nama,
                )
                .await
            {
                info.kecamatan = code;
            }
        } else {
            info.kecamatan = kec_code;
        }

        let desa_code = normalize_region_code(&info.kelurahan, 10);
        if desa_code.is_empty() && !info.kelurahan_nama.trim().is_empty() {
            let kec = info.kecamatan.clone();
            if let Some(code) = self
                .resolve_region_option(
                    "/satusehat/serverside_desa",
                    &info.kelurahan_nama,
                    &[("kecamatan", &kec)],
                    &info.kelurahan_nama,
                )
                .await
            {
                info.kelurahan = code;
            }
        } else {
            info.kelurahan = desa_code;
        }
    }

    async fn resolve_region_option(
        &mut self,
        path: &str,
        query: &str,
        extra: &[(&str, &String)],
        wanted: &str,
    ) -> Option<String> {
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("q".to_owned(), query.trim().to_owned());
        form.insert("term".to_owned(), query.trim().to_owned());
        for (key, value) in extra {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                continue;
            }
            form.insert((*key).to_owned(), trimmed.to_owned());
            match *key {
                "prov" => {
                    form.insert("provinsi".to_owned(), trimmed.to_owned());
                }
                "kabkota" => {
                    form.insert("kabupaten".to_owned(), trimmed.to_owned());
                }
                _ => {}
            }
        }
        let (status, body) = self.simrs_post_form(path, &form).await.ok()?;
        if status >= 400 || body.trim().is_empty() {
            return None;
        }
        let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let options = region_options(&value);
        let wanted_upper = wanted.trim().to_uppercase();
        let chosen = options
            .iter()
            .find(|(_, text)| text.trim().eq_ignore_ascii_case(wanted.trim()))
            .or_else(|| {
                options
                    .iter()
                    .find(|(_, text)| text.trim().to_uppercase().contains(&wanted_upper))
            })
            .or_else(|| options.first())?;
        let code = digits_only_text(&chosen.0);
        if code.is_empty() || code == "0" {
            None
        } else {
            Some(code)
        }
    }

    async fn master_karyawan_nik(&mut self, name: &str) -> Result<Option<String>, BridgeError> {
        let columns = "no,nik,nama,kode,unit,jabatan,jenkel,tgl_masuk,kota,id_maskar,rm,card,status_karyawan,agama,userchange,lastchange,datecreated";
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("sEcho".to_owned(), "1".to_owned());
        form.insert("iDisplayStart".to_owned(), "0".to_owned());
        form.insert("iDisplayLength".to_owned(), "50".to_owned());
        form.insert("iColumns".to_owned(), "17".to_owned());
        form.insert("sColumns".to_owned(), columns.to_owned());
        form.insert("sSearch".to_owned(), name.trim().to_owned());
        form.insert("bRegex".to_owned(), "false".to_owned());
        form.insert("iSortingCols".to_owned(), "1".to_owned());
        form.insert("iSortCol_0".to_owned(), "9".to_owned());
        form.insert("sSortDir_0".to_owned(), "desc".to_owned());
        form.insert("id_mastersuin".to_owned(), String::new());
        form.insert("id_masterbago".to_owned(), String::new());
        form.insert("id_statuskaryawan".to_owned(), "1".to_owned());
        form.insert("id_masterstakar".to_owned(), String::new());
        form.insert("id_masterjata".to_owned(), String::new());
        for index in 0..17 {
            form.insert(format!("mDataProp_{index}"), index.to_string());
            form.insert(format!("sSearch_{index}"), String::new());
            form.insert(format!("bRegex_{index}"), "false".to_owned());
            form.insert(format!("bSearchable_{index}"), "true".to_owned());
            form.insert(format!("bSortable_{index}"), "true".to_owned());
        }
        let cookie = self.cookie_header();
        let response = client::post(self.url("/personalia_new/listener_dt_mas_karyawan"))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        if !response.successful() {
            return Ok(None);
        }
        let value: Value = serde_json::from_str(&response.text()).unwrap_or(Value::Null);
        let rows = value
            .get("aaData")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let target = doctor_name_key(name);
        let mut chosen: Option<(i32, String)> = None;
        for row in &rows {
            let Some(cells) = row.as_array() else {
                continue;
            };
            let row_name = cells.get(2).map(value_text).unwrap_or_default();
            let id_maskar = cells.get(9).map(value_text).unwrap_or_default();
            let id_maskar = id_maskar.trim();
            if id_maskar.is_empty() || id_maskar.eq_ignore_ascii_case("null") {
                continue;
            }
            let score = doctor_name_score(&target, &doctor_name_key(&row_name));
            if score > 0 && chosen.as_ref().map(|(best, _)| score > *best).unwrap_or(true) {
                chosen = Some((score, id_maskar.to_owned()));
            }
        }
        let Some((_, id_maskar)) = chosen else {
            return Ok(None);
        };
        let mut detail_form: BTreeMap<String, String> = BTreeMap::new();
        detail_form.insert("id_maskar".to_owned(), id_maskar);
        let cookie = self.cookie_header();
        let detail = client::post(self.url("/personalia_new/ambil_data_karyawan"))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&detail_form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, detail.headers());
        if !detail.successful() {
            return Ok(None);
        }
        let Ok(detail_value) = serde_json::from_str::<Value>(&detail.text()) else {
            return Ok(None);
        };
        Ok(find_nik_value(&detail_value))
    }

    async fn rm_digital_patient_id(&mut self, rm: &str) -> Result<Option<String>, BridgeError> {
        let mut form: BTreeMap<String, String> = BTreeMap::new();
        form.insert("sEcho".to_owned(), "1".to_owned());
        form.insert("iDisplayStart".to_owned(), "0".to_owned());
        form.insert("iDisplayLength".to_owned(), "50".to_owned());
        form.insert(
            "sColumns".to_owned(),
            "no,rm,nama,jenkel,kecamatan,alamat,ket,alasanhapus,userchange,lastchange,aktif,id_pasien,tgllahir,umur".to_owned(),
        );
        form.insert("sSearch".to_owned(), String::new());
        form.insert("iSortingCols".to_owned(), "1".to_owned());
        form.insert("iSortCol_0".to_owned(), "11".to_owned());
        form.insert("sSortDir_0".to_owned(), "desc".to_owned());
        for index in 0..14 {
            form.insert(format!("mDataProp_{index}"), index.to_string());
            form.insert(format!("sSearch_{index}"), String::new());
            form.insert(format!("bRegex_{index}"), "false".to_owned());
            form.insert(format!("bSearchable_{index}"), "true".to_owned());
            form.insert(format!("bSortable_{index}"), "true".to_owned());
        }
        form.insert("cst_rm".to_owned(), rm.trim().to_owned());
        form.insert("cst_nama".to_owned(), String::new());
        form.insert("cst_alamat".to_owned(), String::new());
        form.insert("cst_tgllahir".to_owned(), String::new());
        form.insert("cst_hariini".to_owned(), String::new());
        let cookie = self.cookie_header();
        let response = client::post(self.url("/rm_digital/listener_dt_mas_pasien"))
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .form(&form)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        if !response.successful() {
            return Ok(None);
        }
        let value: Value = serde_json::from_str(&response.text()).unwrap_or(Value::Null);
        let rows = value
            .get("aaData")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let target = rm.trim();
        for row in rows {
            let Some(cells) = row.as_array() else {
                continue;
            };
            let row_rm = cells.get(1).map(value_text).unwrap_or_default();
            if !row_rm.trim().eq_ignore_ascii_case(target) {
                continue;
            }
            let id = cells.get(11).map(value_text).unwrap_or_default();
            if !id.trim().is_empty() && !id.trim().eq_ignore_ascii_case("null") {
                return Ok(Some(id.trim().to_owned()));
            }
        }
        Ok(None)
    }

    async fn rm_digital_drug_rows(
        &mut self,
        regno: &str,
        id_pasien: &str,
    ) -> Result<Vec<SimrsRmDrugRow>, BridgeError> {
        let mut rows = Vec::new();
        let mut start = 0usize;
        let mut echo = 1u32;
        loop {
            let mut form: BTreeMap<String, String> = BTreeMap::new();
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            form.insert("iDisplayLength".to_owned(), "1000".to_owned());
            form.insert(
                "sColumns".to_owned(),
                "no,farmasi,dokter,tanggal,nota,obatberi,dosis,qty,sortdt,grup,racikan".to_owned(),
            );
            form.insert("sSearch".to_owned(), String::new());
            form.insert("iSortingCols".to_owned(), "0".to_owned());
            for index in 0..11 {
                form.insert(format!("mDataProp_{index}"), index.to_string());
                form.insert(format!("sSearch_{index}"), String::new());
                form.insert(format!("bRegex_{index}"), "false".to_owned());
                form.insert(format!("bSearchable_{index}"), "true".to_owned());
                form.insert(format!("bSortable_{index}"), "true".to_owned());
            }
            form.insert("cst_id_kunjungan".to_owned(), regno.trim().to_owned());
            form.insert("cst_id_pasien".to_owned(), id_pasien.trim().to_owned());
            let cookie = self.cookie_header();
            let response = client::post(self.url("/rm_digital/listener_dt_tra_resep/"))
                .header("Cookie", cookie)
                .header("X-Requested-With", "XMLHttpRequest")
                .form(&form)
                .timeout(Duration::from_secs(SIMRS_TIMEOUT))
                .await
                .map_err(|error| {
                    BridgeError::new(
                        502,
                        "SIMRS_CONNECTION",
                        format!("Koneksi ke SIMRS gagal: {error}"),
                    )
                })?;
            absorb_cookies(&mut self.cookies, response.headers());
            if !response.successful() {
                return Err(BridgeError::new(
                    502,
                    "SIMRS_RM_DIGITAL",
                    format!("Gagal mengambil riwayat obat RM Digital (HTTP {}).", response.status()),
                ));
            }
            let value: Value =
                serde_json::from_str(&response.text()).unwrap_or(Value::Null);
            let total = value
                .get("iTotalDisplayRecords")
                .and_then(value_u64)
                .unwrap_or(0);
            let page = value
                .get("aaData")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let raw_count = page.len();
            for row in &page {
                let Some(cells) = row.as_array() else {
                    continue;
                };
                let cell = |index: usize| -> String {
                    cells
                        .get(index)
                        .map(value_text)
                        .unwrap_or_default()
                        .trim()
                        .to_owned()
                };
                let obat_raw = cell(5);
                if obat_raw.is_empty()
                    || obat_raw.to_uppercase().contains("MEDICAL DEVICES")
                    || obat_raw.to_uppercase().contains("ALAT KESEHATAN")
                {
                    continue;
                }
                let obat = clean_rm_drug_name(&obat_raw);
                if obat.is_empty() {
                    continue;
                }
                rows.push(SimrsRmDrugRow {
                    tanggal: batch_date_ymd(&cell(3)),
                    nota: cell(4),
                    obat,
                    dosis: cell(6),
                    qty: cell(7),
                    farmasi: cell(1),
                    dokter: cell(2),
                });
            }
            start += raw_count;
            echo += 1;
            if raw_count == 0 || echo > 100 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }
        Ok(rows)
    }

    async fn farmalkes_id(&mut self, name: &str) -> Result<Option<String>, BridgeError> {
        let url = self.url(&format!(
            "/farmasiorderreport/serverside_spfarmalkes?q={}",
            crate::pacs::orthanc::encode(name.trim())
        ));
        let cookie = self.cookie_header();
        let response = client::get(url)
            .header("Cookie", cookie)
            .header("X-Requested-With", "XMLHttpRequest")
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        if !response.successful() {
            return Ok(None);
        }
        let Ok(value) = serde_json::from_str::<Value>(&response.text()) else {
            return Ok(None);
        };
        let target = normalize_batch_name(name);
        let Some(items) = value.as_array() else {
            return Ok(None);
        };
        for item in items {
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .map(normalize_batch_name)
                .unwrap_or_default();
            if text == target {
                if let Some(id) = item.get("id").map(value_text) {
                    let id = id.trim().to_owned();
                    if !id.is_empty() {
                        return Ok(Some(id));
                    }
                }
            }
        }
        Ok(None)
    }

    async fn fetch_farmasi_ed(
        &mut self,
        farmalkes_id: &str,
        from_dmy: &str,
        to_dmy: &str,
    ) -> Result<Vec<SimrsBatchRow>, BridgeError> {
        let mut rows = Vec::new();
        let mut start = 0usize;
        let mut echo = 1u32;
        loop {
            let mut form: BTreeMap<String, String> = BTreeMap::new();
            form.insert("sEcho".to_owned(), echo.to_string());
            form.insert("iDisplayStart".to_owned(), start.to_string());
            form.insert("iDisplayLength".to_owned(), "500".to_owned());
            form.insert(
                "sColumns".to_owned(),
                "no,obat,batch,jumlah,ED,pbf,no_faktur,tgl_faktur,ID".to_owned(),
            );
            form.insert("sSearch".to_owned(), String::new());
            form.insert("iSortingCols".to_owned(), "1".to_owned());
            form.insert("iSortCol_0".to_owned(), "1".to_owned());
            form.insert("sSortDir_0".to_owned(), "asc".to_owned());
            for index in 0..9 {
                form.insert(format!("mDataProp_{index}"), index.to_string());
                form.insert(format!("sSearch_{index}"), String::new());
                form.insert(format!("bRegex_{index}"), "false".to_owned());
                form.insert(format!("bSearchable_{index}"), "true".to_owned());
                form.insert(format!("bSortable_{index}"), "true".to_owned());
            }
            form.insert("cst_tglawal".to_owned(), from_dmy.to_owned());
            form.insert("cst_tglakhir".to_owned(), to_dmy.to_owned());
            form.insert("cst_id_pbf".to_owned(), String::new());
            form.insert("cst_id_farmalkes".to_owned(), farmalkes_id.to_owned());
            form.insert("cst_tanggal".to_owned(), "TF".to_owned());

            let cookie = self.cookie_header();
            let response =
                client::post(self.url("/farmasiorderreport/listener_dt_report_ed/"))
                    .header("Cookie", cookie)
                    .header("X-Requested-With", "XMLHttpRequest")
                    .form(&form)
                    .timeout(Duration::from_secs(SIMRS_TIMEOUT))
                    .await
                    .map_err(|error| {
                        BridgeError::new(
                            502,
                            "SIMRS_CONNECTION",
                            format!("Koneksi ke SIMRS gagal: {error}"),
                        )
                    })?;
            absorb_cookies(&mut self.cookies, response.headers());
            let status = response.status().as_u16();
            let body = response.text().to_string();
            let value: Value = serde_json::from_str(&body).map_err(|_| {
                BridgeError::new(
                    502,
                    "SIMRS_BATCH_PARSE",
                    format!(
                        "Respons laporan batch farmasi SIMRS bukan JSON (HTTP {status})."
                    ),
                )
            })?;
            let total = value
                .get("iTotalDisplayRecords")
                .and_then(value_u64)
                .unwrap_or(0);
            let page = value
                .get("aaData")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let raw_count = page.len();
            for row in &page {
                let Some(cells) = row.as_array() else {
                    continue;
                };
                let cell = |index: usize| -> String {
                    cells
                        .get(index)
                        .map(value_text)
                        .unwrap_or_default()
                        .trim()
                        .to_owned()
                };
                let nama = cell(1);
                if nama.is_empty() {
                    continue;
                }
                rows.push(SimrsBatchRow {
                    nama,
                    batch: cell(2),
                    jumlah: cell(3),
                    ed: batch_date_ymd(&cell(4)),
                    pbf: cell(5),
                    no_faktur: cell(6),
                    tgl_faktur: batch_date_ymd(&cell(7)),
                });
            }
            start += raw_count;
            echo += 1;
            if raw_count == 0 || echo > 100 {
                break;
            }
            if total > 0 && start as u64 >= total {
                break;
            }
        }
        Ok(rows)
    }

    async fn fetch_pengeluaran_vaksin(
        &mut self,
        from: &str,
        to: &str,
    ) -> Result<Vec<u8>, BridgeError> {
        let ta = from.trim().replace('/', "asl");
        let tb = to.trim().replace('/', "asl");
        let url = self.url(&format!(
            "/apotekreport/export_pengeluaranvaksin?ta={}&tb={}",
            crate::pacs::orthanc::encode(&ta),
            crate::pacs::orthanc::encode(&tb)
        ));
        let cookie = self.cookie_header();
        let response = client::get(url)
            .header("Cookie", cookie)
            .timeout(Duration::from_secs(SIMRS_TIMEOUT))
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SIMRS_CONNECTION",
                    format!("Koneksi ke SIMRS gagal: {error}"),
                )
            })?;
        absorb_cookies(&mut self.cookies, response.headers());
        let status = response.status().as_u16();
        if !response.successful() {
            return Err(BridgeError::new(
                502,
                "SIMRS_VAKSIN_EXPORT",
                format!("Gagal mengambil laporan pengeluaran vaksin SIMRS (HTTP {status})."),
            ));
        }
        let bytes = response.bytes().to_vec();
        if bytes.len() < 4 || &bytes[0..2] != b"PK" {
            return Err(BridgeError::new(
                502,
                "SIMRS_VAKSIN_EXPORT",
                "Respons laporan pengeluaran vaksin SIMRS bukan file XLSX (periksa sesi login/password).",
            ));
        }
        Ok(bytes)
    }

    fn cookie_header(&self) -> String {
        self.cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

pub(crate) struct SatusehatApi {
    client_id: String,
    client_secret: String,
}

struct CachedSatusehatToken {
    token: String,
    expires_at: Instant,
}

fn satusehat_token_cache() -> &'static Mutex<HashMap<String, CachedSatusehatToken>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedSatusehatToken>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn satusehat_cached_token(client_id: &str) -> Option<String> {
    let mut guard = satusehat_token_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let now = Instant::now();
    guard.retain(|_, entry| entry.expires_at > now);
    guard.get(client_id).map(|entry| entry.token.clone())
}

fn satusehat_store_token(client_id: &str, token: &str, expires_in: Option<u64>) {
    let ttl = expires_in
        .unwrap_or(1800)
        .saturating_sub(60)
        .clamp(60, 1800);
    let mut guard = satusehat_token_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    guard.insert(
        client_id.to_owned(),
        CachedSatusehatToken {
            token: token.to_owned(),
            expires_at: Instant::now() + Duration::from_secs(ttl),
        },
    );
}

impl SatusehatApi {
    pub(crate) fn from_config(config: &SatusehatConfig) -> Option<Self> {
        if config.client_id.trim().is_empty() || config.client_secret.trim().is_empty() {
            return None;
        }
        Some(Self {
            client_id: config.client_id.trim().to_owned(),
            client_secret: config.client_secret.trim().to_owned(),
        })
    }

    pub(crate) async fn token(&self) -> Result<String, BridgeError> {
        if let Some(token) = satusehat_cached_token(self.client_id.trim()) {
            return Ok(token);
        }
        let body = format!(
            "client_id={}&client_secret={}",
            crate::pacs::orthanc::encode(self.client_id.trim()),
            crate::pacs::orthanc::encode(self.client_secret.trim())
        );
        let url = format!(
            "{SATUSEHAT_API_BASE}/oauth2/v1/accesstoken?grant_type=client_credentials"
        );
        let headers = vec![
            (
                "Content-Type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            ),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let response = crate::pacs::ss_http::request(
            "POST",
            &url,
            &headers,
            Some(&body),
            SIMRS_TIMEOUT,
        )
        .await
        .map_err(|error| {
            BridgeError::new(
                502,
                "SATUSEHAT_CONNECTION",
                format!("Koneksi ke API SatuSehat gagal: {error}"),
            )
        })?;

        if !(200..300).contains(&response.status) {
            return Err(BridgeError::new(
                502,
                "SATUSEHAT_AUTH_FAILED",
                format!(
                    "Autentikasi API SatuSehat gagal (HTTP {}).",
                    response.status
                ),
            ));
        }

        let value: Value = serde_json::from_str(&response.body).map_err(|error| {
            BridgeError::new(
                502,
                "SATUSEHAT_API_ERROR",
                format!("Respons token SatuSehat tidak valid: {error}"),
            )
        })?;
        let token = value
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                BridgeError::new(
                    502,
                    "SATUSEHAT_AUTH_FAILED",
                    "API SatuSehat tidak mengembalikan access_token.",
                )
            })?;
        let expires_in = value.get("expires_in").and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse::<u64>().ok()))
        });
        satusehat_store_token(self.client_id.trim(), &token, expires_in);
        Ok(token)
    }

    async fn service_request_exists(
        &self,
        token: &str,
        accession: &str,
    ) -> Result<bool, BridgeError> {
        let url = format!(
            "{SATUSEHAT_API_BASE}/fhir-r4/v1/ServiceRequest?identifier={}",
            crate::pacs::orthanc::encode(accession.trim())
        );
        let headers = vec![
            (
                "Authorization".to_owned(),
                format!("Bearer {token}"),
            ),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let response =
            crate::pacs::ss_http::request("GET", &url, &headers, None, SIMRS_TIMEOUT)
                .await
                .map_err(|error| {
                    BridgeError::new(
                        502,
                        "SATUSEHAT_CONNECTION",
                        format!("Koneksi ke API SatuSehat gagal: {error}"),
                    )
                })?;

        if !(200..300).contains(&response.status) {
            return Err(BridgeError::new(
                502,
                "SATUSEHAT_API_ERROR",
                format!(
                    "Cek ServiceRequest SatuSehat gagal (HTTP {}).",
                    response.status
                ),
            ));
        }

        let value: Value = serde_json::from_str(&response.body).map_err(|error| {
            BridgeError::new(
                502,
                "SATUSEHAT_API_ERROR",
                format!("Respons ServiceRequest SatuSehat tidak valid: {error}"),
            )
        })?;
        let total = value.get("total").and_then(Value::as_u64).unwrap_or(0);
        let has_entry = value
            .get("entry")
            .and_then(Value::as_array)
            .map(|items| !items.is_empty())
            .unwrap_or(false);

        Ok(total > 0 || has_entry)
    }
}

fn absorb_cookies(cookies: &mut BTreeMap<String, String>, headers: &HeaderMap) {
    for value in headers.get_all("set-cookie") {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for part in text.split(',') {
            let first = part.split(';').next().unwrap_or("").trim();
            let Some((name, cookie_value)) = first.split_once('=') else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() || !name.chars().all(is_cookie_name_char) {
                continue;
            }
            cookies.insert(name.to_owned(), cookie_value.trim().to_owned());
        }
    }
}

fn is_cookie_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn host_of(url: &str) -> String {
    let without_scheme = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    without_scheme
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_owned()
}

pub(crate) fn date_window(days: u32) -> (String, String) {
    let (year, month, day, _, _, _) = audit::local_parts();
    let (sy, sm, sd) = subtract_days(year, month, day, days.saturating_sub(1));

    (
        format!("{sd:02}/{sm:02}/{sy:04}"),
        format!("{day:02}/{month:02}/{year:04}"),
    )
}

fn subtract_days(mut year: i32, mut month: u32, mut day: u32, count: u32) -> (i32, u32, u32) {
    for _ in 0..count {
        if day > 1 {
            day -= 1;
            continue;
        }
        if month == 1 {
            year -= 1;
            month = 12;
        } else {
            month -= 1;
        }
        day = days_in_month(year, month);
    }
    (year, month, day)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
        _ => 31,
    }
}

fn simrs_date_to_ymd(value: &str) -> Option<String> {
    let mut parts = value.trim().split('/');
    let day = parts.next()?.trim().parse::<u32>().ok()?;
    let month = parts.next()?.trim().parse::<u32>().ok()?;
    let year = parts.next()?.trim().parse::<i32>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(format!("{year:04}{month:02}{day:02}"))
}

fn value_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

fn text(value: Option<&Value>) -> String {
    value.map(value_text).unwrap_or_default().trim().to_owned()
}

fn text_of_map(map: Option<&Value>, key: &str) -> String {
    map.and_then(|value| value.get(key))
        .map(value_text)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn result_row(candidate: &Candidate, action: &str, reason: &str, message: &str) -> Value {
    json!({
        "study_id": candidate.study_id,
        "accession_number": candidate.accession_number,
        "rm": candidate.rm,
        "patient_name": candidate.patient_name,
        "encounter_id": candidate.encounter_id,
        "study_date": candidate.study_date,
        "action": action,
        "reason": reason,
        "message": message,
    })
}

fn read_sent_state() -> Map<String, Value> {
    let path = paths::satusehat_state_file();
    let Some(raw) = std::fs::read_to_string(&path).ok() else {
        return Map::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return Map::new();
    };
    match value {
        Value::Object(map) => match map.get("sent") {
            Some(Value::Object(sent)) => sent.clone(),
            _ => map,
        },
        _ => Map::new(),
    }
}

fn save_sent_state(state: &Map<String, Value>) -> Result<(), BridgeError> {
    let path = paths::satusehat_state_file();
    paths::ensure_parent(&path);
    let payload = json!({
        "updated_at": audit::now_rfc3339(),
        "sent": Value::Object(state.clone()),
    });
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|error| BridgeError::internal(format!("Gagal encode state SatuSehat: {error}")))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
        BridgeError::internal("Tidak bisa menulis state SatuSehat (cek izin folder data/)")
    })?;
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&path);
        std::fs::rename(&tmp, &path).map_err(|_| {
            BridgeError::internal("Tidak bisa menyimpan state SatuSehat")
        })?;
    }
    Ok(())
}

fn mark_sent(state: &mut Map<String, Value>, candidate: &Candidate) {
    let mut entry = Map::new();
    entry.insert(
        "accession_number".to_owned(),
        Value::String(candidate.accession_number.clone()),
    );
    entry.insert(
        "encounter_id".to_owned(),
        Value::String(candidate.encounter_id.clone()),
    );
    entry.insert("rm".to_owned(), Value::String(candidate.rm.clone()));
    entry.insert("regno".to_owned(), Value::String(candidate.regno.clone()));
    entry.insert(
        "patient_name".to_owned(),
        Value::String(candidate.patient_name.clone()),
    );
    entry.insert(
        "study_date".to_owned(),
        Value::String(candidate.study_date.clone()),
    );
    entry.insert("sent_at".to_owned(), Value::String(audit::now_rfc3339()));
    state.insert(candidate.study_id.clone(), Value::Object(entry));
}

fn is_transient_store_error(error: &BridgeError) -> bool {
    if error.code != "ORTHANC_STORE_FAILED" {
        return false;
    }
    let message = error.message.to_lowercase();
    message.contains("network protocol")
        || message.contains("reject")
        || message.contains("timeout")
        || message.contains("connection")
        || message.contains("eof")
}

fn job_failed_instances(job: &Value) -> usize {
    let mut total = 0usize;
    let Some(details) = job
        .get("Content")
        .and_then(|content| content.get("Details"))
        .and_then(Value::as_array)
    else {
        return 0;
    };
    for detail in details {
        if let Some(items) = detail.get("FailedInstances").and_then(Value::as_array) {
            total += items.len();
        }
        if let Some(count) = detail.get("FailedInstancesCount").and_then(Value::as_u64) {
            total += count as usize;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use laravel::http::{HeaderMap, HeaderValue};

    #[test]
    fn parses_simrs_date_to_ymd() {
        assert_eq!(simrs_date_to_ymd("07/12/2026"), Some("20261207".to_owned()));
        assert_eq!(simrs_date_to_ymd(" 1/2/2026 "), Some("20260201".to_owned()));
        assert_eq!(simrs_date_to_ymd("2026-12-07"), None);
        assert_eq!(simrs_date_to_ymd("07/13/2026"), None);
    }

    #[test]
    fn subtract_days_handles_month_and_leap_year() {
        assert_eq!(subtract_days(2026, 3, 1, 1), (2026, 2, 28));
        assert_eq!(subtract_days(2024, 3, 1, 1), (2024, 2, 29));
        assert_eq!(subtract_days(2026, 1, 1, 1), (2025, 12, 31));
        assert_eq!(subtract_days(2026, 12, 15, 6), (2026, 12, 9));
    }

    #[test]
    fn only_rows_with_encounter_are_taken() {
        let row = json!([
            "", "A013267", "A261202635", "MADARIH BIN ARBAN", "07/12/2026", "dr. Dini",
            "18556", "178010", "P00987486282", "10012000411",
            "329f6ecc-1e79-4894-a98f-a27cb97e7ac6", "lokal", "Rajal", "finished", ""
        ]);
        let parsed = SimrsRow::from_value(&row).expect("row dengan id_encounter");
        assert_eq!(parsed.rm, "A013267");
        assert_eq!(parsed.tanggal_reg, "07/12/2026");
        assert_eq!(parsed.id_encounter, "329f6ecc-1e79-4894-a98f-a27cb97e7ac6");

        let mut tanpa_encounter = row.clone();
        tanpa_encounter[10] = Value::String(String::new());
        assert!(SimrsRow::from_value(&tanpa_encounter).is_none());
    }

    #[test]
    fn parses_simrs_patient_form_dengan_select2() {
        let body = r#"
            $('#nama').val("BUDI SANTOSO");
            $('#ktp').val('3212056408840001');
            $('#nikk').val('3212012004170003');
            $('#jenkel').select2('data',{id:'L', text:'Laki-laki'});
            $('#tgllahir').val('24-08-1984');
            $('#tmplahir').val('INDRAMAYU');
            $('#alamat').val('JL MERDEKA');
            $('#rt').val('001');
            $('#rw').val('002');
            $('#telpon').val('08123456789');
            $('#anakke').val('2');
            $('#id_provinsi').select2('data',{id:'8', text:'JAWA BARAT'});
            $('#id_kabupaten').select2('data',{id:'93', text:'KAB. INDRAMAYU'});
            $('#id_kecamatan').select2('data',{id:'1388', text:'HAURGEULIS'});
            $('#id_kelurahan').select2('data',{id:'15697', text:'KARANGTUMARITIS'});
            $('#id_kodepos').select2('data',{id:'30751', text:'KARANGTUMARITIS'});
        "#;
        let info = parse_simrs_patient_form("80433", body);
        assert_eq!(info.nama, "BUDI SANTOSO");
        assert_eq!(info.nik, "3212056408840001");
        assert_eq!(info.kk, "3212012004170003");
        assert_eq!(info.jenis_kelamin, "L");
        assert_eq!(info.tgl_lahir, "24-08-1984");
        assert_eq!(info.provinsi_nama, "JAWA BARAT");
        assert_eq!(info.kabupaten_nama, "KAB. INDRAMAYU");
        assert_eq!(info.kecamatan_nama, "HAURGEULIS");
        assert_eq!(info.kelurahan_nama, "KARANGTUMARITIS");
        assert_eq!(info.provinsi, "");
        assert_eq!(info.kodepos, "30751");
        assert_eq!(info.rt, "001");
        assert_eq!(info.rw, "002");
    }

    #[test]
    fn bayi_dengan_ktp_sama_kk_dan_usia_di_bawah_setahun_terdeteksi_newborn() {
        let (tahun, _, _, _, _, _) = audit::local_parts();
        let info = SimrsPatientInfo {
            nama: "KARLINATUN MUAMALAH".to_owned(),
            nik: "3212012004170003".to_owned(),
            kk: "3212012004170003".to_owned(),
            tgl_lahir: format!("01/01/{tahun}"),
            ..Default::default()
        };
        assert!(looks_like_newborn_patient(&info));
    }

    #[test]
    fn absorbs_last_session_cookie_from_combined_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "set-cookie",
            HeaderValue::from_static(
                "rsmpp_session=first; expires=Tue, 15-Dec-2026 08:44:15 GMT; path=/,rsmpp_session=last; expires=Tue, 15-Dec-2026 08:44:15 GMT; path=/",
            ),
        );
        let mut cookies = BTreeMap::new();
        absorb_cookies(&mut cookies, &headers);
        assert_eq!(cookies.get("rsmpp_session").map(String::as_str), Some("last"));
        assert_eq!(cookies.len(), 1);
    }

}
