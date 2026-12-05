use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use serde_json::json;

use crate::pacs::audit::Actor;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;
use crate::pacs::settings::Settings;

pub async fn login(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    let data = respond::body_object(&body)?;
    let username = respond::text_of(&data, "username");
    let password = respond::text_of(&data, "password");
    let actor = context.actor(None);

    match auth::login(&username, &password) {
        Ok((cookie, user, role)) => {
            let mut event = serde_json::Map::new();
            event.insert("username".to_owned(), json!(user));
            crate::pacs::audit::event(
                &Actor {
                    via: "session".to_owned(),
                    user: Some(user.clone()),
                    role: Some(role.clone()),
                    ip: None,
                },
                "auth.login",
                Some(&event),
            );

            Ok(respond::ok(json!({
                "authenticated": true,
                "user": user,
                "role": role,
            }))
            .with_cookie((auth::cookie_name(), cookie)))
        }
        Err(error) => {
            let mut event = serde_json::Map::new();
            event.insert("username".to_owned(), json!(username));
            crate::pacs::audit::event(&actor, "auth.login_failed", Some(&event));

            Err(error)
        }
    }
}

pub async fn logout(Extension(context): Extension<AuthContext>) -> Response {
    let mut event = serde_json::Map::new();
    event.insert("username".to_owned(), json!(context.user));
    crate::pacs::audit::event(&context.actor(None), "auth.logout", Some(&event));

    respond::ok(json!({ "authenticated": false })).without_cookie(auth::cookie_name())
}

pub async fn me(Extension(context): Extension<AuthContext>) -> Response {
    let settings = Settings::default();
    let has_password = settings
        .public_values()
        .get("has_password")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);

    // Label alat untuk tab Study & Gambar peran perawat (mis. "USG Jantung"):
    // dicari dari daftar alat berdasarkan StationName/AET pembatasnya.
    let mut scope_label = String::new();
    let mut scope_modality = String::new();
    if context.is_perawat() {
        let (aet, station) = settings.perawat_scope();
        let devices = settings.devices();
        let device = devices
            .iter()
            .find(|device| {
                !station.is_empty() && device.station.eq_ignore_ascii_case(&station)
            })
            .or_else(|| {
                devices
                    .iter()
                    .find(|device| !aet.is_empty() && device.aet.eq_ignore_ascii_case(&aet))
            });
        if let Some(device) = device {
            scope_label = device.name.clone();
            scope_modality = device.modality.clone();
        }
    }

    respond::ok(json!({
        "authenticated": context.authenticated(),
        "via": context.via(),
        "user": context.user,
        "role": if context.session_valid {
            context.role.clone()
        } else if context.api_key_valid {
            Some("api-key".to_owned())
        } else {
            None
        },
        "is_admin": context.is_admin,
        "default_credentials": !has_password,
        "perawat_label": scope_label,
        "perawat_modality": scope_modality,
    }))
}
