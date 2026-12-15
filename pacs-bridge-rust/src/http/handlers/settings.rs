use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use serde_json::{Value, json};

use crate::pacs::Bridge;
use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;
use crate::pacs::settings::Settings;

pub async fn show(Extension(context): Extension<AuthContext>) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;

    let settings = Settings::default();
    let mut payload = Value::Object(settings.public_values());
    if !context.is_admin
        && let Some(object) = payload.as_object_mut()
    {
        // Operator cukup butuh daftar alat & filter; rahasia bukan wewenangnya.
        object.remove("api_key");
        object.remove("has_api_key");
        object.remove("callback_key");
        object.remove("has_callback_key");
        object.remove("simrs_password");
        object.remove("has_simrs_password");
        object.remove("satusehat_client_secret");
        object.remove("has_satusehat_client_secret");
    }

    let bridge = Bridge::from_setting_file();
    let mut effective = bridge.config().effective_value();
    if let Some(object) = effective.as_object_mut() {
        object.insert(
            "ollama_enabled".to_owned(),
            Value::Bool(bridge.expertise_enabled()),
        );
    }

    Ok(respond::ok(json!({
        "settings": payload,
        "effective": effective,
    })))
}

pub async fn update(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    if !context.session_valid {
        return Err(BridgeError::forbidden(
            "Perubahan pengaturan harus melalui sesi login manager.",
        ));
    }
    auth::require_admin(&context)?;

    let data = respond::body_object(&body)?;
    let settings = Settings::default();
    let clean = settings.validate_bridge_settings(&data)?;
    settings.save(&clean)?;

    let mut event = serde_json::Map::new();
    let mut fields: Vec<&String> = clean.keys().collect();
    fields.sort();
    event.insert("fields".to_owned(), json!(fields));
    audit::event(&context.actor(None), "settings.update", Some(&event));

    Ok(respond::ok(json!({
        "saved": true,
        "settings": Value::Object(settings.public_values()),
    })))
}

pub async fn api_key(Extension(context): Extension<AuthContext>) -> Result<Response, BridgeError> {
    if !context.session_valid {
        return Err(BridgeError::forbidden(
            "API key hanya bisa dilihat lewat sesi login manager.",
        ));
    }
    auth::require_admin(&context)?;

    let settings = Settings::default();
    let full = settings
        .all()
        .get("api_key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    audit::event(&context.actor(None), "api_key.view", None);

    Ok(respond::ok(json!({
        "has_api_key": !full.is_empty(),
        "api_key": full,
    })))
}

pub async fn password(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    if !context.session_valid {
        return Err(BridgeError::forbidden(
            "Ganti password harus melalui sesi login.",
        ));
    }
    auth::require(&context)?;

    let data = respond::body_object(&body)?;
    let current = respond::text_of(&data, "current_password");
    let new_password = respond::text_of(&data, "new_password");
    let username = context.user.clone().unwrap_or_default();

    let settings = Settings::default();
    if !settings.verify_credentials(&username, &current) {
        return Err(BridgeError::new(
            400,
            "INVALID_PASSWORD",
            "Password lama salah.",
        ));
    }
    if new_password.chars().count() < 4 {
        return Err(BridgeError::validation("Password baru minimal 4 karakter."));
    }

    settings.set_user_password(&username, &new_password)?;

    let mut event = serde_json::Map::new();
    event.insert("username".to_owned(), json!(username));
    audit::event(&context.actor(None), "user.password_change", Some(&event));

    Ok(respond::ok(json!({ "saved": true })))
}
