use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;
use crate::pacs::settings::{ROLE_OPERATOR, ROLES, Settings};

pub async fn index(Extension(context): Extension<AuthContext>) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;

    let settings = Settings::default();
    let me = context.user.clone().unwrap_or_default();
    let users: Vec<Value> = settings
        .users()
        .into_iter()
        .map(|user| {
            json!({
                "username": user.username.clone(),
                "role": user.role,
                "is_self": user.username.eq_ignore_ascii_case(&me),
                "has_password": !user.password_hash.is_empty(),
            })
        })
        .collect();

    Ok(respond::ok(json!({ "users": users, "roles": ROLES })))
}

pub async fn store(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;

    let data = respond::body_object(&body)?;
    let username = respond::text_of(&data, "username");
    let password = respond::text_of(&data, "password");
    let role = {
        let value = respond::text_of(&data, "role");
        if value.is_empty() {
            ROLE_OPERATOR.to_owned()
        } else {
            value
        }
    };

    Settings::default().add_user(&username, &password, &role)?;

    let mut event = serde_json::Map::new();
    event.insert("username".to_owned(), json!(username));
    event.insert("role".to_owned(), json!(role));
    audit::event(&context.actor(None), "user.create", Some(&event));

    Ok(respond::json(json!({ "created": true }), 201))
}

pub async fn update(
    Extension(context): Extension<AuthContext>,
    Params(username): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;

    let data = respond::body_object(&body)?;
    let role = data
        .get("role")
        .map(|value| respond::text_of_value(Some(value)));
    let password = data
        .get("password")
        .map(|value| respond::text_of_value(Some(value)));

    Settings::default().update_user(&username, role.as_deref(), password.as_deref())?;

    let mut event = serde_json::Map::new();
    event.insert("username".to_owned(), json!(username));
    event.insert("role".to_owned(), json!(role));
    event.insert(
        "password_reset".to_owned(),
        json!(password.map(|value| !value.is_empty()).unwrap_or(false)),
    );
    audit::event(&context.actor(None), "user.update", Some(&event));

    Ok(respond::ok(json!({ "saved": true })))
}

pub async fn destroy(
    Extension(context): Extension<AuthContext>,
    Params(username): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;

    if context
        .user
        .as_deref()
        .map(|me| me.eq_ignore_ascii_case(&username))
        .unwrap_or(false)
    {
        return Err(BridgeError::validation(
            "Tidak bisa menghapus akun yang sedang dipakai login.",
        ));
    }

    Settings::default().delete_user(&username)?;

    let mut event = serde_json::Map::new();
    event.insert("username".to_owned(), json!(username));
    audit::event(&context.actor(None), "user.delete", Some(&event));

    Ok(respond::ok(json!({ "deleted": username })))
}
