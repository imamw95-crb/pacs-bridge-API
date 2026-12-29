use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use crate::pacs::Bridge;
use crate::pacs::error::OrthancError;
use crate::pacs::paths;

/// Tarik study otomatis dari PACS sumber (default `SANTESRV1`) ke Orthanc lokal.
///
///   1. C-FIND Study Root ke PACS sumber: `StudyDate` = tanggal yang diminta
///   2. Study yang StudyInstanceUID-nya sudah ada di Orthanc dilewati
///   3. Study baru di-C-GET (Orthanc jadi SCU) lalu job-nya ditunggu sampai selesai
#[command("pacs:pull-santesrv1")]
pub async fn pull_santesrv1(
    /// Tanggal tarikan: today | yesterday | YYYYMMDD.
    #[arg(long, default_value = "today")]
    date: String,
    /// Nama modality sumber (AET) di Orthanc.
    #[arg(long)]
    source: Option<String>,
    /// Batas jumlah study baru per eksekusi (0 = tanpa batas).
    #[arg(long, default_value_t = 0)]
    limit: usize,
    /// Batas tunggu job C-GET (detik).
    #[arg(long, default_value_t = 120)]
    timeout: u64,
    /// Hanya daftar study baru, tidak menarik.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let quiet = console.is_quiet();
    let source = source
        .or_else(|| std::env::var("PACS_PULL_SOURCE").ok())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "SANTESRV1".to_owned());
    let date = match resolve_date(&date) {
        Ok(date) => date,
        Err(message) => {
            console.error(message);

            return Ok(1);
        }
    };
    let timeout = timeout.max(10);
    let started = std::time::Instant::now();

    let bridge = Bridge::from_setting_file();
    let client = bridge.client();

    let lock_path = paths::data_dir().join("pull-santesrv1.lock");
    paths::ensure_parent(&lock_path);
    let Some(_lock) =
        crate::pacs::lock::FileLock::acquire(&lock_path, std::time::Duration::from_secs(30))
    else {
        log_line(
            console,
            "lewati: proses tarikan lain masih berjalan (lock aktif > 30 detik)",
        );

        return Ok(0);
    };

    if !quiet {
        log_line(
            console,
            &format!(
                "mulai tarikan: sumber={source} tanggal={date} orthanc={}{}",
                client.base_url(),
                if dry_run { " (dry-run)" } else { "" }
            ),
        );
    }

    let mut query_id = String::new();
    let mut pulled = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut instances = 0usize;
    let mut processed = 0usize;

    let outcome: Result<(), OrthancError> = async {
        query_id = client
            .modality_query(&source, &query_one("StudyDate", &date), "Study")
            .await?;
        if query_id.is_empty() {
            return Err(OrthancError::connection(
                "Orthanc tidak mengembalikan ID query C-FIND",
            ));
        }

        let answers = client.query_answers(&query_id).await?;
        if !quiet {
            log_line(
                console,
                &format!(
                    "{source} melaporkan {} study pada {date}",
                    answers.len()
                ),
            );
        }

        for index in answers {
            let tags = client.query_answer_content(&query_id, &index).await?;
            let uid = tag_value(&tags, "0020,000d");
            let accession = tag_value(&tags, "0008,0050");
            let patient_id = tag_value(&tags, "0010,0020");

            if uid.is_empty() {
                log_line(console, "lewat: jawaban C-FIND tanpa StudyInstanceUID");
                continue;
            }

            let existing = client
                .find(&query_one("StudyInstanceUID", &uid), "Study", 1, false, &[])
                .await?;
            if !existing.is_empty() {
                skipped += 1;
                continue;
            }

            if limit > 0 && processed >= limit {
                log_line(
                    console,
                    &format!(
                        "batas --limit={limit} tercapai, sisa study ditunda ke tarikan berikutnya"
                    ),
                );
                break;
            }
            processed += 1;

            if dry_run {
                log_line(
                    console,
                    &format!("baru (belum di tarik): acc={accession} pid={patient_id} uid={uid}"),
                );
                continue;
            }

            let job_id = match client
                .modality_get(
                    &source,
                    vec![json!({ "StudyInstanceUID": uid })],
                    "Study",
                    timeout.min(60),
                )
                .await
            {
                Ok(job_id) => job_id,
                Err(error) => {
                    failed += 1;
                    log_line(console, &format!("GAGAL: acc={accession} pid={patient_id} {error}"));
                    continue;
                }
            };

            match client.wait_job(&job_id, timeout).await {
                Ok(job) => {
                    let state = job.get("State").and_then(Value::as_str).unwrap_or("");
                    let error_code = job.get("ErrorCode").and_then(Value::as_i64).unwrap_or(-1);
                    let dimse = dimse_status(&job);

                    if state == "Success" && error_code == 0 && dimse == 0 {
                        let received = received_instances(&job);
                        instances += received;
                        pulled += 1;
                        log_line(
                            console,
                            &format!("ditarik: acc={accession} pid={patient_id} instance={received}"),
                        );
                    } else {
                        failed += 1;
                        log_line(
                            console,
                            &format!(
                                "GAGAL: acc={accession} pid={patient_id} state={state} error={error_code} dimse=0x{dimse:04X} ({})",
                                job.get("ErrorDescription")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                            ),
                        );
                    }
                }
                Err(error) => {
                    failed += 1;
                    log_line(console, &format!("GAGAL: acc={accession} pid={patient_id} {error}"));
                }
            }
        }

        Ok(())
    }
    .await;

    if let Err(error) = outcome {
        log_line(console, &format!("error: {error}"));
        failed += 1;
    }

    if !query_id.is_empty()
        && let Err(error) = client.delete_query(&query_id).await
    {
        log_line(
            console,
            &format!("peringatan: gagal hapus query {query_id} ({error})"),
        );
    }

    if !quiet || pulled > 0 || failed > 0 {
        log_line(
            console,
            &format!(
                "ringkasan: tanggal={date} sumber={source} baru={pulled} dilewati={skipped} gagal={failed} instance={instances} durasi={:.1}s",
                started.elapsed().as_secs_f64()
            ),
        );
    }

    Ok(u8::from(failed > 0))
}

fn resolve_date(value: &str) -> Result<String, String> {
    let normalized = value.trim().to_lowercase();
    let (year, month, day, _, _, _) = crate::pacs::audit::local_parts();

    match normalized.as_str() {
        "today" => Ok(format!("{year:04}{month:02}{day:02}")),
        "yesterday" => Ok(previous_day(year, month, day)),
        other => {
            if other.len() == 8 && other.chars().all(|c| c.is_ascii_digit()) {
                Ok(other.to_owned())
            } else {
                Err(format!(
                    "Format --date harus today|yesterday|YYYYMMDD, diberi: {value}"
                ))
            }
        }
    }
}

fn previous_day(year: i32, month: u32, day: u32) -> String {
    let mut year = year;
    let mut month = month;
    let mut day = day;

    if day > 1 {
        day -= 1;
    } else {
        if month == 1 {
            year -= 1;
            month = 12;
        } else {
            month -= 1;
        }
        day = days_in_month(year, month);
    }

    format!("{year:04}{month:02}{day:02}")
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
        _ => 31,
    }
}

fn log_line(console: &mut Console, message: &str) {
    let (year, month, day, hour, minute, second) = crate::pacs::audit::local_parts();
    crate::console::summary_line(console, format!(
        "[{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}] {message}"
    ));
}

fn tag_value(tags: &Map<String, Value>, tag: &str) -> String {
    tags.get(tag)
        .and_then(|item| item.get("Value"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn received_instances(job: &Value) -> usize {
    job.get("Content")
        .and_then(|content| content.get("Details"))
        .and_then(Value::as_array)
        .map(|details| {
            details
                .iter()
                .map(|detail| {
                    detail
                        .get("ReceivedInstancesIds")
                        .and_then(Value::as_array)
                        .map(|ids| ids.len())
                        .unwrap_or(0)
                })
                .sum()
        })
        .unwrap_or(0)
}

fn dimse_status(job: &Value) -> i64 {
    job.get("Content")
        .and_then(|content| content.get("Details"))
        .and_then(Value::as_array)
        .map(|details| {
            details
                .iter()
                .map(|detail| {
                    detail
                        .get("DimseErrorStatus")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                })
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

fn query_one(key: &str, value: &str) -> Map<String, Value> {
    let mut query = Map::new();
    query.insert(key.to_owned(), Value::String(value.to_owned()));

    query
}
