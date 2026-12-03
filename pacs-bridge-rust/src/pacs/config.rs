use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::pacs::paths;

/// Konfigurasi efektif bridge: `setting.txt` → `data/settings.json` → environment (`PACS_*`).
#[derive(Debug, Clone)]
pub struct PacsConfig {
    pub server_ip: String,
    pub dicom_port: u16,
    pub http_port: u16,
    pub called_aet: String,
    pub calling_aet: String,
    pub modality: String,
    pub client_ip: String,
    pub timeout: u64,
    pub user: Option<String>,
    pub password: Option<String>,
    pub api_key: Option<String>,
    pub ollama_enabled: bool,
    pub ollama_url: String,
    pub ollama_model: String,
    pub ollama_timeout: u64,
}

impl Default for PacsConfig {
    fn default() -> Self {
        Self {
            server_ip: "10.4.0.10".to_owned(),
            dicom_port: 4242,
            http_port: 8042,
            called_aet: "ORTHANC".to_owned(),
            calling_aet: "LEAD_CLIENT".to_owned(),
            modality: "DX".to_owned(),
            client_ip: String::new(),
            timeout: 30,
            user: None,
            password: None,
            api_key: None,
            ollama_enabled: false,
            ollama_url: default_ollama_url(),
            ollama_model: "qwen3.5:9b".to_owned(),
            ollama_timeout: 180,
        }
    }
}

impl PacsConfig {
    pub fn load() -> Self {
        let mut config = Self::default();

        let parsed = parse_setting_file(&paths::setting_file());
        if let Some(value) = parsed.get("SERVER IP") {
            config.server_ip = value.clone();
        }
        if let Some(value) = parsed.get("SERVER PORT").and_then(|v| v.parse().ok()) {
            config.dicom_port = value;
        }
        if let Some(value) = parsed.get("CALLED AE TITLE") {
            config.called_aet = value.clone();
        }
        if let Some(value) = parsed.get("CALLING AE TITLE") {
            config.calling_aet = value.clone();
        }
        if let Some(value) = parsed.get("MODALITY") {
            config.modality = value.clone();
        }
        if let Some(value) = parsed.get("CLIENT IP") {
            config.client_ip = value.clone();
        }

        if let Some(stored) = read_json_object(&paths::settings_file()) {
            config.apply_stored(&stored);
        }

        config.apply_env();

        config
    }

    fn apply_stored(&mut self, stored: &Map<String, Value>) {
        let text = |key: &str| -> Option<String> {
            match stored.get(key) {
                Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
                Some(Value::Number(number)) => Some(number.to_string()),
                _ => None,
            }
        };

        if let Some(value) = text("server_ip") {
            self.server_ip = value;
        }
        if let Some(value) = text("http_port").and_then(|v| v.parse().ok()) {
            self.http_port = value;
        }
        if let Some(value) = text("dicom_port").and_then(|v| v.parse().ok()) {
            self.dicom_port = value;
        }
        if let Some(value) = text("called_aet") {
            self.called_aet = value;
        }
        if let Some(value) = text("calling_aet") {
            self.calling_aet = value;
        }
        if let Some(value) = text("modality") {
            self.modality = value;
        }
        if let Some(value) = text("client_ip") {
            self.client_ip = value;
        }
        if let Some(value) = text("timeout").and_then(|v| v.parse().ok()) {
            self.timeout = value;
        }
        if let Some(value) = text("user") {
            self.user = Some(value);
        }
        if let Some(value) = text("password") {
            self.password = Some(value);
        }
        if let Some(value) = text("api_key") {
            self.api_key = Some(value);
        }
        if let Some(value) = stored.get("ollama_enabled") {
            self.ollama_enabled = is_truthy(value);
        }
        if let Some(value) = text("ollama_url") {
            self.ollama_url = value;
        }
        if let Some(value) = text("ollama_model") {
            self.ollama_model = value;
        }
        if let Some(value) = text("ollama_timeout").and_then(|v| v.parse().ok()) {
            self.ollama_timeout = value;
        }
    }

    fn apply_env(&mut self) {
        let env = |name: &str| -> Option<String> {
            match std::env::var(name) {
                Ok(value) if !value.is_empty() => Some(value),
                _ => None,
            }
        };

        if let Some(value) = env("PACS_SERVER_IP") {
            self.server_ip = value;
        }
        if let Some(value) = env("PACS_HTTP_PORT").and_then(|v| v.parse().ok()) {
            self.http_port = value;
        }
        if let Some(value) = env("PACS_DICOM_PORT").and_then(|v| v.parse().ok()) {
            self.dicom_port = value;
        }
        if let Some(value) = env("PACS_CALLED_AET") {
            self.called_aet = value;
        }
        if let Some(value) = env("PACS_CALLING_AET") {
            self.calling_aet = value;
        }
        if let Some(value) = env("PACS_MODALITY") {
            self.modality = value;
        }
        if let Some(value) = env("PACS_TIMEOUT").and_then(|v| v.parse().ok()) {
            self.timeout = value;
        }
        if let Some(value) = env("PACS_HTTP_USER") {
            self.user = Some(value);
        }
        if let Some(value) = env("PACS_HTTP_PASS") {
            self.password = Some(value);
        }
        if let Some(value) = env("PACS_BRIDGE_KEY") {
            self.api_key = Some(value);
        }
        if let Some(value) = env("PACS_OLLAMA_ENABLED") {
            self.ollama_enabled = is_truthy(&Value::String(value));
        }
        if let Some(value) = env("PACS_OLLAMA_URL") {
            self.ollama_url = value;
        }
        if let Some(value) = env("PACS_OLLAMA_MODEL") {
            self.ollama_model = value;
        }
        if let Some(value) = env("PACS_OLLAMA_TIMEOUT").and_then(|v| v.parse().ok()) {
            self.ollama_timeout = value;
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.server_ip, self.http_port)
    }

    pub fn effective_value(&self) -> Value {
        serde_json::json!({
            "base_url": self.base_url(),
            "server_ip": self.server_ip,
            "http_port": self.http_port,
            "dicom_port": self.dicom_port,
            "called_aet": self.called_aet,
            "calling_aet": self.calling_aet,
            "modality": self.modality,
            "ollama_enabled": self.ollama_enabled,
            "ollama_url": self.ollama_url,
            "ollama_model": self.ollama_model,
            "ollama_timeout": self.ollama_timeout,
        })
    }
}

pub fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Value::String(text) => matches!(
            text.trim().to_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        _ => false,
    }
}

pub fn read_json_object(path: &std::path::Path) -> Option<Map<String, Value>> {
    let raw = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Value>(&raw).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn parse_setting_file(path: &std::path::Path) -> HashMap<String, String> {
    let mut result = HashMap::new();
    let Ok(content) = std::fs::read_to_string(path) else {
        return result;
    };

    for line in content.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_uppercase();
        if !key.is_empty() {
            result.insert(key, value.trim().to_owned());
        }
    }

    result
}

/// URL Ollama bawaan dari `data/integrasiollama/ip ollama` (diisi manual saat menyiapkan server AI).
fn default_ollama_url() -> String {
    let Ok(content) = std::fs::read_to_string(paths::ollama_hint_file()) else {
        return String::new();
    };

    for token in content.split_whitespace() {
        let lowered = token.to_lowercase();
        if lowered.starts_with("http://") || lowered.starts_with("https://") {
            return token.trim_end_matches('/').to_owned();
        }
    }

    for token in content.split_whitespace() {
        let candidate = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
        let parts: Vec<&str> = candidate.split('.').collect();
        if parts.len() == 4 && parts.iter().all(|part| part.parse::<u8>().is_ok()) {
            return format!("http://{candidate}:11434");
        }
    }

    String::new()
}
