use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::eresume::ResumeService;
use crate::pacs::satusehat::SatusehatConfig;

/// Tarik E-Resume Rawat Inap dari SIMRS lalu kirim/perbarui Composition SATUSEHAT.
#[command("pacs:sync-e-resume")]
pub async fn sync_eresume(
    /// Rentang hari ke belakang data E-Resume SIMRS yang diperiksa (default 7).
    #[arg(long)]
    days: Option<u32>,
    /// Tanggal awal filter record (yyyy-mm-dd / dd/mm/yyyy), berdasarkan tanggal keluar.
    #[arg(long)]
    from: Option<String>,
    /// Tanggal akhir filter record (yyyy-mm-dd / dd/mm/yyyy), berdasarkan tanggal keluar.
    #[arg(long)]
    to: Option<String>,
    /// Buat Encounter SATUSEHAT dari data pasien/registrasi SIMRS bila belum ada.
    #[arg(long)]
    create_encounter: bool,
    /// Hanya tampilkan rencana, tidak menulis record atau mengirim ke SATUSEHAT.
    #[arg(long)]
    dry_run: bool,
    /// Batas jumlah record yang disinkronkan per eksekusi (0 = tanpa batas).
    #[arg(long, default_value_t = 0)]
    limit: usize,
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

    let range_mode = from.is_some() || to.is_some();
    let days = days.unwrap_or(7).max(1);
    let service = ResumeService::new();
    let result = match if range_mode {
        service
            .send_range(
                from.as_deref().unwrap_or(""),
                to.as_deref().unwrap_or(""),
                limit,
                dry_run,
                create_encounter,
                "console",
            )
            .await
    } else {
        service.auto_sync(days, dry_run, limit).await
    } {
        Ok(result) => result,
        Err(error) => {
            if !quiet {
                console.error(format!("sync-e-resume gagal: {}", error.message));
            }
            return Ok(1);
        }
    };

    if range_mode {
        let num = |key: &str| -> u64 {
            result.get(key).and_then(|value| value.as_u64()).unwrap_or(0)
        };
        let total = num("total");
        let encounter_created = num("encounter_created");
        let encounter_failed = num("encounter_failed");
        let synced = num("synced");
        let failed = num("failed");
        if !quiet || total > 0 || failed > 0 {
            let (year, month, day, hour, minute, second) = audit::local_parts();
            crate::console::summary_line(console, format!(
                "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] e-resume range {} s/d {}: total={} encounter_baru={} encounter_gagal={} terkirim={} gagal={}{}",
                text_of(&result, "from"),
                text_of(&result, "to"),
                total,
                encounter_created,
                encounter_failed,
                synced,
                failed,
                if dry_run { " (dry-run)" } else { "" }
            ));
            if !quiet
                && let Some(items) = result.get("results").and_then(Value::as_array)
            {
                for row in items {
                    console.line(format!(
                        "  {}: id={} regno={} rm={} nama={} {}",
                        row.get("action").and_then(Value::as_str).unwrap_or(""),
                        row.get("id").and_then(Value::as_u64).unwrap_or(0),
                        text_of(row, "regno"),
                        text_of(row, "rm"),
                        text_of(row, "nama"),
                        text_of(row, "message"),
                    ));
                }
            }
        }
        let mut event = Map::new();
        event.insert("dry_run".to_owned(), json!(dry_run));
        event.insert("create_encounter".to_owned(), json!(create_encounter));
        event.insert("from".to_owned(), result.get("from").cloned().unwrap_or(Value::Null));
        event.insert("to".to_owned(), result.get("to").cloned().unwrap_or(Value::Null));
        for key in ["total", "encounter_created", "encounter_failed", "synced", "failed"] {
            if let Some(value) = result.get(key) {
                event.insert(key.to_owned(), value.clone());
            }
        }
        audit::event(
            &Actor {
                via: "console".to_owned(),
                ..Actor::default()
            },
            "e_resume.send_range",
            Some(&event),
        );
        return Ok(u8::from(failed > 0));
    }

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
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] e-resume: fetched={fetched} baru={inserted} terkirim={synced} gagal={failed}{}",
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
                        "  {action}: rm={} regno={} nama={} {}",
                        text_of(row, "rm"),
                        text_of(row, "regno"),
                        text_of(row, "nama"),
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
        "e_resume.auto_sync",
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

