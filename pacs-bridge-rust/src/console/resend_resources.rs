use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::audit::{self, Actor};
use crate::pacs::satusehat::{
    ResourceResendItem, ResourceResendOptions, ResourceResendService, SatusehatConfig,
};

/// Kirim ulang semua resource (tab Monitoring V2: Condition, Observation, ..., Obat) ke SATUSEHAT
/// lewat endpoint SIMRS (`ambil_kunjungan_kirim_ulang` → satusehat/kirim_encounter|kirim_resource|kirim_obat).
#[command("pacs:resend-resources")]
pub async fn resend_resources(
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
    /// Tipe resource: Encounter, Condition, Observation, Procedure, AllergyIntolerance,
    /// ServiceRequest, Specimen, ImagingStudy, Composition, NutritionOrder, Immunization,
    /// Obat (kosong/semua = semua tab).
    #[arg(long)]
    tipe: Option<String>,
    /// Batas jumlah (tipe|regno) per eksekusi (0 = semua).
    #[arg(long, default_value_t = 25)]
    limit: usize,
    /// Hanya tampilkan daftar, tidak mengirim ke SATUSEHAT.
    #[arg(long)]
    dry_run: bool,
    /// Jeda antar kirim per kunjungan (milidetik).
    #[arg(long, default_value_t = 1000)]
    delay_ms: u64,
    /// Ikut kirim `kirim_encounter` untuk kunjungan yang Encounter-nya belum ada (default:
    /// dilewati, ditangani `pacs:resend-encounters`).
    #[arg(long)]
    buat_encounter: bool,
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

    let service = ResourceResendService::new(config);
    let result = match service
        .resend(ResourceResendOptions {
            days,
            from,
            to,
            jenis: jenis.unwrap_or_default(),
            eselon: eselon.unwrap_or_default(),
            tipe,
            limit,
            dry_run,
            delay_ms: delay_ms.min(10_000),
            allow_encounter: buat_encounter,
            items,
        })
        .await
    {
        Ok(result) => result,
        Err(error) => {
            if !quiet {
                console.error(format!("resend-resources gagal: {}", error.message));
            }
            return Ok(1);
        }
    };

    let summary = result.get("summary").cloned().unwrap_or(json!({}));
    let total = num(&summary, "total");
    let skipped_cooldown = num(&summary, "skipped_cooldown");
    let deferred_no_encounter = num(&summary, "deferred_no_encounter");
    let eligible = num(&summary, "eligible");
    let selected = num(&summary, "selected");
    let sent = num(&summary, "sent");
    let warning = num(&summary, "warning");
    let failed = num(&summary, "failed");
    let deferred = num(&summary, "deferred");

    if !quiet || sent > 0 || warning > 0 || failed > 0 {
        let (year, month, day, hour, minute, second) = audit::local_parts();
        crate::console::summary_line(console, format!(
            "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] resend-resources: belum-terkirim={total} cooldown={skipped_cooldown} tanpa-encounter={deferred_no_encounter} siap={eligible} dipilih={selected} terkirim={sent} peringatan={warning} gagal={failed} ditunda={deferred}{}",
            if dry_run { " (dry-run)" } else { "" }
        ));

        if !quiet
            && let Some(results) = result.get("results").and_then(|value| value.as_array())
        {
            for row in results {
                let action = row.get("action").and_then(|value| value.as_str()).unwrap_or("");
                if matches!(action, "sent" | "warning" | "failed" | "dry-run") {
                    console.line(format!(
                        "  {action}: tipe={} regno={} enc={} {}",
                        text_of(row, "tipe"),
                        text_of(row, "regno"),
                        text_of(row, "id_encounter"),
                        text_of(row, "message"),
                    ));
                }
            }
        }
    }

    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    if let Some(tipe) = result.get("tipe") {
        event.insert("tipe".to_owned(), tipe.clone());
    }
    for key in [
        "total",
        "skipped_cooldown",
        "deferred_no_encounter",
        "eligible",
        "selected",
        "sent",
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
        "satusehat.resend_resource",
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
