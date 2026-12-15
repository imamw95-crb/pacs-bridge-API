use serde_json::Value;

use crate::pacs::config::PacsConfig;
use crate::pacs::error::BridgeError;
use crate::pacs::modality::ModalityService;
use crate::pacs::ollama::OllamaExpertise;
use crate::pacs::orthanc::OrthancClient;
use crate::pacs::paths;
use crate::pacs::satusehat::{SatusehatConfig, SatusehatService};
use crate::pacs::studies::StudyService;
use crate::pacs::worklist::WorklistService;

pub const VERSION: &str = "1.0.0";

/// Facade: satu pintu untuk semua operasi bridge SIMRS <-> Orthanc.
#[derive(Debug, Clone)]
pub struct Bridge {
    config: PacsConfig,
}

impl Bridge {
    pub fn new(config: PacsConfig) -> Self {
        Self { config }
    }

    pub fn from_setting_file() -> Self {
        Self::new(PacsConfig::load())
    }

    pub fn config(&self) -> &PacsConfig {
        &self.config
    }

    pub fn client(&self) -> OrthancClient {
        OrthancClient::from_config(&self.config)
    }

    pub fn worklist(&self) -> WorklistService {
        WorklistService::new(self.client(), self.config.clone())
    }

    pub fn studies(&self) -> StudyService {
        StudyService::new(self.client())
    }

    pub fn modalities(&self) -> ModalityService {
        ModalityService::new(self.client())
    }

    /// Integrasi SatuSehat: ambil encounter terkirim dari SIMRS lalu kirim study ke DCMROUTER.
    pub fn satusehat(&self) -> SatusehatService {
        SatusehatService::new(SatusehatConfig::load(), self.client())
    }

    /// Auto expertise (draf bacaan AI) memakai model vision di server Ollama LAN.
    pub fn expertise(&self) -> OllamaExpertise {
        OllamaExpertise::new(
            &self.config.ollama_url,
            &self.config.ollama_model,
            self.config.ollama_timeout,
            paths::expertise_dir(),
        )
    }

    pub fn expertise_enabled(&self) -> bool {
        self.config.ollama_enabled
    }

    /// Ringkasan kesehatan server untuk endpoint `/health`.
    pub async fn health(&self) -> Result<Value, BridgeError> {
        let client = self.client();
        let system = client.system().await.map_err(BridgeError::from)?;
        let stats = client.statistics().await.map_err(BridgeError::from)?;

        let worklist = match client.worklists().await {
            Ok(items) => serde_json::json!({
                "reachable": true,
                "count": items.len(),
                "error": Value::Null,
            }),
            Err(error) => serde_json::json!({
                "reachable": false,
                "count": Value::Null,
                "error": error.message,
            }),
        };

        Ok(serde_json::json!({
            "reachable": true,
            "base_url": client.base_url(),
            "version": system.get("Version").cloned().unwrap_or(Value::Null),
            "dicom_aet": system.get("DicomAet").cloned().unwrap_or(Value::Null),
            "dicom_port": system.get("DicomPort").cloned().unwrap_or(Value::Null),
            "count_studies": stats.get("CountStudies").cloned().unwrap_or(Value::Null),
            "count_patients": stats.get("CountPatients").cloned().unwrap_or(Value::Null),
            "count_instances": stats.get("CountInstances").cloned().unwrap_or(Value::Null),
            "worklist": worklist,
        }))
    }
}
