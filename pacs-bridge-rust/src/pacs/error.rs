use laravel::http::{IntoResponse, Json, Response, StatusCode};
use serde_json::{Map, Value};

/// Galat bridge dengan bentuk respons yang sama seperti `respondError()` versi PHP:
/// `{ "error": <label>, "code": <kode mesin>, "message": <kalimat untuk petugas> }`.
#[derive(Debug, Clone)]
pub struct BridgeError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub extra: Map<String, Value>,
}

impl BridgeError {
    pub fn new(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
            extra: Map::new(),
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(400, "VALIDATION_FAILED", message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(401, "UNAUTHORIZED", message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(403, "FORBIDDEN", message)
    }

    pub fn not_found(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(404, code, message)
    }

    pub fn conflict(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(409, code, message)
    }

    pub fn method_not_allowed(message: impl Into<String>) -> Self {
        Self::new(405, "METHOD_NOT_ALLOWED", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        let mut error = Self::new(500, "INTERNAL_ERROR", message);
        error
            .extra
            .insert("type".to_owned(), Value::String("BridgeError".to_owned()));

        error
    }

    pub fn with_extra(mut self, key: impl Into<String>, value: Value) -> Self {
        self.extra.insert(key.into(), value);

        self
    }

    fn label(&self) -> &'static str {
        match self.status {
            400 => "Validasi gagal",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Data tidak ditemukan",
            405 => "Method tidak didukung",
            409 => "Konflik accession",
            500 => "Internal error",
            502 if self.code.starts_with("SIMRS") => "SIMRS error",
            502 => "Orthanc error",
            503 => "Fitur tidak tersedia",
            _ => "Error",
        }
    }

    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("error".to_owned(), Value::String(self.label().to_owned()));
        map.insert("code".to_owned(), Value::String(self.code.clone()));
        map.insert("message".to_owned(), Value::String(self.message.clone()));
        for (key, value) in &self.extra {
            map.insert(key.clone(), value.clone());
        }

        Value::Object(map)
    }
}

impl IntoResponse for BridgeError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

        (status, Json(self.to_value())).into_response()
    }
}

impl From<OrthancError> for BridgeError {
    fn from(error: OrthancError) -> Self {
        let not_found = error.status == 404;
        let mut converted = BridgeError::new(
            if not_found { 404 } else { 502 },
            if not_found {
                "NOT_FOUND"
            } else {
                "ORTHANC_ERROR"
            },
            if not_found {
                "Data yang diminta belum ada di PACS (order/study/gambar).".to_owned()
            } else {
                error.message.clone()
            },
        );
        converted
            .extra
            .insert("orthanc_status".to_owned(), Value::from(error.status));
        converted
            .extra
            .insert("orthanc_body".to_owned(), Value::String(error.body));

        converted
    }
}

impl From<OllamaError> for BridgeError {
    fn from(error: OllamaError) -> Self {
        let status = error.status;
        let (http_status, code) = if status == 0 {
            (503, "OLLAMA_ERROR")
        } else if status == 404 {
            (400, "OLLAMA_MODEL_NOT_FOUND")
        } else if status >= 500 {
            (502, "OLLAMA_ERROR")
        } else {
            (400, "OLLAMA_ERROR")
        };
        let message = if status == 404 {
            "Model tidak tersedia di server Ollama. Pilih model lain di Pengaturan → Auto Expertise."
                .to_owned()
        } else {
            error.message.clone()
        };

        let mut converted = BridgeError::new(http_status, code, message);
        converted
            .extra
            .insert("ollama_status".to_owned(), Value::from(status));
        converted
            .extra
            .insert("ollama_body".to_owned(), Value::String(error.body));

        converted
    }
}

/// Galat REST Orthanc (`OrthancException` versi PHP).
#[derive(Debug, Clone)]
pub struct OrthancError {
    pub message: String,
    pub status: u16,
    pub body: String,
}

impl OrthancError {
    pub fn new(message: impl Into<String>, status: u16, body: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status,
            body: body.into(),
        }
    }

    pub fn connection(message: impl Into<String>) -> Self {
        Self::new(message, 0, "")
    }
}

impl std::fmt::Display for OrthancError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for OrthancError {}

/// Galat server Ollama (`OllamaException` versi PHP). Status 0 = tidak terjangkau.
#[derive(Debug, Clone)]
pub struct OllamaError {
    pub message: String,
    pub status: u16,
    pub body: String,
}

impl OllamaError {
    pub fn new(message: impl Into<String>, status: u16, body: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status,
            body: body.into(),
        }
    }

    pub fn connection(message: impl Into<String>) -> Self {
        Self::new(message, 0, "")
    }
}

impl std::fmt::Display for OllamaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for OllamaError {}

impl From<std::io::Error> for BridgeError {
    fn from(error: std::io::Error) -> Self {
        BridgeError::internal(error.to_string())
    }
}

impl From<serde_json::Error> for BridgeError {
    fn from(error: serde_json::Error) -> Self {
        BridgeError::validation(format!("Body request harus berupa JSON object: {error}"))
    }
}
