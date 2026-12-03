use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::pacs::Bridge;
use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;

/// `GET /studies/{key}/expertise` — draf AI yang sudah tersimpan.
pub async fn show(
    Extension(context): Extension<AuthContext>,
    Params(key): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;

    match Bridge::from_setting_file().expertise().stored(&key) {
        Some(draft) => Ok(respond::ok(draft)),
        None => Err(BridgeError::not_found(
            "EXPERTISE_NOT_FOUND",
            format!("Belum ada draf expertise untuk study {key}."),
        )),
    }
}

/// `POST /studies/{key}/expertise` — buat draf baru (Ollama vision).
pub async fn generate(
    Extension(context): Extension<AuthContext>,
    Params(key): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let bridge = Bridge::from_setting_file();

    if !bridge.expertise_enabled() {
        return Err(BridgeError::new(
            503,
            "EXPERTISE_DISABLED",
            "Auto expertise belum diaktifkan. Aktifkan di Pengaturan → Auto Expertise (Ollama).",
        ));
    }

    let data = respond::body_object(&body)?;
    let model = respond::text_of(&data, "model");
    let mut studies = bridge.studies();
    let expertise = bridge.expertise();
    let result = expertise
        .generate(&key, Some(model.as_str()), &mut studies)
        .await?;

    let mut event = serde_json::Map::new();
    event.insert("accession".to_owned(), json!(key));
    event.insert(
        "study_id".to_owned(),
        result.get("study_id").cloned().unwrap_or(Value::Null),
    );
    event.insert(
        "model".to_owned(),
        result.get("model").cloned().unwrap_or(Value::Null),
    );
    event.insert(
        "duration_ms".to_owned(),
        result.get("duration_ms").cloned().unwrap_or(Value::Null),
    );
    audit::event(&context.actor(None), "expertise.generate", Some(&event));

    Ok(respond::json(result, 201))
}

/// `GET /ollama/status`
pub async fn ollama_status(
    Extension(context): Extension<AuthContext>,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let bridge = Bridge::from_setting_file();
    let enabled = bridge.expertise_enabled();

    match bridge.expertise().status().await {
        Ok(status) => {
            let mut payload = status;
            if let Some(object) = payload.as_object_mut() {
                object.insert("enabled".to_owned(), Value::Bool(enabled));
            }

            Ok(respond::ok(payload))
        }
        // Dashboard tetap butuh jawaban agar bisa menampilkan pesan koneksi.
        Err(error) => Ok(respond::ok(json!({
            "enabled": enabled,
            "reachable": false,
            "base_url": bridge.config().ollama_url,
            "model": bridge.config().ollama_model,
            "error": error.message,
        }))),
    }
}
