use laravel::console::{Console, command};
use serde_json::Value;

use crate::pacs::audit::{self, Actor};
use crate::pacs::eresume::ResumeService;

/// Buat Encounter SATUSEHAT dari data pasien/registrasi SIMRS untuk E-Resume yang belum punya Encounter.
#[command("pacs:create-encounters")]
pub async fn create_encounters(
    /// ID E-Resume tertentu (opsional; default semua yang belum punya Encounter).
    #[arg(long)]
    id: Option<u64>,
    /// Batas jumlah record per eksekusi (default 10).
    #[arg(long, default_value_t = 10)]
    limit: usize,
    /// Hanya tampilkan rencana, tidak menulis record atau membuat Encounter.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    let service = ResumeService::new();
    let result = match id {
        Some(id) => service.create_encounter(id, "console", dry_run).await,
        None => {
            service
                .create_missing_encounters(&[], limit, dry_run, "console")
                .await
        }
    };
    let value = match result {
        Ok(value) => value,
        Err(error) => {
            if !quiet {
                console.error(format!("create-encounters gagal: {}", error.message));
            }
            return Ok(1);
        }
    };

    if let Some(id) = id {
        let success = value
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !quiet || !success {
            console.line(format!(
                "e-resume id={id}: {} {}",
                value.get("action").and_then(Value::as_str).unwrap_or(""),
                value.get("message").and_then(Value::as_str).unwrap_or(""),
            ));
        }
        let mut event = serde_json::Map::new();
        event.insert("id".to_owned(), serde_json::json!(id));
        for key in ["action", "encounter_id", "message"] {
            if let Some(item) = value.get(key) {
                event.insert(key.to_owned(), item.clone());
            }
        }
        audit::event(
            &Actor {
                via: "console".to_owned(),
                ..Actor::default()
            },
            "e_resume.create_encounter",
            Some(&event),
        );
        return Ok(u8::from(!success));
    }

    let num = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    let total = num("total");
    let created = num("created");
    let reused = num("reused");
    let failed = num("failed");
    if !quiet || total > 0 || failed > 0 {
        console.line(format!(
            "create-encounters: total={total} dibuat={created} dipakai-ulang={reused} gagal={failed}{}",
            if dry_run { " (dry-run)" } else { "" }
        ));
        if !quiet
            && let Some(items) = value.get("results").and_then(Value::as_array)
        {
            for row in items {
                console.line(format!(
                    "  {}: id={} regno={} nama={} {}",
                    row.get("action").and_then(Value::as_str).unwrap_or(""),
                    row.get("id").and_then(Value::as_u64).unwrap_or(0),
                    row.get("regno").and_then(Value::as_str).unwrap_or(""),
                    row.get("nama").and_then(Value::as_str).unwrap_or(""),
                    row.get("message").and_then(Value::as_str).unwrap_or(""),
                ));
            }
        }
    }
    let mut event = serde_json::Map::new();
    event.insert("dry_run".to_owned(), serde_json::json!(dry_run));
    for key in ["total", "created", "reused", "failed"] {
        if let Some(item) = value.get(key) {
            event.insert(key.to_owned(), item.clone());
        }
    }
    audit::event(
        &Actor {
            via: "console".to_owned(),
            ..Actor::default()
        },
        "e_resume.create_encounters",
        Some(&event),
    );
    Ok(u8::from(failed > 0))
}
