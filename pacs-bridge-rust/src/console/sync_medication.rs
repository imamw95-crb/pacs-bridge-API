use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::medication::MedicationService;
use crate::pacs::satusehat::SatusehatConfig;

/// Tarik obat E-Resume + riwayat obat RM Digital lalu kirim Medication/MedicationStatement SATUSEHAT.
#[command("pacs:sync-medication")]
pub async fn sync_medication(
    /// Rentang hari ke belakang data kunjungan yang diperiksa (default 7).
    #[arg(long)]
    days: Option<u32>,
    /// Hanya tampilkan rencana, tidak menulis record atau mengirim ke SATUSEHAT.
    #[arg(long)]
    dry_run: bool,
    /// Batas jumlah record yang di-fetch/disinkronkan per eksekusi (0 = 25).
    #[arg(long, default_value_t = 25)]
    limit: usize,
    /// Jalankan walau saklar `satusehat_enabled` nonaktif.
    #[arg(long)]
    force: bool,
    /// Retry MedicationStatement yang gagal karena duplicate.
    #[arg(long)]
    retry_duplicates: bool,
    /// Cocokkan nama obat yang belum punya KFA dengan master KFA lokal lalu selesai.
    #[arg(long)]
    match_kfa: bool,
    /// Kirim pending MedicationStatement RM Digital (dikelompokkan per E-Resume) lalu selesai.
    #[arg(long)]
    statements: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    if statements {
        let result = match MedicationService::new()
            .sync_pending_statements(limit, "console")
            .await
        {
            Ok(value) => value,
            Err(error) => {
                console.error(format!("statements gagal: {}", error.message));
                return Ok(1);
            }
        };
        let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
        console.line(format!(
            "MedicationStatement pending: total_antre={} diproses={} terkirim={} gagal={} menunggu_kfa={}",
            num("total"),
            result
                .get("results")
                .and_then(Value::as_array)
                .map(|items| items.len())
                .unwrap_or(0),
            num("synced"),
            num("failed"),
            num("waiting_kfa")
        ));
        if !quiet
            && let Some(items) = result.get("results").and_then(Value::as_array)
        {
            for row in items {
                console.line(format!(
                    "  id={} resume={} action={} {}",
                    row.get("id").and_then(Value::as_u64).unwrap_or(0),
                    row.get("resume_record_id").and_then(Value::as_u64).unwrap_or(0),
                    row.get("action").and_then(Value::as_str).unwrap_or(""),
                    row.get("message").and_then(Value::as_str).unwrap_or(""),
                ));
            }
        }
        return Ok(u8::from(num("failed") > 0));
    }
    if match_kfa {
        let result = match MedicationService::new().match_kfa_with_master(false) {
            Ok(value) => value,
            Err(error) => {
                console.error(format!("match-kfa gagal: {}", error.message));
                return Ok(1);
            }
        };
        let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
        console.line(format!(
            "match KFA: diperiksa={} cocok={} belum_cocok={} record_ber-KFA={} tanpa_KFA={}",
            num("checked_names"),
            num("matched_count"),
            num("unmatched_count"),
            num("mapped_records"),
            num("unmapped_records")
        ));
        if !quiet
            && let Some(items) = result.get("unmatched_names").and_then(Value::as_array)
        {
            for row in items {
                console.line(format!("  belum cocok: {}", row.as_str().unwrap_or("")));
            }
        }
        return Ok(0);
    }
    if retry_duplicates {
        let result = match MedicationService::new()
            .retry_duplicate_statements(limit, "console")
            .await
        {
            Ok(value) => value,
            Err(error) => {
                console.error(format!("retry-duplicates gagal: {}", error.message));
                return Ok(1);
            }
        };
        let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
        if !quiet {
            console.line(format!(
                "retry MedicationStatement duplicate: total={} synced={} failed={}",
                num("total"),
                num("synced"),
                num("failed")
            ));
            if let Some(items) = result.get("results").and_then(Value::as_array) {
                for row in items {
                    console.line(format!(
                        "  id={} resume={} action={} {}",
                        row.get("id").and_then(Value::as_u64).unwrap_or(0),
                        row.get("resume_record_id").and_then(Value::as_u64).unwrap_or(0),
                        row.get("action").and_then(Value::as_str).unwrap_or(""),
                        row.get("message").and_then(Value::as_str).unwrap_or(""),
                    ));
                }
            }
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
    let result = match MedicationService::new().auto_sync(days, dry_run, limit).await {
        Ok(result) => result,
        Err(error) => {
            if !quiet {
                console.error(format!("sync-medication gagal: {}", error.message));
            }
            return Ok(1);
        }
    };

    let num = |key: &str| -> u64 {
        result.get(key).and_then(|value| value.as_u64()).unwrap_or(0)
    };
    let synced = num("synced");
    let failed = num("failed");
    let waiting_kfa = num("waiting_kfa");
    let fetch = result.get("fetch").cloned().unwrap_or(json!({}));
    let fetched = fetch.get("fetched").and_then(Value::as_u64).unwrap_or(0);
    let inserted = fetch.get("inserted").and_then(Value::as_u64).unwrap_or(0);

    if !quiet || synced > 0 || failed > 0 || waiting_kfa > 0 {
        let (year, month, day, hour, minute, second) = audit::local_parts();
        crate::console::summary_line(console, format!(
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] medication: fetched={fetched} baru={inserted} terkirim={synced} gagal={failed} menunggu_kfa={waiting_kfa}{}",
            if dry_run { " (dry-run)" } else { "" }
        ));
        if !quiet {
            if let Some(items) = result.get("results").and_then(|value| value.as_array()) {
                for row in items {
                    console.line(format!(
                        "  {}: id={} resume={} source={} {}",
                        text_of(row, "action"),
                        row.get("id").and_then(Value::as_u64).unwrap_or(0),
                        row.get("resume_record_id").and_then(Value::as_u64).unwrap_or(0),
                        text_of(row, "source"),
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
    event.insert("waiting_kfa".to_owned(), json!(waiting_kfa));
    audit::event(
        &Actor {
            via: "console".to_owned(),
            ..Actor::default()
        },
        "medication.auto_sync",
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
