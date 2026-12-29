use std::io::Write;

use laravel::console::{Console, command};
use serde_json::{Map, Value, json};
use sha2::Sha256;

use crate::pacs::Bridge;
use crate::pacs::paths;
use crate::pacs::settings::Settings;

/// Kirim callback `study.received` ke SIMRS saat ada study baru (stabil) di Orthanc.
///
/// Membaca `/changes` Orthanc sejak sequence terakhir (`data/notify-state.json`), lalu POST ke
/// `callback_url` dengan tanda tangan HMAC-SHA256 di header `X-Bridge-Signature`.
#[command("pacs:notify-studies")]
pub async fn notify_studies(
    /// Tampilkan payload tanpa mengirim.
    #[arg(long)]
    dry_run: bool,
    /// Kirim payload study terbaru saja (uji callback).
    #[arg(long)]
    latest: bool,
    /// Mulai dari sequence Orthanc tertentu (abaikan state).
    #[arg(long)]
    since: Option<i64>,
    /// Jumlah changes per halaman.
    #[arg(long, default_value_t = 100)]
    limit: usize,
    /// Batas callback per eksekusi.
    #[arg(long = "max", default_value_t = 200)]
    max: usize,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    let limit = limit.clamp(1, 1000);
    let max = max.max(1);

    let settings = Settings::default().all();
    let url = env_or_setting("PACS_CALLBACK_URL", &settings, "callback_url");
    let key = env_or_setting("PACS_CALLBACK_KEY", &settings, "callback_key");

    if url.is_empty() {
        if !quiet {
            console.error(
                "callback_url belum diisi (dashboard → Pengaturan → panel API Bridge / Callback).",
            );

            return Ok(2);
        }

        return Ok(0);
    }
    if key.is_empty() && !dry_run {
        if !quiet {
            console.error(
                "callback_key belum diisi — callback tanpa tanda tangan HMAC tidak diizinkan.",
            );

            return Ok(2);
        }

        return Ok(0);
    }

    let lock_path = paths::data_dir().join("notify-studies.lock");
    paths::ensure_parent(&lock_path);
    let Some(_lock) = crate::pacs::lock::FileLock::try_acquire(&lock_path) else {
        if !quiet {
            console.line("lewati: proses notifikasi lain masih berjalan");
        }

        return Ok(0);
    };

    let bridge = Bridge::from_setting_file();
    let client = bridge.client();
    let mut studies = bridge.studies();

    if latest {
        let recent = studies.recent(1, None).await.unwrap_or_default();
        let Some(study) = recent.first() else {
            if !quiet {
                console.line("tidak ada study di Orthanc");
            }

            return Ok(0);
        };

        let payload = build_payload(study, &mut studies).await;
        let ok = deliver(&url, &key, &payload, dry_run, quiet, console).await;

        return Ok(u8::from(!ok && !dry_run));
    }

    let state_path = paths::notify_state_file();
    let mut since = match since {
        Some(value) => value.max(0),
        None => read_state(&state_path)
            .map(|state| state.get("last_seq").and_then(Value::as_i64).unwrap_or(-1))
            .unwrap_or(-1),
    };

    if since < 0 {
        // Pertama kali: mulai dari posisi terakhir supaya tidak membanjiri SIMRS dengan studi lama.
        let last = client.last_sequence().await.unwrap_or(0);
        write_state(&state_path, last);
        if !quiet {
            console.line(format!(
                "state awal dibuat pada sequence {last} (tidak ada callback untuk studi lama)"
            ));
        }

        return Ok(0);
    }

    let mut sent = 0usize;
    let mut failed = 0usize;
    let mut seen: Vec<String> = Vec::new();
    let mut pages = 0;

    loop {
        pages += 1;
        let result = match client.changes(since, limit, true).await {
            Ok(result) => result,
            Err(error) => {
                console.error(format!("notify-studies gagal: {}", error.message));

                return Ok(1);
            }
        };

        let changes = result
            .get("Changes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let last = result.get("Last").and_then(Value::as_i64).unwrap_or(since);
        let done = result.get("Done").and_then(Value::as_bool).unwrap_or(true);

        for change in changes {
            let seq = change.get("Seq").and_then(Value::as_i64).unwrap_or(since);
            since = since.max(seq);

            if change.get("ChangeType").and_then(Value::as_str) != Some("StableStudy") {
                continue;
            }

            let study_id = change.get("ID").and_then(Value::as_str).unwrap_or("");
            if study_id.is_empty() || seen.iter().any(|id| id == study_id) {
                continue;
            }
            seen.push(study_id.to_owned());

            if sent >= max {
                if !quiet {
                    console.line(format!(
                        "batas --max={max} tercapai, sisanya diproses pada jadwal berikutnya"
                    ));
                }
                break;
            }

            let study = match client.study(study_id).await {
                Ok(study) => study,
                Err(error) => {
                    console.error(format!("lewati study {study_id}: {}", error.message));
                    continue;
                }
            };

            let payload = build_payload(&study, &mut studies).await;
            let ok = deliver(&url, &key, &payload, dry_run, quiet, console).await;
            if ok {
                sent += 1;
                write_state(&state_path, since);
            } else {
                failed += 1;
                break;
            }
        }

        if failed > 0 {
            break;
        }

        since = since.max(last);
        write_state(&state_path, since);

        if done || pages >= 20 {
            break;
        }
        if sent >= max {
            break;
        }
    }

    if quiet {
        if sent > 0 || failed > 0 {
            crate::console::summary_line(
                console,
                format!(
                    "{} notify: {sent} terkirim, {failed} gagal",
                    crate::pacs::audit::now_rfc3339()
                ),
            );
        }
    } else {
        console.line(format!("selesai: {sent} callback terkirim, {failed} gagal"));
    }

    Ok(u8::from(failed > 0))
}

async fn build_payload(study: &Value, studies: &mut crate::pacs::studies::StudyService) -> Value {
    let study_id = study.get("ID").and_then(Value::as_str).unwrap_or("");
    let with_modality = studies
        .attach_modalities(vec![study.clone()], None)
        .await
        .ok()
        .and_then(|mut items| items.drain(..).next())
        .unwrap_or_else(|| study.clone());

    let images = studies
        .instances(study_id)
        .await
        .map(|items| items.len())
        .unwrap_or(0);
    let modality_text = with_modality
        .get("MainDicomTags")
        .and_then(|tags| tags.get("Modality"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let modalities: Vec<String> = modality_text
        .split('/')
        .map(|value| value.trim().to_uppercase())
        .filter(|value| !value.is_empty())
        .collect();

    json!({
        "event": "study.received",
        "sent_at": crate::pacs::audit::now_rfc3339(),
        "accession_number": with_modality
            .get("MainDicomTags")
            .and_then(|tags| tags.get("AccessionNumber"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        "patient_id": with_modality
            .get("PatientMainDicomTags")
            .and_then(|tags| tags.get("PatientID"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        "patient_name": with_modality
            .get("PatientMainDicomTags")
            .and_then(|tags| tags.get("PatientName"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        "study_id": study_id,
        "study_instance_uid": with_modality
            .get("MainDicomTags")
            .and_then(|tags| tags.get("StudyInstanceUID"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        "study_date": with_modality
            .get("MainDicomTags")
            .and_then(|tags| tags.get("StudyDate"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        "modalities": modalities,
        "images": images,
        "status": "completed",
    })
}

async fn deliver(
    url: &str,
    key: &str,
    payload: &Value,
    dry_run: bool,
    quiet: bool,
    console: &mut Console,
) -> bool {
    let body = serde_json::to_string(payload).unwrap_or_default();

    if dry_run {
        console.line(format!("[dry-run] POST {url}"));
        console.line(body);

        return true;
    }

    let signature = {
        use hmac::{Hmac, Mac};
        let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("hmac key");
        mac.update(body.as_bytes());
        format!("sha256={}", hex(&mac.finalize().into_bytes()))
    };

    let mut attempt = 0u32;
    let mut status = 0u16;
    let mut error = String::new();

    loop {
        attempt += 1;
        let result = laravel::http::client::post(url.to_owned())
            .body(body.clone(), "application/json")
            .header("accept", "application/json")
            .header("user-agent", "pacs-bridge-notifier/1.0")
            .header("x-bridge-event", "study.received")
            .header("x-bridge-key", key)
            .header("x-bridge-signature", signature.clone())
            .timeout(std::time::Duration::from_secs(15))
            .await;

        match result {
            Ok(response) => {
                status = response.status().as_u16();
                error.clear();
                if (200..300).contains(&status) {
                    break;
                }
            }
            Err(failure) => {
                error = failure.to_string();
            }
        }

        if attempt >= 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500 * attempt as u64)).await;
    }

    let ok = (200..300).contains(&status);
    let log = json!({
        "ts": crate::pacs::audit::now_rfc3339(),
        "event": payload.get("event").cloned().unwrap_or(json!("study.received")),
        "accession": payload.get("accession_number").cloned().unwrap_or(Value::Null),
        "study_id": payload.get("study_id").cloned().unwrap_or(Value::Null),
        "url": url,
        "status": status,
        "attempts": attempt,
        "ok": ok,
        "error": error,
    });
    let log_path = paths::callback_log_file();
    paths::ensure_parent(&log_path);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        let _ = writeln!(file, "{log}");
    }

    if !quiet {
        console.line(format!(
            "{} {} -> HTTP {status}{}",
            if ok { "[OK]" } else { "[GAGAL]" },
            payload
                .get("accession_number")
                .and_then(Value::as_str)
                .unwrap_or("-"),
            if error.is_empty() {
                String::new()
            } else {
                format!(" ({error})")
            }
        ));
    }

    ok
}

fn env_or_setting(env: &str, settings: &Map<String, Value>, key: &str) -> String {
    if let Ok(value) = std::env::var(env)
        && !value.is_empty()
    {
        return value.trim().to_owned();
    }

    settings
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn read_state(path: &std::path::Path) -> Option<Map<String, Value>> {
    crate::pacs::config::read_json_object(path)
}

fn write_state(path: &std::path::Path, sequence: i64) {
    paths::ensure_parent(path);
    let state = json!({
        "last_seq": sequence,
        "updated_at": crate::pacs::audit::now_rfc3339(),
    });
    let _ = std::fs::write(path, format!("{state}\n"));
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }

    out
}
