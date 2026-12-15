use laravel::http::client::{self, PendingRequest, StreamedResponse};
use serde_json::{Map, Value};

use crate::pacs::config::PacsConfig;
use crate::pacs::error::OrthancError;

/// HTTP client tipis untuk REST API Orthanc (port 8042).
#[derive(Debug, Clone)]
pub struct OrthancClient {
    base_url: String,
    timeout: u64,
    auth: Option<(String, String)>,
}

impl OrthancClient {
    pub fn from_config(config: &PacsConfig) -> Self {
        let auth = config
            .user
            .as_ref()
            .map(|user| (user.clone(), config.password.clone().unwrap_or_default()));

        Self {
            base_url: config.base_url(),
            timeout: config.timeout,
            auth,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn system(&self) -> Result<Value, OrthancError> {
        self.json("GET", "/system", None).await
    }

    pub async fn statistics(&self) -> Result<Value, OrthancError> {
        self.json("GET", "/statistics", None).await
    }

    /// Sequence perubahan terakhir Orthanc.
    pub async fn last_sequence(&self) -> Result<i64, OrthancError> {
        let data = self.json("GET", "/changes?last=true", None).await?;

        Ok(data.get("Last").and_then(Value::as_i64).unwrap_or(0))
    }

    /// Daftar perubahan Orthanc sejak sequence tertentu (`/changes`).
    pub async fn changes(
        &self,
        since: i64,
        limit: usize,
        expand: bool,
    ) -> Result<Value, OrthancError> {
        let mut query = vec![
            ("since", since.max(0).to_string()),
            ("limit", limit.max(1).to_string()),
        ];
        if expand {
            query.push(("expand", "true".to_owned()));
        }
        let path = with_query("/changes", &query);

        self.json("GET", &path, None).await
    }

    /// Cari resource (Study/Series/Instance/Patient) memakai `/tools/find`.
    pub async fn find(
        &self,
        query: &Map<String, Value>,
        level: &str,
        limit: usize,
        expand: bool,
        order_by: &[(&str, &str, &str)],
    ) -> Result<Vec<Value>, OrthancError> {
        let mut payload = Map::new();
        payload.insert("Level".to_owned(), Value::String(level.to_owned()));
        payload.insert("Query".to_owned(), Value::Object(query.clone()));
        payload.insert("Expand".to_owned(), Value::Bool(expand));
        if limit > 0 {
            payload.insert("Limit".to_owned(), Value::from(limit));
        }
        if !order_by.is_empty() {
            let order: Vec<Value> = order_by
                .iter()
                .map(|(kind, key, direction)| {
                    serde_json::json!({ "Type": kind, "Key": key, "Direction": direction })
                })
                .collect();
            payload.insert("OrderBy".to_owned(), Value::Array(order));
        }

        let result = self
            .json("POST", "/tools/find", Some(Value::Object(payload)))
            .await?;

        let mut out = Vec::new();
        match result {
            Value::Array(items) => {
                for item in items {
                    match item {
                        // Tanpa `Expand`, Orthanc mengembalikan daftar ID string.
                        Value::String(id) => out.push(Value::String(id)),
                        other => out.push(other),
                    }
                }
            }
            _ => {}
        }

        Ok(out)
    }

    /// Petakan DICOM UID ke resource Orthanc (`/tools/lookup`).
    pub async fn lookup(&self, uid: &str) -> Result<Vec<Value>, OrthancError> {
        let raw = self
            .raw_request("POST", "/tools/lookup", Some(RawBody::Text(uid.to_owned())))
            .await?;

        if raw.trim().is_empty() {
            return Ok(Vec::new());
        }

        match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Array(items)) => Ok(items),
            _ => Err(OrthancError::new(
                "Respons Orthanc bukan JSON yang valid untuk /tools/lookup",
                0,
                raw,
            )),
        }
    }

    pub async fn study(&self, id: &str) -> Result<Value, OrthancError> {
        self.json("GET", &format!("/studies/{}", encode(id)), None)
            .await
    }

    pub async fn series(&self, id: &str) -> Result<Value, OrthancError> {
        self.json("GET", &format!("/series/{}", encode(id)), None)
            .await
    }

    pub async fn instance(&self, id: &str) -> Result<Value, OrthancError> {
        self.json("GET", &format!("/instances/{}", encode(id)), None)
            .await
    }

    pub async fn simplified_tags(
        &self,
        instance_id: &str,
    ) -> Result<Map<String, Value>, OrthancError> {
        let value = self
            .json(
                "GET",
                &format!("/instances/{}/simplified-tags", encode(instance_id)),
                None,
            )
            .await?;

        Ok(value.as_object().cloned().unwrap_or_default())
    }

    /// Daftar instance satu seri beserta status berwarna (QIDO-RS).
    pub async fn instance_color_info(
        &self,
        study_uid: &str,
        series_uid: &str,
    ) -> Result<Vec<(String, bool)>, OrthancError> {
        let path = format!(
            "/dicom-web/studies/{}/series/{}/instances?includefield=00280002,00280004",
            encode(study_uid),
            encode(series_uid)
        );
        let items = self.json("GET", &path, None).await?;

        let mut out = Vec::new();
        if let Value::Array(rows) = items {
            for row in rows {
                let Some(object) = row.as_object() else {
                    continue;
                };
                let uid = object
                    .get("00080018")
                    .and_then(|v| v.get("Value"))
                    .and_then(|v| v.get(0))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if uid.is_empty() {
                    continue;
                }
                let samples = object
                    .get("00280002")
                    .and_then(|v| v.get("Value"))
                    .and_then(|v| v.get(0))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let photometric = object
                    .get("00280004")
                    .and_then(|v| v.get("Value"))
                    .and_then(|v| v.get(0))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_uppercase();

                let colored = samples >= 3
                    || photometric.starts_with("RGB")
                    || photometric.starts_with("YBR")
                    || photometric.starts_with("PALETTE");
                out.push((uid, colored));
            }
        }

        Ok(out)
    }

    pub async fn study_instances(&self, study_id: &str) -> Result<Vec<String>, OrthancError> {
        let value = self
            .json(
                "GET",
                &format!("/studies/{}/instances", encode(study_id)),
                None,
            )
            .await?;

        Ok(string_array(value))
    }

    pub async fn modalities(&self) -> Result<Vec<String>, OrthancError> {
        let value = self.json("GET", "/modalities", None).await?;

        Ok(string_array(value))
    }

    pub async fn modality_configuration(
        &self,
        id: &str,
    ) -> Result<Map<String, Value>, OrthancError> {
        let value = self
            .json(
                "GET",
                &format!("/modalities/{}/configuration", encode(id)),
                None,
            )
            .await?;

        Ok(value.as_object().cloned().unwrap_or_default())
    }

    pub async fn register_modality(
        &self,
        id: &str,
        configuration: &Map<String, Value>,
    ) -> Result<(), OrthancError> {
        self.json(
            "PUT",
            &format!("/modalities/{}", encode(id)),
            Some(Value::Object(configuration.clone())),
        )
        .await?;

        Ok(())
    }

    pub async fn modality_echo(&self, id: &str, timeout: u64) -> Result<Value, OrthancError> {
        self.json(
            "POST",
            &format!("/modalities/{}/echo", encode(id)),
            Some(serde_json::json!({ "Timeout": timeout })),
        )
        .await
    }

    pub async fn modality_query(
        &self,
        modality: &str,
        query: &Map<String, Value>,
        level: &str,
    ) -> Result<String, OrthancError> {
        let value = self
            .json(
                "POST",
                &format!("/modalities/{}/query", encode(modality)),
                Some(serde_json::json!({
                    "Level": level,
                    "Query": Value::Object(query.clone()),
                    "Normalize": true,
                })),
            )
            .await?;

        Ok(value
            .get("ID")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    }

    pub async fn query_answers(&self, query_id: &str) -> Result<Vec<Value>, OrthancError> {
        let value = self
            .json(
                "GET",
                &format!("/queries/{}/answers", encode(query_id)),
                None,
            )
            .await?;

        Ok(match value {
            Value::Array(items) => items,
            _ => Vec::new(),
        })
    }

    pub async fn query_answer_content(
        &self,
        query_id: &str,
        index: &Value,
    ) -> Result<Map<String, Value>, OrthancError> {
        let index = match index {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let value = self
            .json(
                "GET",
                &format!(
                    "/queries/{}/answers/{}/content",
                    encode(query_id),
                    encode(&index)
                ),
                None,
            )
            .await?;

        Ok(value.as_object().cloned().unwrap_or_default())
    }

    pub async fn delete_query(&self, query_id: &str) -> Result<(), OrthancError> {
        self.raw_request("DELETE", &format!("/queries/{}", encode(query_id)), None)
            .await?;

        Ok(())
    }

    /// C-GET dari modality lain (Orthanc jadi SCU, sumber = PACS lain).
    pub async fn modality_get(
        &self,
        modality: &str,
        resources: Vec<Value>,
        level: &str,
        timeout: u64,
    ) -> Result<String, OrthancError> {
        let value = self
            .json(
                "POST",
                &format!("/modalities/{}/get", encode(modality)),
                Some(serde_json::json!({
                    "Level": level,
                    "Resources": resources,
                    "Permissive": true,
                    "Synchronous": false,
                    "Timeout": timeout,
                })),
            )
            .await?;

        Ok(value
            .get("ID")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    }

    /// C-STORE resource Orthanc ke modality lain (mis. DICOM Router Kemenkes).
    pub async fn modality_store(
        &self,
        modality: &str,
        resources: Vec<Value>,
        timeout: u64,
    ) -> Result<String, OrthancError> {
        let value = self
            .json(
                "POST",
                &format!("/modalities/{}/store", encode(modality)),
                Some(serde_json::json!({
                    "Resources": resources,
                    "Synchronous": false,
                    "Timeout": timeout,
                })),
            )
            .await?;

        Ok(value
            .get("ID")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    }

    pub async fn job(&self, id: &str) -> Result<Value, OrthancError> {
        self.json("GET", &format!("/jobs/{}", encode(id)), None)
            .await
    }

    /// Tunggu job Orthanc sampai tidak lagi berjalan.
    pub async fn wait_job(&self, id: &str, timeout: u64) -> Result<Value, OrthancError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);

        loop {
            let job = self.job(id).await?;
            let state = job.get("State").and_then(Value::as_str).unwrap_or("");
            if !matches!(state, "Pending" | "Running" | "Paused" | "Retry") {
                return Ok(job);
            }
            if std::time::Instant::now() >= deadline {
                return Err(OrthancError::new(
                    format!("Job Orthanc {id} belum selesai setelah {timeout} detik"),
                    0,
                    "",
                ));
            }

            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }

    pub async fn worklists(&self) -> Result<Vec<Value>, OrthancError> {
        let value = self.json("GET", "/worklists", None).await?;

        Ok(match value {
            Value::Array(items) => items,
            _ => Vec::new(),
        })
    }

    pub async fn create_worklist(&self, tags: Map<String, Value>) -> Result<Value, OrthancError> {
        self.json(
            "POST",
            "/worklists/create",
            Some(serde_json::json!({ "Tags": Value::Object(tags) })),
        )
        .await
    }

    pub async fn update_worklist(
        &self,
        id: &str,
        tags: Map<String, Value>,
    ) -> Result<Value, OrthancError> {
        self.json(
            "PUT",
            &format!("/worklists/{}", encode(id)),
            Some(serde_json::json!({ "Tags": Value::Object(tags) })),
        )
        .await
    }

    pub async fn delete_worklist(&self, id: &str) -> Result<(), OrthancError> {
        self.raw_request("DELETE", &format!("/worklists/{}", encode(id)), None)
            .await?;

        Ok(())
    }

    pub async fn worklist(&self, id: &str) -> Result<Value, OrthancError> {
        self.json("GET", &format!("/worklists/{}", encode(id)), None)
            .await
    }

    /// Ambil body biner (gambar, file DICOM, ZIP).
    pub async fn binary(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<u8>, OrthancError> {
        let path = with_query(path, query);
        let request = self.prepare(client::get(self.url(&path)));

        let response = request
            .timeout(std::time::Duration::from_secs(self.timeout))
            .await
            .map_err(|error| {
                OrthancError::connection(format!(
                    "Koneksi ke Orthanc gagal ({}): {error}",
                    self.url(&path)
                ))
            })?;

        let status = response.status().as_u16();
        if status >= 400 {
            return Err(OrthancError::new(
                format!("Orthanc GET {path} -> HTTP {status}"),
                status,
                response.text().to_string(),
            ));
        }

        Ok(response.bytes().to_vec())
    }

    /// Buka respons biner sebagai stream (arsip ZIP study CT bisa >100 MB).
    pub async fn open_stream(&self, path: &str) -> Result<BinaryStream, OrthancError> {
        let request = self.prepare(client::get(self.url(path)));

        let response = request
            .timeout(std::time::Duration::from_secs(self.timeout.max(300)))
            .stream()
            .await
            .map_err(|error| {
                OrthancError::connection(format!(
                    "Koneksi ke Orthanc gagal ({}): {error}",
                    self.url(path)
                ))
            })?;

        let status = response.status().as_u16();
        if status >= 400 {
            let body = response
                .into_response()
                .await
                .map(|buffered| buffered.text().to_string())
                .unwrap_or_default();

            return Err(OrthancError::new(
                format!("Orthanc GET {path} -> HTTP {status}"),
                status,
                body,
            ));
        }

        let content_type = response.header("content-type").unwrap_or("").to_owned();
        let content_length = response
            .header("content-length")
            .and_then(|value| value.parse::<u64>().ok());

        Ok(BinaryStream {
            status,
            content_type,
            content_length,
            response,
        })
    }

    pub async fn json(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, OrthancError> {
        let raw = self
            .raw_request(method, path, body.map(RawBody::Json))
            .await?;

        if raw.trim().is_empty() {
            return Ok(Value::Null);
        }

        serde_json::from_str::<Value>(&raw).map_err(|_| {
            OrthancError::new(
                format!("Respons Orthanc bukan JSON yang valid untuk {path}"),
                0,
                raw,
            )
        })
    }

    async fn raw_request(
        &self,
        method: &str,
        path: &str,
        body: Option<RawBody>,
    ) -> Result<String, OrthancError> {
        let url = self.url(path);
        let base = match method {
            "POST" => client::post(url.clone()),
            "PUT" => client::put(url.clone()),
            "DELETE" => client::delete(url.clone()),
            "PATCH" => client::patch(url.clone()),
            _ => client::get(url.clone()),
        };

        let request: PendingRequest = match body {
            Some(RawBody::Json(value)) => base.json(value),
            Some(RawBody::Text(text)) => base.body(text, "text/plain"),
            None => base,
        };

        let response = self
            .prepare(request)
            .timeout(std::time::Duration::from_secs(self.timeout))
            .await
            .map_err(|error| {
                OrthancError::connection(format!("Koneksi ke Orthanc gagal ({url}): {error}"))
            })?;

        let status = response.status().as_u16();
        if status >= 400 {
            return Err(OrthancError::new(
                format!("Orthanc {method} {path} -> HTTP {status}"),
                status,
                response.text().to_string(),
            ));
        }

        Ok(response.text().to_string())
    }

    fn prepare(&self, request: PendingRequest) -> PendingRequest {
        match &self.auth {
            Some((user, password)) => request.basic_auth(user, password),
            None => request,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), path)
    }
}

pub struct BinaryStream {
    pub status: u16,
    pub content_type: String,
    pub content_length: Option<u64>,
    pub response: StreamedResponse,
}

enum RawBody {
    Json(Value),
    Text(String),
}

fn string_array(value: Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text),
                Value::Number(number) => Some(number.to_string()),
                // Sebagian endpoint Orthanc mengembalikan objek penuh, bukan ID saja.
                Value::Object(object) => {
                    object.get("ID").and_then(Value::as_str).map(str::to_owned)
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `rawurlencode()` versi PHP untuk potongan path.
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }

    out
}

/// Susun query string; nilai kosong dilewati seperti `array_filter()` pada versi PHP.
pub fn with_query(path: &str, query: &[(&str, String)]) -> String {
    let parts: Vec<String> = query
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect();

    if parts.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", parts.join("&"))
    }
}
