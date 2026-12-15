use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pacs::audit;
use crate::pacs::error::BridgeError;
use crate::pacs::paths;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PractitionerMapEntry {
    #[serde(default)]
    pub nama: String,
    #[serde(default)]
    pub nik: String,
    #[serde(default)]
    pub practitioner_id: String,
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PractitionerMapStore {
    #[serde(default)]
    entries: std::collections::BTreeMap<String, PractitionerMapEntry>,
}

pub struct PractitionerMapService {
    path: PathBuf,
}

impl Default for PractitionerMapService {
    fn default() -> Self {
        Self::new()
    }
}

impl PractitionerMapService {
    pub fn new() -> Self {
        Self {
            path: paths::practitioner_map_file(),
        }
    }

    fn load(&self) -> PractitionerMapStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return PractitionerMapStore::default();
        };
        serde_json::from_str::<PractitionerMapStore>(&raw).unwrap_or_default()
    }

    fn save_store(&self, store: &PractitionerMapStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let body = serde_json::to_string_pretty(store).map_err(|error| {
            BridgeError::internal(format!("Gagal encode mapping Practitioner: {error}"))
        })?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{body}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis mapping Practitioner (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path)
                .map_err(|_| BridgeError::internal("Tidak bisa menyimpan mapping Practitioner"))?;
        }
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<PractitionerMapEntry> {
        let key = name_key(name);
        if key.is_empty() {
            return None;
        }
        let store = self.load();
        store
            .entries
            .get(&key)
            .cloned()
            .filter(|entry| !entry.practitioner_id.trim().is_empty())
    }

    pub fn save(
        &self,
        name: &str,
        nik: &str,
        practitioner_id: &str,
        display: &str,
        source: &str,
    ) -> Result<(), BridgeError> {
        let key = name_key(name);
        if key.is_empty() || practitioner_id.trim().is_empty() {
            return Ok(());
        }
        let mut store = self.load();
        let entry = PractitionerMapEntry {
            nama: name.trim().to_owned(),
            nik: nik.trim().to_owned(),
            practitioner_id: practitioner_id.trim().to_owned(),
            display: display.trim().to_owned(),
            source: source.to_owned(),
            updated_at: audit::now_rfc3339(),
        };
        store.entries.insert(key, entry);
        self.save_store(&store)
    }

    pub fn list(&self) -> Vec<Value> {
        let store = self.load();
        store
            .entries
            .values()
            .map(|entry| {
                json!({
                    "nama": entry.nama,
                    "nik": entry.nik,
                    "practitioner_id": entry.practitioner_id,
                    "display": entry.display,
                    "source": entry.source,
                    "updated_at": entry.updated_at,
                })
            })
            .collect()
    }
}

fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}
