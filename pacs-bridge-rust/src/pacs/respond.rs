use std::collections::HashMap;

use laravel::axum::body::Bytes;
use laravel::http::{IntoResponse, Json, Response, StatusCode, header};
use serde_json::{Map, Value};

use crate::pacs::error::BridgeError;

/// Respons JSON biasa; `status` mengikuti kode HTTP PHP.
pub fn json(value: Value, status: u16) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);

    (status, Json(value)).into_response()
}

pub fn ok(value: Value) -> Response {
    json(value, 200)
}

/// Respons biner (gambar / DICOM) dengan `Content-Disposition: inline`.
pub fn binary(content: Vec<u8>, mime: &str, filename: &str) -> Response {
    let headers = [
        (header::CONTENT_TYPE, mime.to_owned()),
        (header::CONTENT_LENGTH, content.len().to_string()),
        (
            header::CONTENT_DISPOSITION,
            format!("inline; filename=\"{filename}\""),
        ),
    ];

    (headers, content).into_response()
}

/// Body JSON sebagai object; body kosong dianggap `{}` seperti versi PHP.
pub fn body_object(body: &Bytes) -> Result<Map<String, Value>, BridgeError> {
    let raw = String::from_utf8_lossy(body);
    let raw = raw.trim_start_matches('\u{feff}');
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }

    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(BridgeError::validation(
            "Body request harus berupa JSON object.",
        )),
        Err(_) => Err(BridgeError::validation(
            "Body request harus berupa JSON object.",
        )),
    }
}

/// Query string sebagai peta string (nilai kosong tetap disimpan, seperti `$_GET`).
pub fn query_map(request: &laravel::http::Request) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(query) = request.uri().query() else {
        return out;
    };

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = match pair.split_once('=') {
            Some((key, value)) => (key, value),
            None => (pair, ""),
        };
        out.insert(percent_decode(key), percent_decode(value));
    }

    out
}

pub fn query_value(query: &HashMap<String, String>, key: &str) -> String {
    query
        .get(key)
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Nilai query dianggap true bila 1/true/yes/on.
pub fn is_truthy(value: Option<&String>) -> bool {
    match value {
        Some(value) => matches!(
            value.trim().to_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        None => false,
    }
}

pub fn text_of(object: &Map<String, Value>, key: &str) -> String {
    match object.get(key) {
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

pub fn has_key(object: &Map<String, Value>, key: &str) -> bool {
    object.contains_key(key)
}

pub fn text_of_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}
