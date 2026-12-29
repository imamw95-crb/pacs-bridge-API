use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::satusehat::{
    ResourceGenerateOptions, ResourceGenerateService, ResourceResendItem, SatusehatConfig,
};

/// Tombol **Generate Data** tab resource Monitoring V2: siapkan baris lokal `tra_*_satusehat`
/// per kunjungan (tanpa kirim) lewat `satusehat/generate_encounter_lokal|generate_resource|
/// kirim_obat/.../simpan`, supaya `pacs:resend-resources` bisa mengirimnya.
#[command("pacs:generate-resources")]
pub async fn generate_resources(
    /// Rentang hari ke belakang (default dari Pengaturan, 7 hari).
    #[arg(long)]
    days: Option<u32>,
    /// Tanggal awal eksplisit dd/mm/yyyy (pakai bersama --to).
    #[arg(long)]
    from: Option<String>,
    /// Tanggal akhir eksplisit dd/mm/yyyy (pakai bersama --from).
    #[arg(long)]
    to: Option<String>,
    /// Jenis rawat: Y = Rajal, N = Ranap (kosong = keduanya).
    #[arg(long)]
    jenis: Option<String>,
    /// Penjamin: bpjs / non (kosong = semua).
    #[arg(long)]
    eselon: Option<String>,
    /// Tipe resource (kosong/semua = 12 tab resource).
    #[arg(long)]
    tipe: Option<String>,
    /// baru = hanya kunjungan yang belum punya baris lokal (default), semua = semua kunjungan.
    #[arg(long)]
    mode: Option<String>,
    /// Batas jumlah (tipe|regno) per eksekusi (0 = semua).
    #[arg(long, default_value_t = 25)]
    limit: usize,
    /// Hanya tampilkan daftar, tidak generate.
    #[arg(long)]
    dry_run: bool,
    /// Jeda antar kunjungan (milidetik).
    #[arg(long, default_value_t = 1000)]
    delay_ms: u64,
    /// Regno tertentu (pisahkan koma), wajib bersama --tipe; melewati cooldown.
    #[arg(long)]
    regno: Option<String>,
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

    let tipe = tipe.unwrap_or_default();
    let items = match regno.as_deref() {
        Some(list) => {
            if tipe.trim().is_empty() {
                if !quiet {
                    console.error("--regno memerlukan --tipe (mis. --tipe=Condition).");
                }
                return Ok(1);
            }
            list.split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| ResourceResendItem {
                    tipe: tipe.clone(),
                    regno: value.to_owned(),
                })
                .collect::<Vec<_>>()
        }
        None => Vec::new(),
    };

    let service = ResourceGenerateService::new(config);
    let result = match service
        .generate(ResourceGenerateOptions {
            days,
            from,
            to,
            jenis: jenis.unwrap_or_default(),
            eselon: eselon.unwrap_or_default(),
            tipe,
            mode: mode.unwrap_or_default(),
            limit,
            dry_run,
            delay_ms: delay_ms.min(10_000),
            items,
        })
        .await
    {
        Ok(result) => result,
        Err(error) => {
            if !quiet {
                console.error(format!("generate-resources gagal: {}", error.message));
            }
            return Ok(1);
        }
    };

    let summary = result.get("summary").cloned().unwrap_or(json!({}));
    let total = num(&summary, "total");
    let skipped_cooldown = num(&summary, "skipped_cooldown");
    let eligible = num(&summary, "eligible");
    let selected = num(&summary, "selected");
    let generated = num(&summary, "generated");
    let warning = num(&summary, "warning");
    let failed = num(&summary, "failed");
    let deferred = num(&summary, "deferred");

    if !quiet || generated > 0 || warning > 0 || failed > 0 {
        let (year, month, day, hour, minute, second) = audit::local_parts();
        crate::console::summary_line(console, format!(
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] generate-resources: belum-ada={total} cooldown={skipped_cooldown} siap={eligible} dipilih={selected} digenerate={generated} peringatan={warning} gagal={failed} ditunda={deferred}{}",
            if dry_run { " (dry-run)" } else { "" }
        ));

        if !quiet
            && let Some(results) = result.get("results").and_then(|value| value.as_array())
        {
            for row in results {
                let action = row
                    .get("action")
                    .and_then(|value| value.as_str())
                    .unwrap_or("");
                if matches!(action, "sent" | "warning" | "failed" | "dry-run") {
                    console.line(format!(
                        "  {action}: tipe={} regno={} {}",
                        text_of(row, "tipe"),
                        text_of(row, "regno"),
                        text_of(row, "message"),
                    ));
                }
            }
        }
    }

    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    if let Some(value) = result.get("tipe") {
        event.insert("tipe".to_owned(), value.clone());
    }
    if let Some(value) = result.get("mode") {
        event.insert("mode".to_owned(), value.clone());
    }
    for key in [
        "total",
        "skipped_cooldown",
        "eligible",
        "selected",
        "generated",
        "warning",
        "failed",
        "deferred",
    ] {
        if let Some(value) = summary.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(
        &Actor {
            via: "console".to_owned(),
            ..Actor::default()
        },
        "satusehat.generate_resource",
        Some(&event),
    );

    Ok(u8::from(failed > 0))
}

fn num(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn text_of(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_owned()
}
