use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::gizi::GiziService;
use crate::pacs::satusehat::SatusehatConfig;

/// Tarik order diet aktif SIMRS (Transaksi Gizi) lalu kirim NutritionOrder ke SATUSEHAT.
#[command("pacs:sync-gizi")]
pub async fn sync_gizi(
    /// Hanya tampilkan rencana.
    #[arg(long)]
    dry_run: bool,
    /// Batas record per eksekusi (0 = tanpa batas).
    #[arg(long, default_value_t = 0)]
    limit: usize,
    /// Jalankan walau saklar satusehat_enabled nonaktif.
    #[arg(long)]
    force: bool,
    /// Kirim ulang (POST/PUT) NutritionOrder untuk record aktif yang belum punya ID NutritionOrder.
    #[arg(long)]
    resync: bool,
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
    if resync {
        let result = match GiziService::new().resync_nutrition_orders(limit, "console").await {
            Ok(value) => value,
            Err(error) => {
                if !quiet {
                    console.error(format!("resync gizi gagal: {}", error.message));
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
                "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] resync gizi (NutritionOrder): total={} terkirim={synced} gagal={failed}",
                num("total")
            ));
            if !quiet {
                if let Some(items) = result.get("results").and_then(Value::as_array) {
                    for row in items {
                        console.line(format!(
                            "  {}: id={} rm={} nama={} diet={} {}",
                            row.get("action").and_then(Value::as_str).unwrap_or(""),
                            row.get("id").and_then(Value::as_u64).unwrap_or(0),
                            row.get("rm").and_then(Value::as_str).unwrap_or(""),
                            row.get("nama").and_then(Value::as_str).unwrap_or(""),
                            row.get("diet").and_then(Value::as_str).unwrap_or(""),
                            row.get("message").and_then(Value::as_str).unwrap_or(""),
                        ));
                    }
                }
            }
        }
        let mut event = Map::new();
        event.insert("resync".to_owned(), json!(true));
        event.insert("synced".to_owned(), json!(synced));
        event.insert("failed".to_owned(), json!(failed));
        audit::event(
            &Actor {
                via: "console".to_owned(),
                ..Actor::default()
            },
            "gizi.resync",
            Some(&event),
        );
        return Ok(u8::from(failed > 0));
    }
    let result = match GiziService::new().auto_sync(dry_run, limit).await {
        Ok(value) => value,
        Err(error) => {
            if !quiet {
                console.error(format!("sync-gizi gagal: {}", error.message));
            }
            return Ok(1);
        }
    };
    let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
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
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] gizi: fetched={fetched} baru={inserted} terkirim={synced} gagal={failed}{}",
            if dry_run { " (dry-run)" } else { "" }
        ));
        if !quiet {
            if let Some(items) = result.get("results").and_then(Value::as_array) {
                for row in items {
                    console.line(format!(
                        "  {}: id={} rm={} nama={} diet={} {}",
                        row.get("action").and_then(Value::as_str).unwrap_or(""),
                        row.get("id").and_then(Value::as_u64).unwrap_or(0),
                        row.get("rm").and_then(Value::as_str).unwrap_or(""),
                        row.get("nama").and_then(Value::as_str).unwrap_or(""),
                        row.get("diet").and_then(Value::as_str).unwrap_or(""),
                        row.get("message").and_then(Value::as_str).unwrap_or(""),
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
        "gizi.auto_sync",
        Some(&event),
    );
    Ok(u8::from(failed > 0))
}
