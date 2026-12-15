use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Respons HTTP mentah (tanpa dependency TLS tambahan).
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Request ke API SATUSEHAT memakai `curl` sistem.
///
/// Endpoint SATUSEHAT memutus handshake rustls (`peer closed connection without sending
/// TLS close_notify`), sedangkan OpenSSL/Schannel berhasil. Konfigurasi curl dikirim lewat
/// stdin (`--config -`) sehingga token/secret tidak muncul di argumen proses.
pub async fn request(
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
