use laravel::console::{Console, command};
use serde_json::{Map, json};

use crate::pacs::Bridge;
use crate::pacs::audit::{self, Actor};
use crate::pacs::satusehat::{SatusehatConfig, SendOptions};

/// Kirim study Orthanc ke DICOM Router Kemenkes untuk encounter SIMRS yang sudah terkirim
/// ke SatuSehat. Pencocokan: No. RM (PatientID) + tanggal registrasi = StudyDate.
#[command("pacs:send-satusehat")]
pub async fn send_satusehat(
    /// Rentang hari ke belakang (default dari Pengaturan, 7 hari).
    #[arg(long)]
    days: Option<u32>,
    /// Hanya tampilkan kandidat, tidak mengirim.
    #[arg(long)]
    dry_run: bool,
    /// Batas jumlah study yang dikirim per eksekusi (0 = tanpa batas).
    #[arg(long, default_value_t = 0)]
    limit: usize,
    /// Batas tunggu job C-STORE per study (detik).
    #[arg(long, default_value_t = 120)]
    timeout: u64,
    /// Jalankan walau saklar `satusehat_enabled` nonaktif.
    #[arg(long)]
    force: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    let config = SatusehatConfig::load();

    if !config.configured() {
        if !quiet {
            console.error(
                "SIMRS SatuSehat belum dikonfigurasi (Pengaturan → SatuSehat: URL, username, password).",
            );
        }
        return Ok(2);
    }
    if !config.enabled && !force && !dry_run {
        if !quiet {
            console.line("lewati: pengiriman SatuSehat nonaktif (satusehat_enabled=false)");
        }
        return Ok(0);
    }

    let bridge = Bridge::from_setting_file();
    let service = bridge.satusehat();
    let result = match service
        .send(SendOptions {
            days,
            dry_run,
            limit,
            timeout: timeout.clamp(10, 600),
            study_ids: Vec::new(),
        })
        .await
    {
        Ok(result) => result,
        Err(error) => {
            console.error(format!("send-satusehat gagal: {}", error.message));
            return Ok(1);
        }
    };

    let summary = result.get("summary").cloned().unwrap_or(json!({}));
    let sent = summary.get("sent").and_then(|value| value.as_u64()).unwrap_or(0);
    let failed = summary.get("failed").and_then(|value| value.as_u64()).unwrap_or(0);
    let skipped = summary.get("skipped").and_then(|value| value.as_u64()).unwrap_or(0);
    let matched = summary.get("matched").and_then(|value| value.as_u64()).unwrap_or(0);
    let ready = summary.get("ready").and_then(|value| value.as_u64()).unwrap_or(0);

    if !quiet || sent > 0 || failed > 0 {
        let (year, month, day, hour, minute, second) = audit::local_parts();
        crate::console::summary_line(console, format!(
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] satusehat: matched={matched} siap={ready} terkirim={sent} dilewati={skipped} gagal={failed}{}",
            if dry_run { " (dry-run)" } else { "" }
        ));

        if let Some(results) = result.get("results").and_then(|value| value.as_array()) {
            for row in results {
                let action = row.get("action").and_then(|value| value.as_str()).unwrap_or("");
                if matches!(action, "sent" | "failed" | "dry-run") {
                    console.line(format!(
                        "  {action}: acc={} rm={} study={} enc={} {}",
                        text_of(row, "accession_number"),
                        text_of(row, "rm"),
                        text_of(row, "study_id"),
                        text_of(row, "encounter_id"),
                        text_of(row, "message"),
                    ));
                }
            }
        }
    }

    let mut event = Map::new();
    event.insert(
        "dcmrouter".to_owned(),
        result.get("dcmrouter").cloned().unwrap_or(json!("")),
    );
    event.insert("dry_run".to_owned(), json!(dry_run));
    event.insert("sent".to_owned(), json!(sent));
    event.insert("failed".to_owned(), json!(failed));
    event.insert("skipped".to_owned(), json!(skipped));
    event.insert("matched".to_owned(), json!(matched));
    audit::event(
        &Actor {
            via: "console".to_owned(),
            ..Actor::default()
        },
        "satusehat.send",
        Some(&event),
    );

    Ok(u8::from(failed > 0))
}

fn text_of(row: &serde_json::Value, key: &str) -> String {
    row.get(key)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_owned()
}
