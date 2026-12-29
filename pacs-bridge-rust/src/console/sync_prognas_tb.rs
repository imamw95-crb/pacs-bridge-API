use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::prognas::PrognasService;
use crate::pacs::satusehat::SatusehatConfig;

/// Tarik Register Pasien TB (SITB) dari SIMRS lalu kirim/perbarui EpisodeOfCare SATUSEHAT.
#[command("pacs:sync-prognas-tb")]
pub async fn sync_prognas_tb(
    /// Rentang hari ke belakang data Register TB SIMRS yang diperiksa (default 7).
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
    /// Tautkan `Encounter.episodeOfCare` untuk record yang sudah punya EpisodeOfCare.
    #[arg(long)]
    link_encounters: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    if link_encounters {
        let result = match PrognasService::new()
            .link_synced_encounters(limit, "console")
            .await
        {
            Ok(value) => value,
            Err(error) => {
                console.error(format!("link-encounters prognas gagal: {}", error.message));
                return Ok(1);
            }
        };
        let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
        if !quiet || num("linked") > 0 || num("failed") > 0 {
            let (year, month, day, hour, minute, second) = audit::local_parts();
            crate::console::summary_line(console, format!(
                "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] tautkan Encounter.episodeOfCare: total={} linked={} dilewati={} gagal={}",
                num("total"),
                num("linked"),
                num("skipped"),
                num("failed")
            ));
        }
        return Ok(u8::from(num("failed") > 0));
    }
    if retry_errors {
        let result = match PrognasService::new()
            .retry_encounter_errors(limit, "console")
            .await
        {
            Ok(value) => value,
            Err(error) => {
                console.error(format!("retry-errors prognas gagal: {}", error.message));
                return Ok(1);
            }
        };
        let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
        if !quiet {
            console.line(format!(
                "retry Prognas encounter: total={} synced={} failed={}",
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
    let result = match PrognasService::new().auto_sync(days, dry_run, limit).await {
        Ok(result) => result,
        Err(error) => {
            if !quiet {
                console.error(format!("sync-prognas-tb gagal: {}", error.message));
            }
            return Ok(1);
        }
    };

    let num = |key: &str| -> u64 {
        result.get(key).and_then(|value| value.as_u64()).unwrap_or(0)
    };
    let rows = num("rows");
    let imported = num("imported");
    let would_import = num("would_import");
    let existing = num("existing_synced");
    let synced = num("synced");
    let failed = num("failed");

    if !quiet || imported > 0 || synced > 0 || failed > 0 {
        let (year, month, day, hour, minute, second) = audit::local_parts();
        crate::console::summary_line(console, format!(
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] prognas-tb: rows={rows} baru={imported} rencana_baru={would_import} sudah_terkirim={existing} terkirim={synced} gagal={failed}{}",
            if dry_run { " (dry-run)" } else { "" }
        ));
        if !quiet {
            if let Some(items) = result.get("results").and_then(|value| value.as_array()) {
                for row in items {
                    let action = row.get("action").and_then(|value| value.as_str()).unwrap_or("");
                    if !matches!(action, "dry-run-import" | "dry-run-sync") {
                        continue;
                    }
                    console.line(format!(
                        "  {action}: rm={} sitb={} nama={}",
                        text_of(row, "rm"),
                        text_of(row, "no_sitb"),
                        text_of(row, "nama"),
                    ));
                }
            }
        }
    }

    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    event.insert("rows".to_owned(), json!(rows));
    event.insert("imported".to_owned(), json!(imported));
    event.insert("existing_synced".to_owned(), json!(existing));
    event.insert("synced".to_owned(), json!(synced));
    event.insert("failed".to_owned(), json!(failed));
    audit::event(
        &Actor {
            via: "console".to_owned(),
            ..Actor::default()
        },
        "prognas_tb.auto_sync",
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
