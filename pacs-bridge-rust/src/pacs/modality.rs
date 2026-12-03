use serde_json::{Map, Value};

use crate::pacs::error::BridgeError;
use crate::pacs::orthanc::OrthancClient;

/// Pendaftaran modality DICOM ("DicomModalities") ke Orthanc lewat REST.
#[derive(Debug, Clone)]
pub struct ModalityService {
    client: OrthancClient,
}

impl ModalityService {
    pub fn new(client: OrthancClient) -> Self {
        Self { client }
    }

    /// Modality yang saat ini terdaftar di Orthanc (+ ringkasan konfigurasinya).
    pub async fn list(&self) -> Result<Vec<Value>, BridgeError> {
        let ids = self.client.modalities().await.map_err(BridgeError::from)?;
        let mut out = Vec::new();

        for id in ids {
            let mut row = serde_json::json!({
                "id": id,
                "aet": id,
                "host": "",
                "port": 0,
                "allow_find_worklist": false,
                "allow_store": false,
            });

            if let Ok(config) = self.client.modality_configuration(&id).await
                && let Some(object) = row.as_object_mut()
            {
                object.insert(
                    "aet".to_owned(),
                    Value::String(
                        config
                            .get("AET")
                            .and_then(Value::as_str)
                            .unwrap_or(&id)
                            .to_owned(),
                    ),
                );
                object.insert(
                    "host".to_owned(),
                    Value::String(
                        config
                            .get("Host")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    ),
                );
                object.insert(
                    "port".to_owned(),
                    Value::from(config.get("Port").and_then(Value::as_i64).unwrap_or(0)),
                );
                object.insert(
                    "allow_find_worklist".to_owned(),
                    Value::Bool(
                        config
                            .get("AllowFindWorklist")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    ),
                );
                object.insert(
                    "allow_store".to_owned(),
                    Value::Bool(
                        config
                            .get("AllowStore")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    ),
                );
            }

            out.push(row);
        }

        Ok(out)
    }

    /// Daftarkan (atau perbarui) modality Orthanc memakai data alat di Pengaturan.
    pub async fn register(
        &self,
        device: &crate::pacs::settings::Device,
        host: Option<&str>,
        port: Option<u16>,
    ) -> Result<Map<String, Value>, BridgeError> {
        let aet = device.aet.trim();
        if !is_aet(aet) {
            return Err(BridgeError::validation(format!(
                "AE Title alat tidak valid: {aet}"
            )));
        }

        let target_host = host
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(device.host.trim());
        if target_host.is_empty() {
            return Err(BridgeError::validation(
                "IP/host alat belum diisi — lengkapi kolom IP alat di Pengaturan.",
            ));
        }
        if !is_host(target_host) {
            return Err(BridgeError::validation(format!(
                "IP/host alat tidak valid: {target_host}"
            )));
        }

        let target_port = port
            .or(Some(device.port))
            .filter(|value| *value > 0)
            .unwrap_or(104);

        let mut config = self.existing_configuration(aet).await?;
        config
            .entry("Manufacturer")
            .or_insert_with(|| Value::String("Generic".to_owned()));
        config.insert("AET".to_owned(), Value::String(aet.to_owned()));
        config.insert("Host".to_owned(), Value::String(target_host.to_owned()));
        config.insert("Port".to_owned(), Value::from(target_port));
        for flag in [
            "AllowEcho",
            "AllowFind",
            "AllowFindWorklist",
            "AllowStore",
            "AllowGet",
            "AllowMove",
        ] {
            config.insert(flag.to_owned(), Value::Bool(true));
        }

        self.client
            .register_modality(aet, &config)
            .await
            .map_err(BridgeError::from)?;

        self.existing_configuration(aet).await
    }

    /// C-ECHO ke alat untuk memastikan alamat/port/AET-nya benar.
    pub async fn echo(&self, aet: &str, timeout: u64) -> Result<Value, BridgeError> {
        if !is_aet(aet) {
            return Err(BridgeError::validation(format!(
                "AE Title alat tidak valid: {aet}"
            )));
        }

        match self.client.modality_echo(aet, timeout).await {
            Ok(result) => Ok(result),
            Err(error) => {
                let reason = echo_failure_reason(&error.body);
                Err(BridgeError::new(
                    502,
                    "ECHO_FAILED",
                    format!("C-ECHO ke {aet} gagal: {reason}."),
                )
                .with_extra("aet", Value::String(aet.to_owned()))
                .with_extra("echo", Value::Bool(false))
                .with_extra("reason", Value::String(reason))
                .with_extra("orthanc_body", Value::String(error.body)))
            }
        }
    }

    async fn existing_configuration(&self, aet: &str) -> Result<Map<String, Value>, BridgeError> {
        match self.client.modality_configuration(aet).await {
            Ok(config) => Ok(config),
            Err(error) if error.status == 404 => Ok(Map::new()),
            Err(error) => Err(BridgeError::from(error)),
        }
    }
}

/// Ringkas alasan kegagalan C-ECHO dari body error Orthanc.
pub fn echo_failure_reason(body: &str) -> String {
    let mut details = String::new();
    if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(body) {
        details = object
            .get("Details")
            .or_else(|| object.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
    }
    if details.is_empty() {
        details = body.trim().to_owned();
    }
    if details.is_empty() {
        return "Orthanc tidak memberi detail".to_owned();
    }

    let lowered = details.to_lowercase();
    let hints = [
        (
            "dul association rejected",
            "ditolak tujuan (DUL Association Rejected) — AET/IP/port tujuan bukan alat yang dituju",
        ),
        (
            "called ae title",
            "AET tujuan tidak cocok (Called AE Title) — periksa AE Title alat",
        ),
        (
            "connection refused",
            "port tujuan tertutup (connection refused) — periksa port DICOM alat",
        ),
        (
            "no route to host",
            "IP tujuan tidak terjangkau (no route to host) — periksa IP/jaringan alat",
        ),
        (
            "timeout",
            "tidak ada jawaban sampai timeout — alat tidak merespons",
        ),
        ("unknown modality", "AE Title belum terdaftar di Orthanc"),
    ];
    for (needle, hint) in hints {
        if lowered.contains(needle) {
            return hint.to_owned();
        }
    }

    details
}

/// Gabungkan alat di Pengaturan dengan modality yang benar-benar terdaftar di Orthanc.
pub fn merge_devices(
    devices: &[crate::pacs::settings::Device],
    registered: &[Value],
) -> Vec<Value> {
    let mut out = Vec::new();

    for device in devices {
        let matched = registered.iter().find(|row| {
            row.get("id")
                .and_then(Value::as_str)
                .map(|id| id.eq_ignore_ascii_case(&device.aet))
                .unwrap_or(false)
        });

        out.push(serde_json::json!({
            "name": device.name,
            "aet": device.aet,
            "modality": device.modality,
            "host": device.host,
            "port": device.port,
            "registered": matched.is_some(),
            "orthanc": matched.cloned().unwrap_or(Value::Null),
        }));
    }

    out
}

fn is_aet(value: &str) -> bool {
    let length = value.chars().count();

    (1..=16).contains(&length)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_host(value: &str) -> bool {
    let length = value.chars().count();
    if !(1..=64).contains(&length) {
        return false;
    }
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };

    first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}
