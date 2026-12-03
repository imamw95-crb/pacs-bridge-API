use laravel::http::{IntoResponse, Response};
use serde_json::json;

use crate::pacs::Bridge;

pub async fn show() -> Response {
    let bridge = Bridge::from_setting_file();

    match bridge.health().await {
        Ok(mut health) => {
            if let Some(object) = health.as_object_mut() {
                object.insert("bridge_version".to_owned(), json!(crate::pacs::VERSION));
                object.insert(
                    "server_time".to_owned(),
                    json!(crate::pacs::audit::now_rfc3339()),
                );
            }

            crate::pacs::respond::ok(health)
        }
        Err(error) => error.into_response(),
    }
}
