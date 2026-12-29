use laravel::console::{Console, command};
use serde_json::{Map, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::kfa_master::KfaMasterService;
use crate::pacs::satusehat::SatusehatConfig;

/// Unduh seluruh master KFA obat dari SATUSEHAT ke `data/kfa-master.json`.
#[command("pacs:kfa-download")]
pub async fn kfa_download(console: &mut Console) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    let config = SatusehatConfig::load();
    if config.client_id.trim().is_empty() || config.client_secret.trim().is_empty() {
        if !quiet {
            console.error("Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.");
        }
        return Ok(2);
    }
    let service = KfaMasterService::new();
    match service.download(&config).await {
        Ok(result) => {
            let num = |key: &str| result.get(key).and_then(|value| value.as_u64()).unwrap_or(0);
            let (year, month, day, hour, minute, second) = audit::local_parts();
            crate::console::summary_line(console, format!(
                "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] kfa-master: total={} halaman={} bytes={}",
                num("total"),
                num("pages"),
                num("file_size")
            ));
            let mut event = Map::new();
            event.insert("total".to_owned(), json!(num("total")));
            event.insert("pages".to_owned(), json!(num("pages")));
            audit::event(
                &Actor {
                    via: "console".to_owned(),
                    ..Actor::default()
                },
                "kfa.download",
                Some(&event),
            );
            Ok(0)
        }
        Err(error) => {
            if !quiet {
                console.error(format!("kfa-download gagal: {}", error.message));
            }
            Ok(1)
        }
    }
}
