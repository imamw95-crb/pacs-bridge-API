use laravel::console::{Console, command};
use serde_json::Value;

use crate::pacs::nik_not_found::NikNotFoundService;
use crate::pacs::satusehat::SatusehatConfig;

/// Isi `data/nik-not-found.json` dari kegagalan NIK lama di `data/e-resume.json`
/// (NIK pasien diambil dari cache IHS lalu SIMRS).
#[command("pacs:nik-not-found-backfill")]
pub async fn nik_not_found_backfill(console: &mut Console) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    let config = SatusehatConfig::load();
    let service = NikNotFoundService::new();
    let worker_added = match service.backfill_from_worker_state(&config).await {
        Ok(value) => value,
        Err(error) => {
            console.error(format!(
                "nik-not-found-backfill (state worker) gagal: {}",
                error.message
            ));
            0
        }
    };
    let result = service.backfill_from_eresume(&config).await;
    let value = match result {
        Ok(value) => value,
        Err(error) => {
            console.error(format!("nik-not-found-backfill gagal: {}", error.message));
            return Ok(1);
        }
    };
    if !quiet {
        let num = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
        console.line(format!(
            "nik-not-found backfill: total={} dari_state_worker={} baru={} dilewati={} dengan_nik={}",
            num("total"),
            worker_added,
            num("added"),
            num("skipped"),
            num("with_nik")
        ));
    }
    Ok(0)
}
