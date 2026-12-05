use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value};

use crate::pacs::error::OllamaError;
use crate::pacs::studies::StudyService;

pub const PROMPT_VERSION: &str = "v1";
const IMAGE_WIDTH: u32 = 1024;

const PROMPT: &str = r#"Anda asisten radiologi yang konservatif. Anda hanya menerima SATU gambar representatif
dari pemeriksaan %JENIS%.

Aturan wajib:
- Jangan menyebut temuan yang tidak jelas terlihat; bila ragu tulis "tidak dapat dinilai".
- Jangan menyimpulkan efusi, konsolidasi, atau massa tanpa bukti jelas (meniskus, hilangnya siluet, air bronchogram, batas lesi).
- Bila struktur dalam batas normal, tulis "dalam batas normal".
- Sebutkan bahwa penilaian terbatas pada satu gambar.

Balas HANYA JSON valid (tanpa markdown) dengan kunci:
{"kualitas":"","temuan_utama":"","temuan_lain":"","kesan":"","rekomendasi":"","keyakinan":"tinggi|sedang|rendah"}"#;

const DRAFT_KEYS: [&str; 6] = [
    "kualitas",
    "temuan_utama",
    "temuan_lain",
    "kesan",
    "rekomendasi",
    "keyakinan",
];

/// Draf "expertise" otomatis dari satu gambar study memakai model vision Ollama (LAN).
///
/// Hasil selalu draf untuk diverifikasi dokter; citra dirender TANPA watermark.
#[derive(Debug, Clone)]
pub struct OllamaExpertise {
    base_url: String,
    model: String,
    timeout: u64,
    store_dir: std::path::PathBuf,
}

impl OllamaExpertise {
    pub fn new(base_url: &str, model: &str, timeout: u64, store_dir: std::path::PathBuf) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            model: model.to_owned(),
            timeout: timeout.max(5),
            store_dir,
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// Status server Ollama + daftar model vision yang tersedia.
    pub async fn status(&self) -> Result<Value, OllamaError> {
        let version = match self.request("GET", "/api/version", None).await {
            Ok(value) => value
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            Err(_) => String::new(),
        };

        let tags = self.request("GET", "/api/tags", None).await?;
        let mut models: Vec<Value> = Vec::new();
        let mut vision: Vec<String> = Vec::new();

        if let Some(items) = tags.get("models").and_then(Value::as_array) {
            for item in items {
                let Some(object) = item.as_object() else {
                    continue;
                };
                let Some(name) = object.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let capabilities: Vec<&str> = object
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let has_vision = capabilities.contains(&"vision");
                models.push(serde_json::json!({ "name": name, "vision": has_vision }));
                if has_vision {
                    vision.push(name.to_owned());
                }
            }
        }

        // Sebagian build Ollama (mis. 0.33.x) tidak mencantumkan `vision` di /api/tags
        // untuk model tertentu padahal /api/show menyebutnya.
        if !vision.iter().any(|name| name == &self.model)
            && let Some(index) = models.iter().position(|item| {
                item.get("name").and_then(Value::as_str) == Some(self.model.as_str())
            })
        {
            let show = self
                .request(
                    "POST",
                    "/api/show",
                    Some(serde_json::json!({ "model": self.model })),
                )
                .await;
            if let Ok(show) = show
                && show
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().any(|item| item.as_str() == Some("vision")))
                    .unwrap_or(false)
            {
                models[index] = serde_json::json!({ "name": self.model, "vision": true });
                vision.push(self.model.clone());
            }
        }

        Ok(serde_json::json!({
            "reachable": true,
            "base_url": self.base_url,
            "version": if version.is_empty() { Value::Null } else { Value::String(version) },
            "model": self.model,
            "model_ready": vision.iter().any(|name| name == &self.model),
            "models": models,
            "vision_models": vision,
        }))
    }

    /// Buat draf expertise baru untuk satu study.
    pub async fn generate(
        &self,
        key: &str,
        model: Option<&str>,
        studies: &mut StudyService,
    ) -> Result<Value, crate::pacs::error::BridgeError> {
        let key = key.trim();
        if !is_study_key(key) {
            return Err(crate::pacs::error::BridgeError::validation(
                "Kunci study tidak valid.",
            ));
        }

        let model = model
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&self.model)
            .to_owned();
        if !is_model_name(&model) {
            return Err(crate::pacs::error::BridgeError::validation(format!(
                "Nama model Ollama tidak valid: {model}"
            )));
        }

        let Some(study) = studies.find_one_by_key(key).await? else {
            return Err(crate::pacs::error::BridgeError::validation(format!(
                "Study {key} belum masuk ke PACS."
            )));
        };

        let study_id = study
            .get("ID")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let Some(reference) = studies.first_instance(&study_id).await? else {
            return Err(crate::pacs::error::BridgeError::validation(format!(
                "Study {key} belum memiliki gambar untuk dianalisis."
            )));
        };

        let png = studies
            .render_png(&reference.instance_id, Some(IMAGE_WIDTH), None, None)
            .await?;
        if png.is_empty() {
            return Err(crate::pacs::error::BridgeError::validation(format!(
                "Gambar study {key} gagal dirender."
            )));
        }

        let description = study
            .get("MainDicomTags")
            .and_then(|tags| tags.get("StudyDescription"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();

        let mut jenis = if reference.modality.is_empty() {
            "radiologi".to_owned()
        } else {
            format!("modalitas {}", reference.modality)
        };
        if !description.is_empty() {
            jenis.push_str(&format!(" (\"{description}\")"));
        }
        let prompt = PROMPT.replace("%JENIS%", &jenis);

        let started = std::time::Instant::now();
        let response = self
            .request(
                "POST",
                "/api/generate",
                Some(serde_json::json!({
                    "model": model,
                    "prompt": prompt,
                    "images": [BASE64.encode(&png)],
                    "stream": false,
                    "think": false,
                    "format": "json",
                    "options": { "temperature": 0, "num_predict": 800 },
                })),
            )
            .await;
        let duration_ms = started.elapsed().as_millis() as u64;
        let response = response?;

        let answer = response
            .get("response")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let parsed_value = serde_json::from_str::<Value>(&answer).ok();
        let parsed = parsed_value.as_ref().map(Value::is_object).unwrap_or(false);
        let draft = if parsed {
            parsed_value.unwrap_or(Value::Null)
        } else {
            serde_json::json!({ "kesan": answer })
        };

        let mut result = serde_json::json!({
            "study_key": key,
            "study_id": study_id,
            "accession": study
                .get("MainDicomTags")
                .and_then(|tags| tags.get("AccessionNumber"))
                .and_then(Value::as_str)
                .unwrap_or(""),
            "modality": reference.modality,
            "study_description": description,
            "study_date": study
                .get("MainDicomTags")
                .and_then(|tags| tags.get("StudyDate"))
                .and_then(Value::as_str)
                .unwrap_or(""),
            "model": model,
            "prompt_version": PROMPT_VERSION,
            "generated_at": crate::pacs::audit::now_rfc3339(),
            "duration_ms": duration_ms,
            "eval_count": response.get("eval_count").and_then(Value::as_i64).unwrap_or(0),
            "parsed": parsed,
            "draft": normalize_draft(draft.as_object()),
            "disclaimer": "DRAF AI — wajib diverifikasi dokter/radiolog sebelum dipakai.",
        });

        if !parsed && let Some(object) = result.as_object_mut() {
            object.insert("raw".to_owned(), Value::String(answer));
        }

        self.store(key, &result)?;

        Ok(result)
    }

    /// Draf yang sudah tersimpan (None bila belum pernah dibuat).
    pub fn stored(&self, key: &str) -> Option<Value> {
        let path = self.store_path(key)?;
        let raw = std::fs::read_to_string(path).ok()?;

        serde_json::from_str::<Value>(&raw).ok()
    }

    fn store(&self, key: &str, data: &Value) -> Result<(), crate::pacs::error::BridgeError> {
        let Some(path) = self.store_path(key) else {
            return Ok(());
        };
        crate::pacs::paths::ensure_dir(&self.store_dir);

        let json = serde_json::to_string_pretty(data).map_err(|error| {
            crate::pacs::error::BridgeError::internal(format!(
                "Gagal encode draf expertise: {error}"
            ))
        })?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            crate::pacs::error::BridgeError::internal(format!(
                "Tidak bisa menyimpan draf expertise ke {}",
                path.display()
            ))
        })?;
        std::fs::rename(&tmp, &path).map_err(|_| {
            crate::pacs::error::BridgeError::internal(format!(
                "Tidak bisa menyimpan draf expertise ke {}",
                path.display()
            ))
        })
    }

    fn store_path(&self, key: &str) -> Option<std::path::PathBuf> {
        let safe: String = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .collect();
        if safe.is_empty() {
            return None;
        }

        Some(self.store_dir.join(format!("{safe}.json")))
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, OllamaError> {
        if self.base_url.is_empty() {
            return Err(OllamaError::connection(
                "URL server Ollama belum diatur (Pengaturan → Auto Expertise).",
            ));
        }

        let url = format!("{}{path}", self.base_url);
        let base = match method {
            "POST" => laravel::http::client::post(url.clone()),
            _ => laravel::http::client::get(url.clone()),
        };
        let request = match body {
            Some(value) => base.json(value),
            None => base,
        };

        let response = request
            .timeout(std::time::Duration::from_secs(self.timeout))
            .await
            .map_err(|error| {
                OllamaError::connection(format!("Tidak bisa menghubungi Ollama ({url}): {error}"))
            })?;

        let status = response.status().as_u16();
        let text = response.text().to_string();
        if status >= 400 {
            return Err(OllamaError::new(
                format!("Ollama {method} {path} -> HTTP {status}"),
                status,
                text,
            ));
        }

        serde_json::from_str::<Value>(&text).map_err(|_| {
            OllamaError::new(
                format!("Respons Ollama bukan JSON yang valid untuk {path}"),
                status,
                text,
            )
        })
    }
}

fn normalize_draft(draft: Option<&Map<String, Value>>) -> Value {
    let mut clean = Map::new();
    let Some(draft) = draft else {
        for key in DRAFT_KEYS {
            clean.insert(key.to_owned(), Value::String(String::new()));
        }

        return Value::Object(clean);
    };

    for key in DRAFT_KEYS {
        let value = draft.get(key).map(scalar).unwrap_or_default();
        clean.insert(key.to_owned(), Value::String(value));
    }

    for (key, value) in draft {
        if DRAFT_KEYS.contains(&key.as_str()) {
            continue;
        }
        let text = scalar(value);
        if !text.is_empty() || value.is_string() || value.is_number() || value.is_boolean() {
            clean.insert(key.clone(), Value::String(text));
        }
    }

    Value::Object(clean)
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

fn is_study_key(value: &str) -> bool {
    let length = value.chars().count();

    (1..=128).contains(&length)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
}

fn is_model_name(value: &str) -> bool {
    let length = value.chars().count();

    (1..=80).contains(&length)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))
}
