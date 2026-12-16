use laravel::console::{Console, command};
use serde_json::Value;

use crate::pacs::eresume::ResumeService;

#[command("pacs:retry-eresume-errors")]
pub async fn retry_eresume_errors(
    /// Batas jumlah record (0 = semua).
    #[arg(long, default_value_t = 0)]
    limit: usize,
    /// Hanya tampilkan daftar yang akan di-retry.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    let result = ResumeService::new()
        .retry_patient_icd_errors(limit, dry_run, "console")
        .await;
    let value = match result {
        Ok(value) => value,
        Err(error) => {
            console.error(format!("retry-eresume-errors gagal: {}", error.message));
            return Ok(1);
        }
    };
    let num = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    if !quiet {
        console.line(format!(
            "retry E-Resume: total={} encounter={} synced={} failed={}{}",
            num("total"),
            num("encounter_created"),
            num("synced"),
            num("failed"),
            if dry_run { " (dry-run)" } else { "" }
        ));
        if let Some(items) = value.get("results").and_then(Value::as_array) {
            for row in items {
                console.line(format!(
                    "  id={} regno={} rm={} action={} {}",
                    row.get("id").and_then(Value::as_u64).unwrap_or(0),
                    row.get("regno").and_then(Value::as_str).unwrap_or(""),
                    row.get("rm").and_then(Value::as_str).unwrap_or(""),
                    row.get("action").and_then(Value::as_str).unwrap_or(""),
                    row.get("message").and_then(Value::as_str).unwrap_or(""),
                ));
            }
        }
    }
    Ok(u8::from(num("failed") > 0))
}
