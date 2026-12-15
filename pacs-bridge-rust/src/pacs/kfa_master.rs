use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pacs::audit;
use crate::pacs::error::BridgeError;
use crate::pacs::immunization::KfaCandidate;
use crate::pacs::paths;
use crate::pacs::satusehat::{SatusehatApi, SatusehatConfig};

const KFA_PRODUCTS_URL: &str = "https://api-satusehat.kemkes.go.id/kfa-v2/products/all";
const PAGE_SIZE: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KfaMasterStore {
    #[serde(default)]
    pub downloaded_at: String,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub items: Vec<KfaCandidate>,
}

pub struct KfaMasterService {
    path: PathBuf,
}

impl Default for KfaMasterService {
    fn default() -> Self {
        Self::new()
    }
}

impl KfaMasterService {
    pub fn new() -> Self {
        Self {
            path: paths::kfa_master_file(),
        }
    }

    pub fn load(&self) -> Option<KfaMasterStore> {
        let raw = std::fs::read_to_string(&self.path).ok()?;
        let store: KfaMasterStore = serde_json::from_str(&raw).ok()?;
        if store.items.is_empty() {
            None
        } else {
            Some(store)
        }
    }

    fn save(&self, store: &KfaMasterStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let body = serde_json::to_string(store).map_err(|error| {
            BridgeError::internal(format!("Gagal encode master KFA: {error}"))
        })?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, body).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis master KFA (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path)
                .map_err(|_| BridgeError::internal("Tidak bisa menyimpan master KFA"))?;
        }
        Ok(())
    }

    pub fn status(&self) -> Value {
        let path_exists = self.path.exists();
        let Some(store) = self.load() else {
            return json!({
                "available": false,
                "total": 0,
                "downloaded_at": "",
                "file_size": 0,
            });
        };
        let file_size = if path_exists {
            std::fs::metadata(&self.path).map(|meta| meta.len()).unwrap_or(0)
        } else {
            0
        };
        json!({
            "available": true,
            "total": store.total.max(store.items.len()),
            "downloaded_at": store.downloaded_at,
            "file_size": file_size,
        })
    }

    /// Unduh seluruh master produk obat (MEDICATION) dari API KFA SATUSEHAT ke `data/kfa-master.json`.
    pub async fn download(&self, config: &SatusehatConfig) -> Result<Value, BridgeError> {
        let api = SatusehatApi::from_config(config).ok_or_else(|| {
            BridgeError::validation(
                "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.",
            )
        })?;
        let token = api.token().await?;
        let headers = vec![
            ("Authorization".to_owned(), format!("Bearer {token}")),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let mut items: Vec<KfaCandidate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut total = 0usize;
        let mut page = 1usize;
        let mut pages_fetched = 0usize;
        let mut expected_pages = 0usize;
        loop {
            let mut page_items = Vec::new();
            let mut attempts = 0usize;
            loop {
                attempts += 1;
                let url = format!(
                    "{KFA_PRODUCTS_URL}?page={page}&size={PAGE_SIZE}&product_type=MEDICATION"
                );
                let response = crate::pacs::ss_http::request("GET", &url, &headers, None, 90)
                    .await
                    .map_err(|error| {
                        BridgeError::new(
                            502,
                            "KFA_DOWNLOAD_FAILED",
                            format!("Koneksi ke API KFA SATUSEHAT gagal: {error}"),
                        )
                    })?;
                if !(200..300).contains(&response.status) {
                    return Err(BridgeError::new(
                        502,
                        "KFA_DOWNLOAD_FAILED",
                        format!(
                            "Gagal mengunduh master KFA (HTTP {} pada halaman {}).",
                            response.status, page
                        ),
                    ));
                }
                let value: Value = serde_json::from_str(&response.body).map_err(|error| {
                    BridgeError::new(
                        502,
                        "KFA_DOWNLOAD_FAILED",
                        format!("Respons master KFA tidak valid: {error}"),
                    )
                })?;
                if total == 0 {
                    total = value
                        .get("total")
                        .and_then(Value::as_u64)
                        .map(|value| value as usize)
                        .unwrap_or(0);
                    if total > 0 {
                        expected_pages = total.div_ceil(PAGE_SIZE);
                    }
                }
                page_items = value
                    .get("items")
                    .and_then(|items| items.get("data"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if !page_items.is_empty() || attempts >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            pages_fetched += 1;
            for item in &page_items {
                if let Some(candidate) = KfaCandidate::from_value(item) {
                    if seen.insert(candidate.kfa_code.clone()) {
                        items.push(candidate);
                    }
                }
            }
            if page >= 100 {
                break;
            }
            if expected_pages > 0 {
                if page >= expected_pages {
                    break;
                }
            } else if page_items.len() < PAGE_SIZE {
                break;
            }
            if page_items.is_empty() {
                page += 1;
                continue;
            }
            page += 1;
        }
        let store = KfaMasterStore {
            downloaded_at: audit::now_rfc3339(),
            total: total.max(items.len()),
            items,
        };
        self.save(&store)?;
        Ok(json!({
            "success": true,
            "downloaded_at": store.downloaded_at,
            "total": store.total,
            "items": store.items.len(),
            "pages": pages_fetched,
            "file_size": std::fs::metadata(&self.path).map(|meta| meta.len()).unwrap_or(0),
        }))
    }

    /// Cari kandidat lokal berdasarkan keyword (tanpa panggil API).
    pub fn search(&self, store: &KfaMasterStore, keyword: &str, limit: usize) -> Vec<KfaCandidate> {
        let keyword = keyword.trim().to_lowercase();
        if keyword.is_empty() {
            return Vec::new();
        }
        let tokens: Vec<String> = keyword
            .split_whitespace()
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .collect();
        let generic = |token: &str| {
            matches!(
                token,
                "obat"
                    | "medicine"
                    | "tablet"
                    | "injeksi"
                    | "infus"
                    | "kapsul"
                    | "sirup"
                    | "tetes"
                    | "salep"
                    | "krim"
                    | "gel"
                    | "serbuk"
                    | "larutan"
                    | "vial"
                    | "ampul"
            )
        };
        let main_token = tokens
            .iter()
            .find(|token| token.chars().count() > 2 && !generic(token.as_str()))
            .cloned()
            .or_else(|| tokens.first().cloned())
            .unwrap_or_default();
        let mut out = Vec::new();
        for item in &store.items {
            let hay = format!(
                "{} {} {} {} {}",
                item.brand, item.name, item.dosage_form, item.manufacturer, item.product_type
            )
            .to_lowercase();
            if !main_token.is_empty() && !hay.contains(&main_token) {
                continue;
            }
            out.push(item.clone());
            if limit > 0 && out.len() >= limit {
                break;
            }
        }
        out
    }
}
