use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::radiologi::RadiologiService;
use crate::pacs::satusehat::SatusehatConfig;

/// Buat `ServiceRequest` radiologi di SATUSEHAT dari transaksi radiologi SIMRS untuk study
/// Orthanc yang belum punya ServiceRequest (agar DICOM Router/ImagingStudy bisa jalan).
#[command("pacs:sync-radiologi")]
pub async fn sync_radiologi(
    /// Rentang hari ke belakang (default 7).
    #[arg(long)]
    days: Option<u32>,
    /// Hanya tampilkan rencana.
    #[arg(long)]
    dry_run: bool,
    /// Batas study per eksekusi (0 = tanpa batas).
    #[arg(long, default_value_t = 0)]
    limit: usize,
    /// Jalankan walau saklar satusehat_enabled nonaktif.
    #[arg(long)]
    force: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    let config = SatusehatConfig::load();
    if !config.configured() {
        if !quiet {
            console.error("SIMRS SatuSehat belum dikonfigurasi.");
        }
        return Ok(2);
    }
    if !config.enabled && !force && !dry_run {
        if !quiet {
            console.line("lewati: pengiriman SatuSehat nonaktif (satusehat_enabled=false)");
        }
        return Ok(0);
    }
    let days = days.unwrap_or(7).max(1);
    let result = match RadiologiService::new()
        .auto_sync(days, limit, dry_run, "console")
        .await
    {
        Ok(value) => value,
        Err(error) => {
            if !quiet {
                console.error(format!("sync-radiologi gagal: {}", error.message));
            }
            return Ok(1);
        }
    };
    let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
    let synced = num("synced");
    let failed = num("failed");
    if !quiet || synced > 0 || failed > 0 {
        let (year, month, day, hour, minute, second) = audit::local_parts();
        crate::console::summary_line(console, format!(
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] radiologi: total={} terkirim={synced} gagal={failed}{}",
            num("total"),
            if dry_run { " (dry-run)" } else { "" }
        ));
        if !quiet {
            if let Some(items) = result.get("results").and_then(Value::as_array) {
                for row in items {
                    console.line(format!(
                        "  {}: acc={} rm={} tindakan={} loinc={} {}",
                        row.get("action").and_then(Value::as_str).unwrap_or(""),
                        row.get("accession_number").and_then(Value::as_str).unwrap_or(""),
                        row.get("rm").and_then(Value::as_str).unwrap_or(""),
                        row.get("tindakan").and_then(Value::as_str).unwrap_or(""),
                        row.get("loinc_code").and_then(Value::as_str).unwrap_or(""),
                        row.get("message").and_then(Value::as_str).unwrap_or(""),
                    ));
                }
            }
        }
    }
    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    event.insert("total".to_owned(), json!(num("total")));
    event.insert("synced".to_owned(), json!(synced));
    event.insert("failed".to_owned(), json!(failed));
    audit::event(
        &Actor {
            via: "console".to_owned(),
            ..Actor::default()
        },
        "radiologi.auto_sync",
        Some(&event),
    );
    Ok(u8::from(failed > 0))
}
