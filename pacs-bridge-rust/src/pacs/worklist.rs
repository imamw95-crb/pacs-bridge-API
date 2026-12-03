use serde_json::{Map, Value};

use crate::pacs::config::PacsConfig;
use crate::pacs::error::BridgeError;
use crate::pacs::orthanc::OrthancClient;
use crate::pacs::patient_name;

/// Service worklist (Modality Worklist) di Orthanc.
///
/// Payload memakai format `Tags` (format `Content` lama tidak dipakai plugin orthanc-worklists).
#[derive(Debug, Clone)]
pub struct WorklistService {
    client: OrthancClient,
    config: PacsConfig,
}

impl WorklistService {
    pub fn new(client: OrthancClient, config: PacsConfig) -> Self {
        Self { client, config }
    }

    /// Buat order baru. Idempotent terhadap AccessionNumber: order yang sudah ada dikembalikan
    /// dengan `created = false`; accession sama untuk No. RM berbeda → 409 ACCESSION_CONFLICT.
    pub async fn create(&self, order: &Map<String, Value>) -> Result<Value, BridgeError> {
        let accession = text(order, "accession_number");

        if !accession.is_empty()
            && let Some(existing) = self.find_by_accession(&accession).await?
        {
            let existing_patient = text_of(existing.get("Tags"), "PatientID");
            let patient_id = text(order, "patient_id");

            if !existing_patient.is_empty()
                && !patient_id.is_empty()
                && existing_patient != patient_id
            {
                return Err(BridgeError::conflict(
                    "ACCESSION_CONFLICT",
                    format!(
                        "AccessionNumber {accession} sudah dipakai pasien lain (No. RM {existing_patient})."
                    ),
                ));
            }

            return Ok(serde_json::json!({
                "id": text_of(existing.get("ID"), ""),
                "patient_name": text_of(existing.get("Tags"), "PatientName"),
                "accession_number": accession,
                "created": false,
                "duplicate": true,
            }));
        }

        let tags = self.build_tags(order)?;
        let response = self
            .client
            .create_worklist(tags.clone())
            .await
            .map_err(BridgeError::from)?;

        Ok(serde_json::json!({
            "id": text_of(response.get("ID"), ""),
            "patient_name": text_of(tags.get("0010,0010"), ""),
            "accession_number": text_of(tags.get("0008,0050"), ""),
            "created": true,
            "duplicate": false,
        }))
    }

    pub async fn update(&self, id: &str, order: &Map<String, Value>) -> Result<Value, BridgeError> {
        let tags = self.build_tags(order)?;
        self.client
            .update_worklist(id, tags.clone())
            .await
            .map_err(BridgeError::from)?;

        Ok(serde_json::json!({
            "id": id,
            "patient_name": text_of(tags.get("0010,0010"), ""),
            "accession_number": text_of(tags.get("0008,0050"), ""),
        }))
    }

    pub async fn delete(&self, id: &str) -> Result<(), BridgeError> {
        self.client
            .delete_worklist(id)
            .await
            .map_err(BridgeError::from)
    }

    /// Nomor AccessionNumber baru mengikuti format alat: tanggal (D M YYYY) + jam
    /// (HHMMSS + milidetik), maks 16 karakter sesuai VR SH.
    pub async fn next_accession_number(&self) -> Result<String, BridgeError> {
        let (year, month, day, hour, minute, second) = crate::pacs::audit::local_parts();
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| u64::from(duration.subsec_millis()))
            .unwrap_or(0);

        let base = format!("{day}{month}{year:04}");
        let seconds = u64::from(hour) * 10_000 + u64::from(minute) * 100 + u64::from(second);
        let used = self.existing_accessions().await?;

        let starts = [seconds * 1000 + millis, seconds];
        for start in starts {
            for offset in 0..600u64 {
                let candidate = format!("{base}{}", start + offset);
                if candidate.len() <= 16 && !used.contains(&candidate) {
                    return Ok(candidate);
                }
            }
        }

        loop {
            let candidate = format!("{base}{:06}", rand::random::<u32>() % 1_000_000);
            if !used.contains(&candidate) {
                return Ok(candidate);
            }
        }
    }

    async fn existing_accessions(&self) -> Result<Vec<String>, BridgeError> {
        let items = self.client.worklists().await.map_err(BridgeError::from)?;

        Ok(items
            .iter()
            .map(|item| text_of(item.get("Tags"), "AccessionNumber"))
            .filter(|accession| !accession.is_empty())
            .collect())
    }

    pub async fn get(&self, id: &str) -> Result<Value, BridgeError> {
        self.client.worklist(id).await.map_err(BridgeError::from)
    }

    pub async fn all(&self) -> Result<Vec<Value>, BridgeError> {
        self.client.worklists().await.map_err(BridgeError::from)
    }

    pub async fn find_by_accession(
        &self,
        accession_number: &str,
    ) -> Result<Option<Value>, BridgeError> {
        let items = self.client.worklists().await.map_err(BridgeError::from)?;

        Ok(items.into_iter().find(|worklist| {
            worklist
                .get("Tags")
                .and_then(|tags| tags.get("AccessionNumber"))
                .and_then(Value::as_str)
                == Some(accession_number)
        }))
    }

    fn build_tags(&self, order: &Map<String, Value>) -> Result<Map<String, Value>, BridgeError> {
        let patient_name = text(order, "patient_name");
        let patient_id = text(order, "patient_id");
        let accession = text(order, "accession_number");
        let procedure = text(order, "procedure");

        if patient_name.is_empty()
            || patient_id.is_empty()
            || accession.is_empty()
            || procedure.is_empty()
        {
            return Err(BridgeError::validation(
                "patient_name, patient_id, accession_number, dan procedure wajib diisi",
            ));
        }

        let title = text(order, "title");
        let formatted_name = patient_name::safe(&patient_name, &title);

        let modality =
            non_empty(text(order, "modality")).unwrap_or_else(|| self.config.modality.clone());
        let station = non_empty(text(order, "station_aet"))
            .unwrap_or_else(|| self.config.calling_aet.clone());

        let (year, month, day, hour, minute, second) = crate::pacs::audit::local_parts();
        let today = format!("{year:04}{month:02}{day:02}");
        let now = format!("{hour:02}{minute:02}{second:02}");

        let start_date = non_empty(text(order, "start_date")).unwrap_or(today);
        let start_time = non_empty(text(order, "start_time")).unwrap_or(now);

        if start_date.len() != 8 || !start_date.chars().all(|c| c.is_ascii_digit()) {
            return Err(BridgeError::validation(
                "start_date harus format Ymd, contoh 20261113",
            ));
        }

        let sps_id = non_empty(text(order, "sps_id")).unwrap_or_else(|| format!("SPS-{accession}"));
        let sps_status =
            non_empty(text(order, "sps_status")).unwrap_or_else(|| "SCHEDULED".to_owned());

        let mut tags = Map::new();
        tags.insert("0008,0050".to_owned(), Value::String(accession.clone()));
        tags.insert("0010,0010".to_owned(), Value::String(formatted_name));
        tags.insert("0010,0020".to_owned(), Value::String(patient_id));
        tags.insert("0032,1060".to_owned(), Value::String(procedure.clone()));
        tags.insert(
            "0040,0100".to_owned(),
            Value::Array(vec![serde_json::json!({
                "0008,0060": modality,
                "0040,0001": station,
                "0040,0002": start_date,
                "0040,0003": start_time,
                "0040,0007": procedure,
                "0040,0009": sps_id,
                // Alat Siemens (syngo CT View&GO) memfilter MWL dengan
                // ScheduledProcedureStepStatus=SCHEDULED; tanpa tag ini C-FIND kosong.
                "0040,0020": sps_status,
            })]),
        );

        for (tag, key) in [("0010,0030", "birth_date"), ("0010,0040", "sex")] {
            let value = text(order, key);
            if !value.is_empty() {
                tags.insert(tag.to_owned(), Value::String(value));
            }
        }

        let study_uid = text(order, "study_instance_uid");
        if !study_uid.is_empty() {
            tags.insert("0020,000D".to_owned(), Value::String(study_uid));
        }

        let requested_procedure = text(order, "requested_procedure_id");
        if !requested_procedure.is_empty() {
            tags.insert("0040,1001".to_owned(), Value::String(requested_procedure));
        }

        Ok(tags)
    }
}

pub fn text(order: &Map<String, Value>, key: &str) -> String {
    order
        .get(key)
        .map(scalar)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

pub fn text_of(value: Option<&Value>, key: &str) -> String {
    match value {
        Some(Value::Object(object)) => object
            .get(key)
            .map(scalar)
            .unwrap_or_default()
            .trim()
            .to_owned(),
        Some(other) if key.is_empty() => scalar(other).trim().to_owned(),
        _ => String::new(),
    }
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => String::new(),
        _ => String::new(),
    }
}

fn non_empty(value: String) -> Option<String> {
    if value.is_empty() { None } else { Some(value) }
}
