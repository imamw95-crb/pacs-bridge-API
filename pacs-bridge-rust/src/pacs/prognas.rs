use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::encounter;
use crate::pacs::error::BridgeError;
use crate::pacs::patient_resolver;
use crate::pacs::orthanc::encode;
use crate::pacs::paths;
use crate::pacs::satusehat::{self, SatusehatConfig, SimrsRow};

const SATUSEHAT_BASE: &str = "https://api-satusehat.kemkes.go.id";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PrognasTbRecord {
    pub id: u64,
    pub no_sitb: String,
    pub tanggal_reg: String,
    pub jenis_layanan: String,
    pub rm: String,
    pub regno: String,
    pub nama: String,
    pub nik: String,
    pub jenis_kelamin: String,
    pub tanggal_lahir: String,
    pub alamat: String,
    pub icd: String,
    pub diagnosa: String,
    pub status_anti_hiv: String,
    pub status_pengobatan: String,
    pub tanggal_mulai_pengobatan: String,
    pub tanggal_selesai_pengobatan: String,
    pub id_encounter: String,
    pub id_patient: String,
    pub satusehat_patient_id: String,
    pub satusehat_encounter_id: String,
    pub satusehat_condition_id: String,
    pub satusehat_episode_of_care_id: String,
    pub satusehat_sync_status: String,
    pub satusehat_sync_message: String,
    pub satusehat_synced_at: String,
    pub created_at: String,
    pub updated_at: String,
    pub created_by: String,
    pub updated_by: String,
    #[serde(default)]
    pub logs: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PrognasStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    records: Vec<PrognasTbRecord>,
}

#[derive(Debug, Clone, Default)]
pub struct PrognasFilter {
    pub tgl_awal: String,
    pub tgl_akhir: String,
    pub jenis_layanan: String,
    pub status_sync: String,
    pub search: String,
}

pub struct PrognasService {
    path: PathBuf,
}

impl Default for PrognasService {
    fn default() -> Self {
        Self::new()
    }
}

impl PrognasService {
    pub fn new() -> Self {
        Self {
            path: paths::prognas_tb_file(),
        }
    }

    fn load(&self) -> PrognasStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return PrognasStore::default();
        };
        serde_json::from_str::<PrognasStore>(&raw).unwrap_or_default()
    }

    fn save(&self, store: &PrognasStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let json = serde_json::to_string_pretty(store)
            .map_err(|error| BridgeError::internal(format!("Gagal encode data Prognas TB: {error}")))?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis data Prognas TB (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path).map_err(|_| {
                BridgeError::internal("Tidak bisa menyimpan data Prognas TB")
            })?;
        }
        Ok(())
    }

    pub fn list(&self, filter: &PrognasFilter) -> Vec<Value> {
        let store = self.load();
        let search = filter.search.trim().to_lowercase();
        let status_map = match filter.status_sync.trim().to_lowercase().as_str() {
            "belum" | "pending" => "pending",
            "terkirim" | "synced" => "synced",
            "gagal" | "error" => "error",
            "syncing" => "syncing",
            _ => "",
        };
        let mut records: Vec<&PrognasTbRecord> = store
            .records
            .iter()
            .filter(|rec| {
                if !filter.tgl_awal.is_empty() && rec.tanggal_reg.as_str() < filter.tgl_awal.as_str() {
                    return false;
                }
                if !filter.tgl_akhir.is_empty() && rec.tanggal_reg.as_str() > filter.tgl_akhir.as_str() {
                    return false;
                }
                if !filter.jenis_layanan.is_empty()
                    && !rec.jenis_layanan.eq_ignore_ascii_case(filter.jenis_layanan.trim())
                {
                    return false;
                }
                if !status_map.is_empty() && rec.satusehat_sync_status != status_map {
                    return false;
                }
                if !search.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {}",
                        rec.rm, rec.nama, rec.nik, rec.no_sitb, rec.nama
                    )
                    .to_lowercase();
                    if !hay.contains(&search) {
                        return false;
                    }
                }
                true
            })
            .collect();
        records.sort_by(|a, b| {
            (b.tanggal_reg.as_str(), b.id).cmp(&(a.tanggal_reg.as_str(), a.id))
        });
        records.into_iter().map(record_value).collect()
    }

    pub fn get(&self, id: u64) -> Option<PrognasTbRecord> {
        self.load().records.into_iter().find(|rec| rec.id == id)
    }

    pub fn add(&self, data: &Map<String, Value>, user: &str) -> Result<PrognasTbRecord, BridgeError> {
        let mut store = self.load();
        let no_sitb = text(data, "no_sitb");
        if no_sitb.is_empty() {
            return Err(BridgeError::validation("No. Reg SITB wajib diisi."));
        }
        if store.records.iter().any(|rec| rec.no_sitb.eq_ignore_ascii_case(&no_sitb)) {
            return Err(BridgeError::conflict("DUPLICATE_NO_SITB", "No. Reg SITB sudah terdaftar."));
        }
        let mut record = build_record(data, 0);
        if record.tanggal_reg.is_empty() {
            return Err(BridgeError::validation("Tanggal registrasi wajib diisi."));
        }
        if !record.icd.to_uppercase().starts_with("A15")
            && !record.icd.to_uppercase().starts_with("A16")
            && !record.icd.to_uppercase().starts_with("A17")
            && !record.icd.to_uppercase().starts_with("A18")
            && !record.icd.to_uppercase().starts_with("A19")
        {
            return Err(BridgeError::validation("Kode ICD-10 harus TB (A15–A19)."));
        }
        store.next_id += 1;
        record.id = store.next_id;
        record.satusehat_sync_status = "pending".to_owned();
        record.created_at = audit::now_rfc3339();
        record.updated_at = record.created_at.clone();
        record.created_by = user.to_owned();
        record.updated_by = user.to_owned();
        store.records.push(record.clone());
        self.save(&store)?;
        Ok(record)
    }

    pub fn update(&self, id: u64, data: &Map<String, Value>, user: &str) -> Result<PrognasTbRecord, BridgeError> {
        let mut store = self.load();
        let no_sitb = text(data, "no_sitb");
        if no_sitb.is_empty() {
            return Err(BridgeError::validation("No. Reg SITB wajib diisi."));
        }
        if store
            .records
            .iter()
            .any(|other| other.id != id && other.no_sitb.eq_ignore_ascii_case(&no_sitb))
        {
            return Err(BridgeError::conflict("DUPLICATE_NO_SITB", "No. Reg SITB sudah dipakai data lain."));
        }
        let Some(rec) = store.records.iter_mut().find(|rec| rec.id == id) else {
            return Err(BridgeError::not_found("NOT_FOUND", "Data register TB tidak ditemukan."));
        };
        let incoming = build_record(data, id);
        rec.no_sitb = incoming.no_sitb;
        rec.tanggal_reg = incoming.tanggal_reg;
        rec.jenis_layanan = incoming.jenis_layanan;
        rec.icd = incoming.icd;
        rec.diagnosa = incoming.diagnosa;
        rec.status_anti_hiv = incoming.status_anti_hiv;
        rec.status_pengobatan = incoming.status_pengobatan;
        rec.tanggal_mulai_pengobatan = incoming.tanggal_mulai_pengobatan;
        rec.tanggal_selesai_pengobatan = incoming.tanggal_selesai_pengobatan;
        rec.satusehat_sync_status = "pending".to_owned();
        rec.satusehat_sync_message.clear();
        rec.updated_at = audit::now_rfc3339();
        rec.updated_by = user.to_owned();
        let out = rec.clone();
        self.save(&store)?;
        Ok(out)
    }

    pub fn update_ktp(&self, id: u64, nik: &str, user: &str) -> Result<PrognasTbRecord, BridgeError> {
        let nik: String = nik.chars().filter(|c| c.is_ascii_digit()).collect();
        if nik.len() != 16 {
            return Err(BridgeError::validation("NIK/KTP harus 16 digit angka."));
        }
        let mut store = self.load();
        let Some(rec) = store.records.iter_mut().find(|rec| rec.id == id) else {
            return Err(BridgeError::not_found("NOT_FOUND", "Data register TB tidak ditemukan."));
        };
        rec.nik = nik;
        rec.satusehat_patient_id.clear();
        rec.satusehat_sync_status = "pending".to_owned();
        rec.satusehat_sync_message.clear();
        rec.updated_at = audit::now_rfc3339();
        rec.updated_by = user.to_owned();
        let out = rec.clone();
        self.save(&store)?;
        Ok(out)
    }

    pub fn update_antihiv(&self, id: u64, status: &str, user: &str) -> Result<PrognasTbRecord, BridgeError> {
        let status = normalize_hiv(status);
        let mut store = self.load();
        let Some(rec) = store.records.iter_mut().find(|rec| rec.id == id) else {
            return Err(BridgeError::not_found("NOT_FOUND", "Data register TB tidak ditemukan."));
        };
        rec.status_anti_hiv = status;
        rec.updated_at = audit::now_rfc3339();
        rec.updated_by = user.to_owned();
        let out = rec.clone();
        self.save(&store)?;
        Ok(out)
    }

    pub async fn sync(&self, id: u64, user: &str) -> Result<Value, BridgeError> {
        let Some(mut record) = self.get(id) else {
            return Err(BridgeError::not_found("NOT_FOUND", "Data register TB tidak ditemukan."));
        };
        if record.satusehat_sync_status.eq_ignore_ascii_case("synced")
            && !record.satusehat_episode_of_care_id.trim().is_empty()
        {
            return Ok(json!({
                "success": true,
                "status": "synced",
                "message": "EpisodeOfCare sudah tersinkron di SATUSEHAT.",
                "episode_of_care_id": record.satusehat_episode_of_care_id,
                "http_status": 200,
                "action": "SKIP",
                "record": record_value(&record),
            }));
        }
        let config = SatusehatConfig::load();
        self.set_sync_state(id, "syncing", "", user)?;

        match sync_record(&config, &mut record).await {
            Ok(result) => {
                let log = json!({
                    "ts": audit::now_rfc3339(),
                    "action": result.action,
                    "http_status": result.http_status,
                    "success": true,
                    "message": result.message,
                    "episode_of_care_id": result.id,
                    "user": user,
                });
                record.satusehat_episode_of_care_id = result.id.clone();
                record.satusehat_sync_status = "synced".to_owned();
                record.satusehat_sync_message = result.message.clone();
                record.satusehat_synced_at = audit::now_rfc3339();
                record.updated_at = audit::now_rfc3339();
                record.updated_by = user.to_owned();
                self.persist_after_sync(&record, log)?;
                Ok(json!({
                    "success": true,
                    "status": "synced",
                    "message": record.satusehat_sync_message,
                    "episode_of_care_id": record.satusehat_episode_of_care_id,
                    "http_status": result.http_status,
                    "action": result.action,
                    "record": record_value(&record),
                }))
            }
            Err(error) => {
                let log = json!({
                    "ts": audit::now_rfc3339(),
                    "action": if record.satusehat_episode_of_care_id.is_empty() { "POST" } else { "PUT" },
                    "http_status": error.0,
                    "success": false,
                    "message": error.1,
                    "episode_of_care_id": record.satusehat_episode_of_care_id,
                    "user": user,
                });
                record.satusehat_sync_status = "error".to_owned();
                record.satusehat_sync_message = error.1.clone();
                record.updated_at = audit::now_rfc3339();
                record.updated_by = user.to_owned();
                self.persist_after_sync(&record, log)?;
                Ok(json!({
                    "success": false,
                    "status": "error",
                    "message": error.1,
                    "http_status": error.0,
                    "record": record_value(&record),
                }))
            }
        }
    }

    /// Tautkan `Encounter.episodeOfCare` untuk record yang sudah punya EpisodeOfCare.
    pub async fn link_synced_encounters(
        &self,
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let _ = user;
        let config = SatusehatConfig::load();
        let token = satusehat_token(&config).await?.to_owned();
        let store = self.load();
        let mut ids: Vec<u64> = store
            .records
            .iter()
            .filter(|rec| {
                !rec.satusehat_episode_of_care_id.trim().is_empty()
                    && !rec.satusehat_encounter_id.trim().is_empty()
            })
            .map(|rec| rec.id)
            .collect();
        if limit > 0 && ids.len() > limit {
            ids.truncate(limit);
        }
        let mut linked = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in ids {
            let Some(record) = self.get(id) else {
                continue;
            };
            match link_encounter_episode(
                &token,
                record.satusehat_encounter_id.trim(),
                record.satusehat_episode_of_care_id.trim(),
            )
            .await
            {
                Ok(true) => {
                    linked += 1;
                    results.push(json!({
                        "id": id,
                        "rm": record.rm,
                        "action": "linked",
                        "encounter_id": record.satusehat_encounter_id,
                    }));
                }
                Ok(false) => {
                    skipped += 1;
                }
                Err((code, message)) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "rm": record.rm,
                        "action": "failed",
                        "http_status": code,
                        "message": message,
                    }));
                }
            }
        }
        Ok(json!({
            "success": failed == 0,
            "total": linked + skipped + failed,
            "linked": linked,
            "skipped": skipped,
            "failed": failed,
            "results": results,
        }))
    }

    /// Coba ulang record error yang sebelumnya gagal karena Encounter belum tersedia.
    pub async fn retry_encounter_errors(
        &self,
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let store = self.load();
        let mut ids: Vec<u64> = store
            .records
            .iter()
            .filter(|rec| {
                rec.satusehat_sync_status == "error"
                    && rec
                        .satusehat_sync_message
                        .contains("Encounter SATUSEHAT belum tersedia")
            })
            .map(|rec| rec.id)
            .collect();
        if limit > 0 && ids.len() > limit {
            ids.truncate(limit);
        }
        let config = SatusehatConfig::load();
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in ids {
            let Some(record) = self.get(id) else {
                continue;
            };
            if record.satusehat_encounter_id.trim().is_empty()
                && record.id_encounter.trim().is_empty()
                && let Err((code, message)) = self.create_encounter_for_record(&record, &config).await
            {
                failed += 1;
                results.push(json!({
                    "id": id,
                    "action": "encounter-create-failed",
                    "http_status": code,
                    "message": message,
                }));
                continue;
            }
            match self.sync(id, user).await {
                Ok(value) => {
                    let ok = value
                        .get("success")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if ok {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "action": if ok { "synced" } else { "failed" },
                        "message": value.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "action": "error",
                        "message": error.message,
                    }));
                }
            }
        }
        Ok(json!({
            "success": failed == 0,
            "total": results.len(),
            "synced": synced,
            "failed": failed,
            "results": results,
        }))
    }

    async fn create_encounter_for_record(
        &self,
        record: &PrognasTbRecord,
        config: &SatusehatConfig,
    ) -> Result<(), (u16, String)> {
        if record.tanggal_reg.trim().is_empty() || record.rm.trim().is_empty() {
            return Err((0, "Tanggal register/No. RM TB kosong - Encounter tidak bisa dibuat.".to_owned()));
        }
        let icd = record.icd.trim();
        if icd.is_empty() {
            return Err((0, "ICD-10 TB kosong - Encounter tidak bisa dibuat.".to_owned()));
        }
        let token = satusehat_token(config)
            .await
            .map_err(|error| (0u16, error.message))?;
        let dmy = ymd_dmy(&record.tanggal_reg);
        let source = satusehat::simrs_encounter_source(
            config,
            &record.rm,
            &record.regno,
            &dmy,
            &dmy,
        )
        .await
        .map_err(|error| (error.status, error.message))?;
        let doctor = source
            .registrations
            .iter()
            .filter(|row| {
                record.regno.trim().is_empty()
                    || row.regno.trim().eq_ignore_ascii_case(record.regno.trim())
            })
            .map(|row| row.dokter.trim())
            .find(|value| !value.is_empty())
            .or_else(|| {
                source
                    .registrations
                    .iter()
                    .map(|row| row.dokter.trim())
                    .find(|value| !value.is_empty())
            })
            .unwrap_or("")
            .to_owned();
        if doctor.is_empty() {
            return Err((0, "Nama dokter/DPJP TB kosong - Encounter tidak bisa dibuat.".to_owned()));
        }
        let input = crate::pacs::eresume::patient_resolve_input_from_source(
            &record.rm,
            &record.nama,
            &source,
        );
        let ihs = patient_resolver::resolve_patient_ihs(&token, &input)
            .await
            .map_err(|error| (0u16, error.to_string()))?;
        let (practitioner_id, _) =
            crate::pacs::eresume::find_practitioner(config, &token, config.org_id.trim(), &doctor)
                .await
                .map_err(|error| (0u16, error.message))?
                .ok_or((0u16, format!("Practitioner \"{doctor}\" tidak ditemukan di SATUSEHAT.")))?;
        let plan = encounter::plan_for_source(&record.jenis_layanan, "", &source.registrations);
        let regno = if !record.regno.trim().is_empty() {
            record.regno.trim().to_owned()
        } else {
            source
                .registrations
                .iter()
                .map(|row| row.regno.trim())
                .find(|value| !value.is_empty())
                .unwrap_or("")
                .to_owned()
        };
        let diagnosa = if record.diagnosa.trim().is_empty() {
            icd.to_owned()
        } else {
            record.diagnosa.trim().to_owned()
        };
        let params = encounter::EncounterParams {
            org_id: config.org_id.trim().to_owned(),
            regno: if regno.is_empty() {
                record.rm.trim().to_owned()
            } else {
                regno
            },
            patient_ihs: ihs.clone(),
            patient_name: if record.nama.trim().is_empty() {
                source.patient.nama.trim().to_owned()
            } else {
                record.nama.trim().to_owned()
            },
            practitioner_id: practitioner_id.clone(),
            practitioner_name: doctor,
            class_code: plan.class_code,
            class_display: plan.class_display,
            location_id: plan.location_id,
            location_display: plan.location_display,
            start: record.tanggal_reg.trim().to_owned(),
            end: record.tanggal_reg.trim().to_owned(),
            diagnoses: vec![(icd.to_owned(), diagnosa)],
        };
        let outcome = encounter::ensure_encounter(&token, &params, false)
            .await
            .map_err(|error| (error.status, error.message))?;
        let mut store = self.load();
        let Some(item) = store.records.iter_mut().find(|rec| rec.id == record.id) else {
            return Err((0, "Data register TB tidak ditemukan.".to_owned()));
        };
        item.satusehat_encounter_id = outcome.encounter_id.clone();
        item.id_encounter = outcome.encounter_id;
        item.satusehat_patient_id = ihs.clone();
        item.id_patient = ihs;
        if let Some(condition_id) = outcome.condition_ids.first() {
            item.satusehat_condition_id = condition_id.clone();
        }
        item.updated_at = audit::now_rfc3339();
        self.save(&store).map_err(|error| (0u16, error.message))
    }

    /// Tarik Register TB dari SIMRS, buat record baru, lalu sinkronkan EpisodeOfCare otomatis.
    pub async fn auto_sync(
        &self,
        days: u32,
        dry_run: bool,
        limit: usize,
    ) -> Result<Value, BridgeError> {
        let config = SatusehatConfig::load();
        if !config.configured() {
            return Err(BridgeError::new(
                400,
                "SIMRS_NOT_CONFIGURED",
                "URL, username, dan password SIMRS monitoring belum diisi di Pengaturan.",
            ));
        }
        let days = days.max(1);
        let (from_dmy, to_dmy) = satusehat::date_window(days);
        let rows = satusehat::simrs_tb_registrations(&config, &from_dmy, &to_dmy).await?;

        let mut monitoring: std::collections::BTreeMap<(String, String, String), SimrsRow> =
            std::collections::BTreeMap::new();
        for (jenis, layanan) in [("Y", "RAJAL"), ("N", "RANAP")] {
            if let Ok(rows) = satusehat::simrs_monitoring_rows(&config, jenis, &from_dmy, &to_dmy).await {
                for row in rows {
                    let key = (
                        row.rm.trim().to_uppercase(),
                        normalize_date(&row.tanggal_reg),
                        layanan.to_owned(),
                    );
                    monitoring.insert(key, row);
                }
            }
        }

        let store = self.load();
        let mut by_sitb: std::collections::BTreeMap<String, (u64, String, String)> =
            std::collections::BTreeMap::new();
        for rec in &store.records {
            by_sitb.insert(
                rec.no_sitb.trim().to_lowercase(),
                (
                    rec.id,
                    rec.satusehat_sync_status.clone(),
                    rec.satusehat_sync_message.clone(),
                ),
            );
        }

        let mut would_import = 0usize;
        let mut imported = 0usize;
        let mut existing_synced = 0usize;
        let mut targets: Vec<u64> = Vec::new();
        let mut seen: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
        let mut results: Vec<Value> = Vec::new();

        for row in &rows {
            let key = row.no_sitb.trim().to_lowercase();
            if key.is_empty() {
                continue;
            }
            if let Some((id, status, message)) = by_sitb.get(&key) {
                if status.eq_ignore_ascii_case("synced") {
                    existing_synced += 1;
                    continue;
                }
                if status.eq_ignore_ascii_case("error")
                    && crate::pacs::retry::is_permanent_error(message)
                {
                    continue;
                }
                if seen.insert(*id) {
                    targets.push(*id);
                }
                continue;
            }
            if dry_run {
                would_import += 1;
                results.push(json!({
                    "id": 0,
                    "no_sitb": row.no_sitb,
                    "rm": row.rm,
                    "nama": row.nama,
                    "action": "dry-run-import",
                }));
                continue;
            }
            let tanggal_reg = normalize_date(&row.tanggal_reg);
            let tanggal_lahir = normalize_date(&row.tanggal_lahir);
            let mut data = Map::new();
            for (field, value) in [
                ("no_sitb", row.no_sitb.clone()),
                ("tanggal_reg", tanggal_reg.clone()),
                ("jenis_layanan", row.jenis_layanan.clone()),
                ("rm", row.rm.clone()),
                ("nama", row.nama.clone()),
                ("nik", row.nik.clone()),
                ("jenis_kelamin", row.jenis_kelamin.clone()),
                ("tanggal_lahir", tanggal_lahir),
                ("alamat", row.alamat.clone()),
                ("icd", row.icd.clone()),
                ("diagnosa", row.diagnosa.clone()),
                ("status_anti_hiv", row.anti_hiv.clone()),
                ("status_pengobatan", "active".to_owned()),
                ("tanggal_mulai_pengobatan", tanggal_reg),
            ] {
                data.insert(field.to_owned(), Value::String(value));
            }
            if let Some(mon) = monitoring.get(&(
                row.rm.trim().to_uppercase(),
                normalize_date(&row.tanggal_reg),
                row.jenis_layanan.clone(),
            )) {
                for (field, value) in [
                    ("regno", mon.regno.clone()),
                    ("id_encounter", mon.id_encounter.clone()),
                    ("id_patient", mon.patient_ihs.clone()),
                    ("satusehat_encounter_id", mon.id_encounter.clone()),
                    ("satusehat_patient_id", mon.patient_ihs.clone()),
                ] {
                    data.insert(field.to_owned(), Value::String(value));
                }
            }
            match self.add(&data, "cron") {
                Ok(rec) => {
                    imported += 1;
                    by_sitb.insert(
                        key,
                        (
                            rec.id,
                            rec.satusehat_sync_status.clone(),
                            rec.satusehat_sync_message.clone(),
                        ),
                    );
                    if seen.insert(rec.id) {
                        targets.push(rec.id);
                    }
                }
                Err(error) => {
                    results.push(json!({
                        "id": 0,
                        "no_sitb": row.no_sitb,
                        "rm": row.rm,
                        "action": "failed-import",
                        "message": error.message,
                    }));
                }
            }
        }

        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let target_count = targets.len();
        let mut synced = 0usize;
        let mut failed = 0usize;
        for id in targets {
            let Some(rec) = self.get(id) else { continue };
            if dry_run {
                results.push(json!({
                    "id": id,
                    "no_sitb": rec.no_sitb,
                    "rm": rec.rm,
                    "nama": rec.nama,
                    "action": "dry-run-sync",
                }));
                continue;
            }
            match self.sync(id, "cron").await {
                Ok(result) => {
                    let success = result.get("success").and_then(Value::as_bool).unwrap_or(false);
                    if success {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "no_sitb": rec.no_sitb,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "action": if success { "synced" } else { "failed" },
                        "episode_of_care_id": result.get("episode_of_care_id").cloned().unwrap_or(Value::Null),
                        "message": result.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "no_sitb": rec.no_sitb,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "action": "failed",
                        "message": error.message,
                    }));
                }
            }
        }

        Ok(json!({
            "from": from_dmy,
            "to": to_dmy,
            "days": days,
            "rows": rows.len(),
            "imported": imported,
            "would_import": would_import,
            "existing_synced": existing_synced,
            "targets": target_count,
            "synced": synced,
            "failed": failed,
            "dry_run": dry_run,
            "results": results,
        }))
    }

    fn set_sync_state(&self, id: u64, status: &str, message: &str, user: &str) -> Result<(), BridgeError> {
        let mut store = self.load();
        if let Some(rec) = store.records.iter_mut().find(|rec| rec.id == id) {
            rec.satusehat_sync_status = status.to_owned();
            rec.satusehat_sync_message = message.to_owned();
            rec.updated_at = audit::now_rfc3339();
            rec.updated_by = user.to_owned();
        }
        self.save(&store)
    }

    fn persist_after_sync(&self, record: &PrognasTbRecord, log: Value) -> Result<(), BridgeError> {
        let mut store = self.load();
        if let Some(rec) = store.records.iter_mut().find(|rec| rec.id == record.id) {
            *rec = record.clone();
            rec.logs.insert(0, log);
            if rec.logs.len() > 50 {
                rec.logs.truncate(50);
            }
        }
        self.save(&store)
    }
}

struct SyncHit {
    id: String,
    action: String,
    http_status: u16,
    message: String,
}

async fn sync_record(
    config: &SatusehatConfig,
    record: &mut PrognasTbRecord,
) -> Result<SyncHit, (u16, String)> {
    let nik: String = record.nik.chars().filter(|c| c.is_ascii_digit()).collect();
    if nik.len() != 16 {
        return Err((0, "NIK/KTP pasien belum valid (harus 16 digit). Perbaiki lewat tombol \"Edit No KTP\".".to_owned()));
    }
    record.nik = nik;

    if config.org_id.trim().is_empty() {
        return Err((0, "Organization ID SATUSEHAT belum dikonfigurasi (Pengaturan → SatuSehat).".to_owned()));
    }
    if config.client_id.trim().is_empty() || config.client_secret.trim().is_empty() {
        return Err((0, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()));
    }

    // Encounter & IHS ID dari monitoring SIMRS bila belum tersimpan.
    if record.satusehat_encounter_id.is_empty() {
        let row = satusehat::simrs_find_encounter(
            config,
            &record.rm,
            &record.regno,
            &record.tanggal_reg,
            &record.jenis_layanan,
        )
        .await
        .map_err(|error| (0u16, error.message))?;
        if let Some(row) = row {
            record.id_encounter = row.id_encounter.trim().to_owned();
            if record.id_patient.trim().is_empty() {
                record.id_patient = row.patient_ihs.trim().to_owned();
            }
            if record.regno.trim().is_empty() {
                record.regno = row.regno.trim().to_owned();
            }
            if record.rm.trim().is_empty() {
                record.rm = row.rm.trim().to_owned();
            }
            if record.nama.trim().is_empty() {
                record.nama = row.nama.trim().to_owned();
            }
        } else {
            let resume = crate::pacs::eresume::ResumeService::new()
                .find_encounter_by_regno(&record.regno);
            let Some(resume) = resume else {
                return Err((0, "Encounter SATUSEHAT belum tersedia. Pastikan kunjungan sudah berstatus \"Terkirim\" di monitoring SATUSEHAT SIMRS (menu IT → Satu Sehat → Monitoring) atau Encounter E-Resume sudah dibuat.".to_owned()));
            };
            record.satusehat_encounter_id = resume.satusehat_encounter_id.trim().to_owned();
            record.id_encounter = resume.satusehat_encounter_id.trim().to_owned();
            if record.satusehat_patient_id.trim().is_empty() {
                record.satusehat_patient_id = resume.satusehat_patient_id.trim().to_owned();
            }
            if record.id_patient.trim().is_empty() {
                record.id_patient = record.satusehat_patient_id.clone();
            }
            if record.nama.trim().is_empty() {
                record.nama = resume.nama.trim().to_owned();
            }
        }
    }
    let encounter_id = if !record.satusehat_encounter_id.is_empty() {
        record.satusehat_encounter_id.trim().to_owned()
    } else {
        record.id_encounter.trim().to_owned()
    };
    if encounter_id.is_empty() {
        return Err((0, "Encounter SATUSEHAT belum tersedia.".to_owned()));
    }
    let ihs = if !record.satusehat_patient_id.trim().is_empty() {
        record.satusehat_patient_id.trim().to_owned()
    } else {
        record.id_patient.trim().to_owned()
    };
    if ihs.is_empty() {
        return Err((0, "IHS ID pasien belum tersedia/tidak ditemukan untuk NIK tersebut.".to_owned()));
    }

    let token = satusehat_token(config)
        .await
        .map_err(|error| (0u16, error.message))?;

    let mut condition_id = record.satusehat_condition_id.trim().to_owned();
    if condition_id.is_empty() {
        condition_id = find_condition(config, &token, &encounter_id, &ihs)
            .await
            .map_err(|error| (0u16, error.message))?
            .unwrap_or_default();
    }
    if condition_id.is_empty() {
        return Err((0, "Condition ICD-10 TB (A15–A19) belum tersedia di SATUSEHAT untuk Encounter ini.".to_owned()));
    }

    record.satusehat_patient_id = ihs.clone();
    record.satusehat_encounter_id = encounter_id.clone();
    record.satusehat_condition_id = condition_id.clone();

    let action = if record.satusehat_episode_of_care_id.trim().is_empty() {
        "POST"
    } else {
        "PUT"
    };
    let payload = build_episode_payload(config, record)?;
    let url = if action == "POST" {
        format!("{SATUSEHAT_BASE}/fhir-r4/v1/EpisodeOfCare")
    } else {
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/EpisodeOfCare/{}",
            encode(record.satusehat_episode_of_care_id.trim())
        )
    };

    let body = serde_json::to_string(&payload)
        .map_err(|error| (0u16, format!("Gagal encode payload EpisodeOfCare: {error}")))?;
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    let response = crate::pacs::ss_http::request(action, &url, &headers, Some(&body), 30)
        .await
        .map_err(|error| (0u16, format!("Koneksi ke API SATUSEHAT gagal: {error}")))?;

    let status = response.status;
    let body = response.body;
    let decoded: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        return Err((status, extract_fhir_error(&decoded, &body, status)));
    }
    let new_id = decoded
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let Some(new_id) = new_id else {
        return Err((status, "Respons SATUSEHAT tidak memuat ID EpisodeOfCare.".to_owned()));
    };
    let _ = action;
    let action_label = if record.satusehat_episode_of_care_id.trim().is_empty() {
        "POST"
    } else {
        "PUT"
    };
    let mut message = if action_label == "POST" {
        "EpisodeOfCare berhasil dibuat di SATUSEHAT.".to_owned()
    } else {
        "EpisodeOfCare berhasil diperbarui di SATUSEHAT.".to_owned()
    };
    if let Err((code, error)) = link_encounter_episode(&token, &encounter_id, &new_id).await {
        message.push_str(&format!(
            " Tautan Encounter.episodeOfCare gagal ({code}): {error}"
        ));
    }
    Ok(SyncHit {
        id: new_id,
        action: action_label.to_owned(),
        http_status: status,
        message,
    })
}

/// Tandai `Encounter.episodeOfCare` pada Encounter agar kunjungan terhubung ke EpisodeOfCare
/// (alur resmi SATUSEHAT TB). Melewati Encounter yang sudah tertaut.
async fn link_encounter_episode(
    token: &str,
    encounter_id: &str,
    episode_of_care_id: &str,
) -> Result<bool, (u16, String)> {
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/Encounter/{}",
        encode(encounter_id.trim())
    );
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    let response = crate::pacs::ss_http::request("GET", &url, &headers, None, 30)
        .await
        .map_err(|error| (0u16, format!("Koneksi ke API SATUSEHAT gagal: {error}")))?;
    if !(200..300).contains(&response.status) {
        return Err((response.status, "Encounter tidak bisa dibaca dari SATUSEHAT.".to_owned()));
    }
    let mut encounter: Value = serde_json::from_str(&response.body)
        .map_err(|error| (0u16, format!("Respons Encounter tidak valid: {error}")))?;
    let reference = format!("EpisodeOfCare/{}", episode_of_care_id.trim());
    let already = encounter
        .get("episodeOfCare")
        .and_then(Value::as_array)
        .map(|items| {
            items.iter().any(|item| {
                item.get("reference")
                    .and_then(Value::as_str)
                    .map(|value| value.trim() == reference)
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    if already {
        return Ok(false);
    }
    if let Some(object) = encounter.as_object_mut() {
        object.remove("meta");
        object.insert(
            "episodeOfCare".to_owned(),
            json!([{ "reference": reference }]),
        );
    }
    let body = serde_json::to_string(&encounter)
        .map_err(|error| (0u16, format!("Gagal encode payload Encounter: {error}")))?;
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    let response = crate::pacs::ss_http::request("PUT", &url, &headers, Some(&body), 30)
        .await
        .map_err(|error| (0u16, format!("Koneksi ke API SATUSEHAT gagal: {error}")))?;
    if !(200..300).contains(&response.status) {
        let decoded: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
        return Err((
            response.status,
            extract_fhir_error(&decoded, &response.body, response.status),
        ));
    }
    Ok(true)
}

fn build_episode_payload(
    config: &SatusehatConfig,
    record: &PrognasTbRecord,
) -> Result<Value, (u16, String)> {
    if record.no_sitb.trim().is_empty() {
        return Err((0, "No. Reg SITB wajib diisi.".to_owned()));
    }
    let status = match record.status_pengobatan.trim().to_lowercase().as_str() {
        "active" => "active",
        "on-hold" => "on-hold",
        "finished" => "finished",
        "cancelled" => "cancelled",
        _ => "active",
    };
    let start_date = if !record.tanggal_reg.trim().is_empty() {
        record.tanggal_reg.trim()
    } else if !record.tanggal_mulai_pengobatan.trim().is_empty() {
        record.tanggal_mulai_pengobatan.trim()
    } else {
        return Err((0, "Tanggal registrasi / mulai pengobatan wajib diisi.".to_owned()));
    };
    let start_iso = date_to_iso(start_date);
    let mut period = Map::new();
    period.insert("start".to_owned(), Value::String(start_iso));
    if matches!(status, "finished" | "cancelled") {
        let end_date = if !record.tanggal_selesai_pengobatan.trim().is_empty() {
            record.tanggal_selesai_pengobatan.trim().to_owned()
        } else {
            today_ymd()
        };
        period.insert("end".to_owned(), Value::String(date_to_iso(&end_date)));
    }

    let org_id = config.org_id.trim();
    let mut payload = json!({
        "resourceType": "EpisodeOfCare",
        "identifier": [{
            "system": format!("http://sys-ids.kemkes.go.id/episode-of-care/{org_id}"),
            "use": "official",
            "value": record.no_sitb.trim(),
        }],
        "status": status,
        "type": [{
            "coding": [{
                "system": "http://terminology.kemkes.go.id/CodeSystem/episodeofcare-type",
                "code": "TB-SO",
                "display": "Tuberkulosis Sensitif Obat",
            }]
        }],
        "diagnosis": [{
            "condition": {"reference": format!("Condition/{}", record.satusehat_condition_id.trim())},
            "role": {"coding": [{
                "system": "http://terminology.hl7.org/CodeSystem/diagnosis-role",
                "code": "DD",
                "display": "Discharge diagnosis",
            }]},
            "rank": 1,
        }],
        "patient": {
            "reference": format!("Patient/{}", record.satusehat_patient_id.trim()),
            "display": record.nama.trim(),
        },
        "managingOrganization": {"reference": format!("Organization/{org_id}")},
        "period": Value::Object(period),
    });
    if !record.satusehat_episode_of_care_id.trim().is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert(
            "id".to_owned(),
            Value::String(record.satusehat_episode_of_care_id.trim().to_owned()),
        );
    }
    Ok(payload)
}

async fn satusehat_token(config: &SatusehatConfig) -> Result<String, BridgeError> {
    let body = format!(
        "client_id={}&client_secret={}",
        encode(config.client_id.trim()),
        encode(config.client_secret.trim())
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
        &format!("{SATUSEHAT_BASE}/oauth2/v1/accesstoken?grant_type=client_credentials"),
        &headers,
        Some(&body),
        30,
    )
    .await
    .map_err(|error| {
        BridgeError::new(502, "SATUSEHAT_CONNECTION", format!("Koneksi ke API SATUSEHAT gagal: {error}"))
    })?;
    if !(200..300).contains(&response.status) {
        return Err(BridgeError::new(
            502,
            "SATUSEHAT_AUTH_FAILED",
            format!("Autentikasi API SATUSEHAT gagal (HTTP {}).", response.status),
        ));
    }
    let value: Value = serde_json::from_str(&response.body).map_err(|error| {
        BridgeError::new(502, "SATUSEHAT_API_ERROR", format!("Respons token SATUSEHAT tidak valid: {error}"))
    })?;
    value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| BridgeError::new(502, "SATUSEHAT_AUTH_FAILED", "API SATUSEHAT tidak mengembalikan access_token."))
}

async fn find_condition(
    _config: &SatusehatConfig,
    token: &str,
    encounter_id: &str,
    ihs: &str,
) -> Result<Option<String>, BridgeError> {
    let mut urls = vec![format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/Condition?encounter={}&_count=100",
        encode(&format!("Encounter/{encounter_id}"))
    )];
    if !ihs.trim().is_empty() {
        urls.push(format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/Condition?subject={}&_count=200",
            encode(&format!("Patient/{ihs}"))
        ));
    }
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    for url in urls {
        let response = crate::pacs::ss_http::request("GET", &url, &headers, None, 30)
            .await
            .map_err(|error| {
                BridgeError::new(502, "SATUSEHAT_CONNECTION", format!("Koneksi ke API SATUSEHAT gagal: {error}"))
            })?;
        if !(200..300).contains(&response.status) {
            continue;
        }
        let value: Value = match serde_json::from_str(&response.body) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let Some(entries) = value.get("entry").and_then(Value::as_array) else {
            continue;
        };
        for entry in entries {
            let Some(resource) = entry.get("resource") else { continue };
            let Some(id) = resource.get("id").and_then(Value::as_str) else { continue };
            if !encounter_id.trim().is_empty()
                && let Some(reference) = resource
                    .get("encounter")
                    .and_then(|enc| enc.get("reference"))
                    .and_then(Value::as_str)
                && !reference.contains(encounter_id)
            {
                continue;
            }
            if condition_is_tb(resource) {
                return Ok(Some(id.to_owned()));
            }
        }
    }
    Ok(None)
}

fn condition_is_tb(resource: &Value) -> bool {
    let mut codes: Vec<String> = Vec::new();
    if let Some(coding) = resource
        .get("code")
        .and_then(|code| code.get("coding"))
        .and_then(Value::as_array)
    {
        for item in coding {
            if let Some(code) = item.get("code").and_then(Value::as_str) {
                codes.push(code.trim().to_uppercase());
            }
        }
    }
    if let Some(text) = resource
        .get("code")
        .and_then(|code| code.get("text"))
        .and_then(Value::as_str)
    {
        codes.push(text.trim().to_uppercase());
    }
    codes.iter().any(|code| {
        let b = code.as_bytes();
        (b.len() >= 3 && b[0] == b'A' && b[1] == b'1' && (b'5'..=b'9').contains(&b[2]))
            || code.contains("TUBERCUL")
            || code.starts_with("TB")
    })
}

pub(crate) fn extract_fhir_error(decoded: &Value, raw: &str, status: u16) -> String {
    if let Some(issue) = decoded.get("issue").and_then(Value::as_array).and_then(|arr| arr.first()) {
        if let Some(diag) = issue.get("diagnostics").and_then(Value::as_str).filter(|v| !v.is_empty()) {
            return diag.to_owned();
        }
        if let Some(text) = issue
            .get("details")
            .and_then(|details| details.get("text"))
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
        {
            return text.to_owned();
        }
    }
    if let Some(message) = decoded.get("message").and_then(Value::as_str) {
        return message.to_owned();
    }
    let trimmed: String = raw.trim().chars().take(300).collect();
    format!("SATUSEHAT HTTP {status}{}", if trimmed.is_empty() { String::new() } else { format!(": {trimmed}") })
}

fn build_record(data: &Map<String, Value>, id: u64) -> PrognasTbRecord {
    PrognasTbRecord {
        id,
        no_sitb: text(data, "no_sitb"),
        tanggal_reg: normalize_date(&text(data, "tanggal_reg")),
        jenis_layanan: if text(data, "jenis_layanan").eq_ignore_ascii_case("RANAP") {
            "RANAP".to_owned()
        } else {
            "RAJAL".to_owned()
        },
        rm: text(data, "rm"),
        regno: text(data, "regno"),
        nama: text(data, "nama"),
        nik: text(data, "nik").chars().filter(|c| c.is_ascii_digit()).collect(),
        jenis_kelamin: text(data, "jenis_kelamin").to_uppercase(),
        tanggal_lahir: normalize_date(&text(data, "tanggal_lahir")),
        alamat: text(data, "alamat"),
        icd: text(data, "icd").to_uppercase(),
        diagnosa: text(data, "diagnosa"),
        status_anti_hiv: normalize_hiv(&text(data, "status_anti_hiv")),
        status_pengobatan: normalize_status(&text(data, "status_pengobatan")),
        tanggal_mulai_pengobatan: normalize_date(&text(data, "tanggal_mulai_pengobatan")),
        tanggal_selesai_pengobatan: normalize_date(&text(data, "tanggal_selesai_pengobatan")),
        id_encounter: text(data, "id_encounter"),
        id_patient: text(data, "id_patient"),
        satusehat_patient_id: text(data, "satusehat_patient_id"),
        satusehat_encounter_id: text(data, "satusehat_encounter_id"),
        satusehat_condition_id: text(data, "satusehat_condition_id"),
        satusehat_episode_of_care_id: text(data, "satusehat_episode_of_care_id"),
        satusehat_sync_status: text(data, "satusehat_sync_status"),
        satusehat_sync_message: text(data, "satusehat_sync_message"),
        satusehat_synced_at: text(data, "satusehat_synced_at"),
        created_at: String::new(),
        updated_at: String::new(),
        created_by: String::new(),
        updated_by: String::new(),
        logs: Vec::new(),
    }
}

fn record_value(rec: &PrognasTbRecord) -> Value {
    let mut value = serde_json::to_value(rec).unwrap_or_else(|_| json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert("usia".to_owned(), Value::String(usia(&rec.tanggal_lahir)));
        obj.insert(
            "jenis_kelamin_label".to_owned(),
            Value::String(jk_label(&rec.jenis_kelamin)),
        );
        obj.insert(
            "status_anti_hiv_label".to_owned(),
            Value::String(hiv_label(&rec.status_anti_hiv)),
        );
        obj.insert(
            "satusehat_sync_status_label".to_owned(),
            Value::String(sync_label(&rec.satusehat_sync_status)),
        );
    }
    value
}

fn text(data: &Map<String, Value>, key: &str) -> String {
    data.get(key)
        .map(|value| match value {
            Value::String(text) => text.trim().to_owned(),
            Value::Number(number) => number.to_string(),
            Value::Bool(flag) => flag.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default()
}

fn ymd_dmy(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        return format!("{}/{}/{}", &value[8..10], &value[5..7], &value[0..4]);
    }
    value.to_owned()
}

fn normalize_date(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        return value[0..10].to_owned();
    }
    let mut parts = value.split('/');
    if let (Some(d), Some(m), Some(y)) = (parts.next(), parts.next(), parts.next())
        && let (Ok(d), Ok(m), Ok(y)) = (d.trim().parse::<u32>(), m.trim().parse::<u32>(), y.trim().parse::<i32>())
    {
        return format!("{y:04}-{m:02}-{d:02}");
    }
    value.to_owned()
}

fn normalize_hiv(value: &str) -> String {
    let value = value.trim().to_uppercase();
    match value.as_str() {
        "NEGATIF" | "POSITIF" | "TIDAK_DIKETAHUI" | "BELUM_TES" => value,
        _ => "BELUM_TES".to_owned(),
    }
}

fn normalize_status(value: &str) -> String {
    let value = value.trim().to_lowercase();
    match value.as_str() {
        "active" | "on-hold" | "finished" | "cancelled" => value,
        _ => "active".to_owned(),
    }
}

fn hiv_label(value: &str) -> String {
    match value.to_uppercase().as_str() {
        "BELUM_TES" => "Belum Tes",
        "NEGATIF" => "Negatif",
        "POSITIF" => "Positif",
        "TIDAK_DIKETAHUI" => "Tidak Diketahui",
        other => other,
    }
    .to_owned()
}

fn sync_label(value: &str) -> String {
    match value.to_lowercase().as_str() {
        "pending" => "Belum Sinkron",
        "syncing" => "Proses Sinkron",
        "synced" => "Terkirim",
        "error" => "Gagal",
        other => other,
    }
    .to_owned()
}

fn jk_label(value: &str) -> String {
    match value.trim().to_uppercase().as_str() {
        "L" | "LAKI-LAKI" | "1" => "L",
        "P" | "PEREMPUAN" | "2" => "P",
        other => other,
    }
    .to_owned()
}

fn usia(tanggal_lahir: &str) -> String {
    if tanggal_lahir.len() < 10 {
        return String::new();
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        tanggal_lahir[0..4].parse::<i32>(),
        tanggal_lahir[5..7].parse::<u32>(),
        tanggal_lahir[8..10].parse::<u32>(),
    ) else {
        return String::new();
    };
    let (ty, tm, td, _, _, _) = audit::local_parts();
    let mut age = ty - y;
    if tm < m || (tm == m && td < d) {
        age -= 1;
    }
    if age >= 0 {
        format!("{age} th")
    } else {
        String::new()
    }
}

fn today_ymd() -> String {
    let (y, m, d, _, _, _) = audit::local_parts();
    format!("{y:04}-{m:02}-{d:02}")
}

fn date_to_iso(date: &str) -> String {
    if date.len() >= 10 {
        format!("{}T00:00:00+07:00", &date[0..10])
    } else {
        format!("{}T00:00:00+07:00", today_ymd())
    }
}

/// Ambil baris monitoring SIMRS untuk tanggal tertentu (untuk modal pilih pasien).
pub async fn monitoring_candidates(
    tanggal: &str,
    jenis_layanan: &str,
    keyword: &str,
) -> Result<Vec<Value>, BridgeError> {
    let config = SatusehatConfig::load();
    let date = normalize_date(tanggal);
    let date = if date.len() >= 10 { date[0..10].to_owned() } else { today_ymd() };
    let dmy = format!("{}/{}/{}", &date[8..10], &date[5..7], &date[0..4]);
    let jenis = if jenis_layanan.eq_ignore_ascii_case("RANAP") { "N" } else { "Y" };
    let rows = satusehat::simrs_monitoring_rows(&config, jenis, &dmy, &dmy).await?;
    let keyword = keyword.trim().to_lowercase();
    let out = rows
        .into_iter()
        .filter(|row| {
            if keyword.is_empty() {
                return true;
            }
            format!("{} {} {}", row.rm, row.regno, row.nama)
                .to_lowercase()
                .contains(&keyword)
        })
        .take(100)
        .map(monitoring_row_value)
        .collect();
    Ok(out)
}

fn monitoring_row_value(row: SimrsRow) -> Value {
    let tanggal_reg = {
        let parts: Vec<&str> = row.tanggal_reg.split('/').collect();
        if parts.len() == 3 {
            format!("{:04}-{:02}-{:02}", parts[2], parts[1], parts[0])
        } else {
            row.tanggal_reg.clone()
        }
    };
    json!({
        "rm": row.rm,
        "regno": row.regno,
        "nama": row.nama,
        "tanggal_reg": tanggal_reg,
        "tanggal_reg_display": row.tanggal_reg,
        "dpjp": row.dpjp,
        "id_patient": row.patient_ihs,
        "id_encounter": row.id_encounter,
        "class": row.class,
        "status": row.status,
    })
}

/// Export Excel (HTML table) sesuai filter aktif.
pub fn export_excel_html(service: &PrognasService, filter: &PrognasFilter) -> String {
    let rows = service.list(filter);
    let mut html = String::from(
        "<html><head><meta charset=\"utf-8\"></head><body><h3>Register Pasien TB (SITB)</h3><table border=\"1\" cellspacing=\"0\" cellpadding=\"4\"><thead><tr>",
    );
    for head in [
        "No", "Tgl. Reg", "RM", "Nama", "KTP/NIK", "JenKel", "Tgl. Lahir", "Usia", "Alamat",
        "ICD", "Diagnosa", "No. Reg SITB", "Jenis", "Status ANTI HIV", "Status SATUSEHAT",
        "ID EpisodeOfCare",
    ] {
        html.push_str(&format!("<th>{}</th>", html_escape(head)));
    }
    html.push_str("</tr></thead><tbody>");
    for (index, row) in rows.iter().enumerate() {
        let get = |key: &str| -> String {
            match row.get(key) {
                Some(Value::String(value)) => value.clone(),
                Some(Value::Number(value)) => value.to_string(),
                Some(Value::Bool(value)) => value.to_string(),
                _ => String::new(),
            }
        };
        html.push_str("<tr>");
        let cells = [
            (index + 1).to_string(),
            get("tanggal_reg"),
            get("rm"),
            get("nama"),
            get("nik"),
            get("jenis_kelamin_label"),
            get("tanggal_lahir"),
            get("usia"),
            get("alamat"),
            get("icd"),
            get("diagnosa"),
            get("no_sitb"),
            get("jenis_layanan"),
            get("status_anti_hiv_label"),
            get("satusehat_sync_status_label"),
            get("satusehat_episode_of_care_id"),
        ];
        for cell in cells {
            if cell.chars().all(|c| c.is_ascii_digit()) && cell.len() <= 4 && !cell.is_empty() {
                html.push_str(&format!("<td>{}</td>", cell));
            } else {
                html.push_str(&format!("<td>{}</td>", html_escape(&cell)));
            }
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></body></html>");
    html
}

pub fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
