use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::pacs::Bridge;
use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::modality::merge_devices;
use crate::pacs::respond;
use crate::pacs::settings::Settings;

pub async fn index(Extension(context): Extension<AuthContext>) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;

    let bridge = Bridge::from_setting_file();
    let service = bridge.modalities();
    let mut registered: Vec<Value> = Vec::new();
    let mut error: Option<String> = None;

    match service.list().await {
        Ok(list) => registered = list,
        Err(failure) => error = Some(failure.message),
    }

    let devices = merge_devices(&Settings::default().devices(), &registered);

    Ok(respond::ok(json!({
        "reachable": error.is_none(),
        "error": error,
        "modalities": registered,
        "devices": devices,
    })))
}

pub async fn register(
    Extension(context): Extension<AuthContext>,
    Params(aet): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;

    let settings = Settings::default();
    let Some(device) = settings.find_device(&aet) else {
        return Err(BridgeError::not_found(
            "DEVICE_NOT_FOUND",
            format!(
                "AE Title {aet} belum ada di Pengaturan → Alat Worklist (simpan dulu alatnya)."
            ),
        ));
    };

    let data = respond::body_object(&body)?;
    let host = data
        .get("host")
        .map(|value| respond::text_of_value(Some(value)))
        .filter(|value| !value.is_empty());
    let port = data
        .get("port")
        .map(|value| respond::text_of_value(Some(value)))
        .and_then(|value| value.parse::<u16>().ok());

    let configuration = Bridge::from_setting_file()
        .modalities()
        .register(&device, host.as_deref(), port)
        .await?;

    let mut event = serde_json::Map::new();
    event.insert("aet".to_owned(), json!(aet));
    event.insert(
        "host".to_owned(),
        configuration.get("Host").cloned().unwrap_or(Value::Null),
    );
    event.insert(
        "port".to_owned(),
        configuration.get("Port").cloned().unwrap_or(Value::Null),
    );
    audit::event(&context.actor(None), "modality.register", Some(&event));

    Ok(respond::ok(json!({
        "registered": true,
        "aet": aet,
        "configuration": Value::Object(configuration),
        "message": format!("Alat {aet} terdaftar di Orthanc (MWL + C-STORE)."),
    })))
}

pub async fn echo(
    Extension(context): Extension<AuthContext>,
    Params(aet): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;

    match Bridge::from_setting_file().modalities().echo(&aet, 5).await {
        Ok(result) => Ok(respond::ok(json!({
            "aet": aet,
            "echo": true,
            "result": result,
        }))),
        Err(error) => Err(error),
    }
}
