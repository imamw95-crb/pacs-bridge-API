use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const SATUSEHAT_API_HOST: &str = "api-satusehat.kemkes.go.id";
const DEFAULT_MIN_INTERVAL_MS: u64 = 1000;
const DEFAULT_429_RETRIES: u32 = 3;
const DEFAULT_429_BACKOFF_SECS: u64 = 60;

/// Respons HTTP mentah (tanpa dependency TLS tambahan).
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Request ke API SATUSEHAT: throttle global per proses + retry otomatis saat HTTP 429.
pub async fn request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout_secs: u64,
) -> Result<HttpResponse, String> {
    let satusehat = is_satusehat_url(url);
    let min_interval = if satusehat {
        env_duration_ms("PACS_SATUSEHAT_MIN_INTERVAL_MS", DEFAULT_MIN_INTERVAL_MS)
    } else {
        Duration::ZERO
    };
    let max_retries = if satusehat {
        env_u32("PACS_SATUSEHAT_429_RETRIES", DEFAULT_429_RETRIES)
    } else {
        0
    };
    let backoff = env_duration_secs(
        "PACS_SATUSEHAT_429_BACKOFF_SECS",
        DEFAULT_429_BACKOFF_SECS,
    );
    let mut attempt = 0u32;
    loop {
        if !min_interval.is_zero() {
            let wait = reserve_slot(min_interval);
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
        let response = request_once(method, url, headers, body, timeout_secs).await?;
        if response.status == 429 && attempt < max_retries {
            attempt += 1;
            tokio::time::sleep(backoff).await;
            continue;
        }
        return Ok(response);
    }
}

fn is_satusehat_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with(&format!("https://{SATUSEHAT_API_HOST}"))
        || lower.starts_with(&format!("http://{SATUSEHAT_API_HOST}"))
        || lower.contains(&format!("//{SATUSEHAT_API_HOST}/"))
        || lower.ends_with(&format!("//{SATUSEHAT_API_HOST}"))
}

fn env_u32(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(default)
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(default)
}

fn env_duration_ms(name: &str, default_ms: u64) -> Duration {
    Duration::from_millis(env_u64(name, default_ms))
}

fn env_duration_secs(name: &str, default_secs: u64) -> Duration {
    Duration::from_secs(env_u64(name, default_secs))
}

/// Pesan slot berikutnya agar request paralel dalam satu proses tetap berjarak `interval`.
fn reserve_slot(interval: Duration) -> Duration {
    static NEXT_SLOT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    let mutex = NEXT_SLOT.get_or_init(|| Mutex::new(None));
    let mut guard = mutex.lock().unwrap_or_else(|error| error.into_inner());
    let now = Instant::now();
    let slot = match *guard {
        Some(next) if next > now => next,
        _ => now,
    };
    *guard = Some(slot + interval);
    slot.saturating_duration_since(now)
}

/// Request ke API SATUSEHAT memakai `curl` sistem.
///
/// Endpoint SATUSEHAT memutus handshake rustls (`peer closed connection without sending
/// TLS close_notify`), sedangkan OpenSSL/Schannel berhasil. Konfigurasi curl dikirim lewat
/// stdin (`--config -`) sehingga token/secret tidak muncul di argumen proses.
async fn request_once(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout_secs: u64,
) -> Result<HttpResponse, String> {
    let timeout_secs = timeout_secs.max(1);
    let mut config = String::new();
    config.push_str("silent\nshow-error\n");
    config.push_str(&format!("url = \"{}\"\n", escape_config(url)));
    config.push_str(&format!("request = \"{}\"\n", escape_config(method)));
    for (name, value) in headers {
        config.push_str(&format!(
            "header = \"{}: {}\"\n",
            escape_config(name),
            escape_config(value)
        ));
    }
    if let Some(body) = body {
        config.push_str(&format!("data-binary = \"{}\"\n", escape_config(body)));
    }
    config.push_str(&format!("max-time = {timeout_secs}\n"));
    config.push_str("write-out = \"\\n%{http_code}\"\n");

    let mut child = Command::new("curl")
        .arg("--config")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("gagal menjalankan curl: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(config.as_bytes())
            .await
            .map_err(|error| format!("gagal menulis konfigurasi curl: {error}"))?;
    }
    let output = tokio::time::timeout(
        Duration::from_secs(timeout_secs + 10),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| "Request ke SATUSEHAT timeout.".to_owned())?
    .map_err(|error| format!("curl gagal: {error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("curl gagal dengan kode {:?}", output.status.code())
        } else {
            stderr
        });
    }

    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    let (body, status_text) = raw.rsplit_once('\n').unwrap_or(("", raw.as_str()));
    let status = status_text.trim().parse::<u16>().map_err(|_| {
        "Respons SATUSEHAT tidak valid (status HTTP curl tidak terbaca).".to_owned()
    })?;
    Ok(HttpResponse {
        status,
        body: body.to_owned(),
    })
}

fn escape_config(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "")
        .replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::is_satusehat_url;

    #[test]
    fn only_satusehat_api_host_is_throttled() {
        assert!(is_satusehat_url(
            "https://api-satusehat.kemkes.go.id/fhir-r4/v1/Composition"
        ));
        assert!(is_satusehat_url(
            "https://api-satusehat.kemkes.go.id/oauth2/v1/accesstoken"
        ));
        assert!(!is_satusehat_url(
            "http://10.4.0.22/simrs/index.php/satusehat/serverside_provinsi"
        ));
        assert!(!is_satusehat_url(
            "https://api-satusehat.example.com/fhir-r4/v1/Patient"
        ));
    }
}
