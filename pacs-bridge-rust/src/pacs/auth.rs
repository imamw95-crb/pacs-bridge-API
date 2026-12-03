use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, Mac};
use laravel::http::Request;
use sha2::Sha256;

use crate::pacs::audit::Actor;
use crate::pacs::config::PacsConfig;
use crate::pacs::settings::{ROLE_ADMIN, Settings};

type HmacSha256 = Hmac<Sha256>;

/// Nama cookie sesi (default mengikuti versi PHP: sesi cookie, bukan sesi server).
pub fn cookie_name() -> String {
    std::env::var("SESSION_COOKIE")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "pacs_bridge_session".to_owned())
}

/// Hasil resolusi otorisasi satu request (sesi login atau `X-API-Key`).
#[derive(Debug, Clone, Default)]
pub struct AuthContext {
    pub session_valid: bool,
    pub api_key_valid: bool,
    pub user: Option<String>,
    pub role: Option<String>,
    pub is_admin: bool,
}

impl AuthContext {
    pub fn authenticated(&self) -> bool {
        self.session_valid || self.api_key_valid
    }

    /// Peran `perawat` hanya boleh membaca hasil USG.
    pub fn is_perawat(&self) -> bool {
        self.session_valid && self.role.as_deref() == Some(crate::pacs::settings::ROLE_PERAWAT)
    }

    pub fn via(&self) -> &'static str {
        if self.session_valid {
            "session"
        } else if self.api_key_valid {
            "api-key"
        } else {
            "none"
        }
    }

    pub fn actor(&self, ip: Option<String>) -> Actor {
        Actor {
            via: self.via().to_owned(),
            user: if self.session_valid {
                self.user.clone()
            } else {
                None
            },
            role: if self.session_valid {
                self.role.clone()
            } else if self.api_key_valid {
                Some("api-key".to_owned())
            } else {
                None
            },
            ip,
        }
    }
}

/// Hitung otorisasi request: sesi login (cookie bertanda tangan) atau API key.
pub fn context(request: &Request) -> AuthContext {
    let config = PacsConfig::load();
    let settings = Settings::default();

    let session_user = request
        .cookie(&cookie_name())
        .and_then(|value| verify_session(&value));

    let mut context = AuthContext::default();
    if let Some(user) = session_user {
        context.session_valid = true;
        context.role = Some(settings.role_of(&user));
        context.is_admin = context.role.as_deref() == Some(ROLE_ADMIN);
        context.user = Some(user);
    }

    context.api_key_valid = match (config.api_key.as_deref(), request.header("x-api-key")) {
        (Some(expected), Some(actual)) if !expected.is_empty() => {
            constant_time_eq(expected.as_bytes(), actual.as_bytes())
        }
        _ => false,
    };

    context
}

/// Sesi/API key wajib; mengembalikan galat 401 berformat JSON bila belum login.
pub fn require(context: &AuthContext) -> Result<(), crate::pacs::error::BridgeError> {
    if !context.authenticated() {
        return Err(crate::pacs::error::BridgeError::unauthorized(
            "Silakan login di dashboard atau kirim header X-API-Key.",
        ));
    }

    Ok(())
}

/// Hanya sesi login dengan peran manager.
pub fn require_admin(context: &AuthContext) -> Result<(), crate::pacs::error::BridgeError> {
    if !context.session_valid || !context.is_admin {
        return Err(crate::pacs::error::BridgeError::forbidden(
            "Aksi ini hanya untuk sesi login manager.",
        ));
    }

    Ok(())
}

/// Staf (manager/operator) atau API key untuk SIMRS. Perawat ditolak.
pub fn require_staff(context: &AuthContext) -> Result<(), crate::pacs::error::BridgeError> {
    require(context)?;
    if context.is_perawat() {
        return Err(crate::pacs::error::BridgeError::forbidden(
            "Peran perawat hanya dapat mengakses hasil USG.",
        ));
    }

    Ok(())
}

/// Verifikasi kredensial lalu buat nilai cookie sesi baru.
pub fn login(
    username: &str,
    password: &str,
) -> Result<(String, String, String), crate::pacs::error::BridgeError> {
    let settings = Settings::default();
    if !settings.verify_credentials(username, password) {
        return Err(crate::pacs::error::BridgeError::new(
            401,
            "INVALID_CREDENTIALS",
            "Username atau password salah.",
        ));
    }

    let user = settings
        .find_user(username)
        .map(|record| record.username)
        .unwrap_or_else(|| username.to_owned());
    let role = settings.role_of(&user);

    Ok((sign_session(&user)?, user, role))
}

fn sign_session(user: &str) -> Result<String, crate::pacs::error::BridgeError> {
    let key = app_key()?;
    let payload = serde_json::json!({
        "user": user,
        "iat": crate::pacs::audit::unix_seconds(),
    });
    let encoded = BASE64.encode(payload.to_string());

    let mut mac = HmacSha256::new_from_slice(&key)
        .map_err(|_| crate::pacs::error::BridgeError::internal("APP_KEY tidak valid"))?;
    mac.update(encoded.as_bytes());
    let signature = hex(&mac.finalize().into_bytes());

    Ok(format!("{encoded}.{signature}"))
}

/// Kembalikan username bila tanda tangan cookie sah.
pub fn verify_session(value: &str) -> Option<String> {
    let (encoded, signature) = value.rsplit_once('.')?;
    let key = app_key().ok()?;

    let mut mac = HmacSha256::new_from_slice(&key).ok()?;
    mac.update(encoded.as_bytes());
    let expected = hex(&mac.finalize().into_bytes());
    if !constant_time_eq(expected.as_bytes(), signature.as_bytes()) {
        return None;
    }

    let decoded = BASE64.decode(encoded).ok()?;
    let payload: serde_json::Value = serde_json::from_slice(&decoded).ok()?;

    payload
        .get("user")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

fn app_key() -> Result<Vec<u8>, crate::pacs::error::BridgeError> {
    let value = std::env::var("APP_KEY").unwrap_or_default();
    let value = value.trim();

    if value.is_empty() {
        return Err(crate::pacs::error::BridgeError::internal(
            "APP_KEY belum diatur (jalankan `cargo run -- key:generate`).",
        ));
    }

    let decoded = match value.strip_prefix("base64:") {
        Some(encoded) => BASE64.decode(encoded).unwrap_or_default(),
        None => value.as_bytes().to_vec(),
    };
    if decoded.is_empty() {
        return Err(crate::pacs::error::BridgeError::internal(
            "APP_KEY tidak valid.",
        ));
    }

    Ok(decoded)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }

    out
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }

    diff == 0
}
