use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::immunization::ImmunizationService;
use crate::pacs::satusehat::SatusehatConfig;

/// Tarik laporan pengeluaran vaksin SIMRS lalu kirim/perbarui Immunization SATUSEHAT.
#[command("pacs:sync-immunization")]
pub async fn sync_immunization(
    /// Rentang hari ke belakang data pengeluaran vaksin SIMRS yang diperiksa (default 7).
    #[arg(long)]
    days: Option<u32>,
    /// Hanya tampilkan rencana, tidak menulis record atau mengirim ke SATUSEHAT.
    #[arg(long)]
    dry_run: bool,
    /// Batas jumlah record yang disinkronkan per eksekusi (0 = tanpa batas).
    #[arg(long, default_value_t = 0)]
    limit: usize,
    /// Jalankan walau saklar `satusehat_enabled` nonaktif.
    #[arg(long)]
    force: bool,
    /// Retry record error yang gagal karena Encounter belum tersedia.
    #[arg(long)]
    retry_errors: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    if retry_errors {
        let result = match ImmunizationService::new()
            .retry_encounter_errors(limit, "console")
            .await
        {
            Ok(value) => value,
            Err(error) => {
                console.error(format!("retry-errors immunization gagal: {}", error.message));
                return Ok(1);
            }
        };
        let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
        if !quiet {
            console.line(format!(
                "retry Immunization encounter: total={} synced={} failed={}",
                num("total"),
                num("synced"),
                num("failed")
            ));
        }
        return Ok(u8::from(num("failed") > 0));
    }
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

    let days = days.unwrap_or(7).max(1);
    let result = match ImmunizationService::new().auto_sync(days, dry_run, limit).await {
        Ok(result) => result,
        Err(error) => {
            if !quiet {
                console.error(format!("sync-immunization gagal: {}", error.message));
            }
            return Ok(1);
        }
    };

    let num = |key: &str| -> u64 {
        result.get(key).and_then(|value| value.as_u64()).unwrap_or(0)
    };
    let synced = num("synced");
    let failed = num("failed");
    let fetched = result
        .get("fetch")
        .and_then(|fetch| fetch.get("fetched"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let inserted = result
        .get("fetch")
        .and_then(|fetch| fetch.get("inserted"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    if !quiet || synced > 0 || failed > 0 {
        let (year, month, day, hour, minute, second) = audit::local_parts();
        crate::console::summary_line(console, format!(
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] immunization: fetched={fetched} baru={inserted} terkirim={synced} gagal={failed}{}",
            if dry_run { " (dry-run)" } else { "" }
        ));
        if !quiet {
            if let Some(items) = result.get("results").and_then(|value| value.as_array()) {
                for row in items {
                    let action = row.get("action").and_then(|value| value.as_str()).unwrap_or("");
                    if !matches!(action, "dry-run-sync" | "synced" | "failed") {
                        continue;
                    }
                    console.line(format!(
                        "  {action}: rm={} regno={} pasien={} {} {}",
                        text_of(row, "rm"),
                        text_of(row, "regno"),
                        text_of(row, "pasien"),
                        text_of(row, "obat"),
                        text_of(row, "message"),
                    ));
                }
            }
        }
    }

    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    event.insert("fetched".to_owned(), json!(fetched));
    event.insert("inserted".to_owned(), json!(inserted));
    event.insert("synced".to_owned(), json!(synced));
    event.insert("failed".to_owned(), json!(failed));
    audit::event(
        &Actor {
            via: "console".to_owned(),
            ..Actor::default()
        },
        "immunization.auto_sync",
        Some(&event),
    );

    Ok(u8::from(failed > 0))
}

fn text_of(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_owned()
}
