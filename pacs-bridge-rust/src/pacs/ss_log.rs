use std::collections::{BTreeMap, HashSet};

use serde_json::{json, Value};

use crate::pacs::audit;
use crate::pacs::paths;

/// Ringkasan log pengiriman SATUSEHAT (gabungan log per record + event worker dari audit).
pub fn recent(resource: &str, status: &str, query: &str, limit: usize) -> Vec<Value> {
    let resource_filter = resource.trim().to_lowercase();
    let status_filter = status.trim().to_lowercase();
    let needles: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();
    let limit = limit.clamp(1, 500);
    let mut entries: Vec<Value> = Vec::new();

    for (key, label, path) in stores() {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(store) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(records) = store.get("records").and_then(Value::as_array) else {
            continue;
        };
        for record in records {
            let is_statement = key == "medication"
                && text(record, "source") == "rm_digital";
            let entry_key = if is_statement {
                "medication_statement".to_owned()
            } else {
                key.to_owned()
            };
            if !resource_filter.is_empty() && resource_filter != entry_key {
                continue;
            }
            let entry_label = if is_statement {
                "MedicationStatement (RM Digital)".to_owned()
            } else {
                label.to_owned()
            };
            let rm = text(record, "rm");
            let nama = first_text(record, &["nama", "pasien"]);
            let regno = first_text(record, &["regno", "nota"]);
            let detail = first_text(
                record,
                &[
                    "nama_obat",
                    "obat",
                    "tindakan",
                    "diet_name",
                    "no_sitb",
                    "study_description",
                    "diagnosa",
                ],
            );
            let Some(logs) = record.get("logs").and_then(Value::as_array) else {
                continue;
            };
            let subject = format!("{rm} {nama} {regno} {detail}").to_lowercase();
            for log in logs.iter().take(10) {
                let success = log
                    .get("success")
                    .and_then(Value::as_bool)
                    .unwrap_or_else(|| text(log, "status") == "synced");
                let log_status = if success { "success" } else { "failed" };
                if !status_filter.is_empty() && status_filter != log_status {
                    continue;
                }
                let ref_id = first_text(
                    log,
                    &[
                        "composition_id",
                        "immunization_id",
                        "episode_of_care_id",
                        "medication_statement_id",
                        "medication_request_id",
                        "medication_id",
                        "service_request_id",
                        "encounter_id",
                        "immunization_id",
                    ],
                );
                if !needles.is_empty() {
                    let hay = format!(
                        "{} {} {} {}",
                        subject,
                        text(log, "message"),
                        text(log, "action"),
                        ref_id
                    )
                    .to_lowercase();
                    if !needles.iter().all(|token| hay.contains(token.as_str())) {
                        continue;
                    }
                }
                entries.push(serde_json::json!({
                    "ts": text(log, "ts"),
                    "source": "record",
                    "resource": entry_key,
                    "resource_label": entry_label,
                    "rm": rm,
                    "nama": nama,
                    "regno": regno,
                    "detail": detail,
                    "action": text(log, "action"),
                    "http_status": log.get("http_status").cloned().unwrap_or(Value::Null),
                    "status": log_status,
                    "message": text(log, "message"),
                    "user": text(log, "user"),
                    "ref_id": ref_id,
                }));
            }
        }
    }

    if resource_filter.is_empty() || resource_filter == "worker" {
        let audit_rows = audit::tail(2000, &[]);
        for row in audit_rows {
            let event = text(&row, "event");
            if event.is_empty()
                || event == "request"
                || event == "auth.login"
                || !is_satusehat_event(&event)
            {
                continue;
            }
            let failed = row.get("failed").and_then(Value::as_u64).unwrap_or(0);
            let status = if failed > 0 { "failed" } else { "success" };
            if !status_filter.is_empty() && status_filter != status {
                continue;
            }
            let mut parts: Vec<String> = Vec::new();
            if let Some(map) = row.as_object() {
                for (key, value) in map {
                    if matches!(
                        key.as_str(),
                        "ts" | "event" | "auth" | "user" | "role" | "ip" | "status"
                    ) {
                        continue;
                    }
                    let text_value = match value {
                        Value::String(text) => text.clone(),
                        Value::Null => continue,
                        other => other.to_string(),
                    };
                    parts.push(format!("{key}={text_value}"));
                }
            }
            let details = parts.join(" ");
            if !needles.is_empty() {
                let hay = format!(
                    "{event} {details} {}",
                    first_text(&row, &["user", "auth"])
                )
                .to_lowercase();
                if !needles.iter().all(|token| hay.contains(token.as_str())) {
                    continue;
                }
            }
            entries.push(serde_json::json!({
                "ts": text(&row, "ts"),
                "source": "worker",
                "resource": "worker",
                "resource_label": "Worker SATUSEHAT",
                "rm": "",
                "nama": "",
                "regno": "",
                "detail": "",
                "action": event,
                "http_status": Value::Null,
                "status": status,
                "message": details,
                "user": first_text(&row, &["user", "auth"]),
                "ref_id": "",
            }));
        }
    }

    entries.sort_by(|left, right| {
        text(right, "ts").cmp(&text(left, "ts"))
    });
    entries.truncate(limit);
    entries
}

fn is_satusehat_event(event: &str) -> bool {
    let prefixes = [
        "satusehat.",
        "e_resume.",
        "immunization.",
        "prognas_tb.",
        "prognas.",
        "medication.",
        "medication_statement.",
        "hiv.",
        "gizi.",
        "radiologi.",
        "kfa.",
    ];
    prefixes.iter().any(|prefix| event.starts_with(prefix))
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned()
}

fn first_text(value: &Value, keys: &[&str]) -> String {
    for key in keys {
        let found = text(value, key);
        if !found.is_empty() {
            return found;
        }
    }
    String::new()
}

/// Kelompokkan log gagal per record menjadi pola yang bisa dibaca singkat +
/// dugaan penyebab dan saran tindak lanjut (hemat token saat diagnosis).
///
/// `days` = 0 berarti semua log; `resource` kosong berarti semua resource.
pub fn error_groups(resource: &str, days: u32, limit: usize) -> Vec<Value> {
    let resource_filter = resource.trim().to_lowercase();
    let limit = limit.clamp(1, 100);
    let cutoff = if days == 0 {
        None
    } else {
        Some(today_day_number() - i64::from(days))
    };

    struct Group {
        resource: String,
        label: String,
        http: Option<i64>,
        pattern: String,
        example: String,
        count: u64,
        records: HashSet<String>,
        last_seen: String,
        samples: Vec<Value>,
        sample_keys: HashSet<String>,
    }

    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for (key, label, path) in stores() {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(store) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(records) = store.get("records").and_then(Value::as_array) else {
            continue;
        };
        for record in records {
            let is_statement = key == "medication" && text(record, "source") == "rm_digital";
            let entry_key = if is_statement {
                "medication_statement"
            } else {
                key
            };
            if !resource_filter.is_empty() && resource_filter != entry_key {
                continue;
            }
            let entry_label = if is_statement {
                "MedicationStatement (RM Digital)"
            } else {
                label
            };
            let Some(logs) = record.get("logs").and_then(Value::as_array) else {
                continue;
            };
            let identity = format!(
                "{entry_key}:{}",
                record.get("id").and_then(Value::as_u64).unwrap_or(0)
            );
            for log in logs {
                if log_success(log) {
                    continue;
                }
                let ts = text(log, "ts");
                if let Some(cutoff) = cutoff {
                    if iso_day_number(&ts).map(|day| day < cutoff).unwrap_or(false) {
                        continue;
                    }
                }
                let message = text(log, "message");
                let raw_message = if message.is_empty() {
                    text(log, "action")
                } else {
                    message
                };
                let pattern = normalize_message(&raw_message);
                let http = log.get("http_status").and_then(Value::as_i64);
                let group_key = format!(
                    "{entry_key}|{}|{pattern}",
                    http.map(|code| code.to_string()).unwrap_or_default()
                );
                let group = groups.entry(group_key).or_insert_with(|| Group {
                    resource: entry_key.to_owned(),
                    label: entry_label.to_owned(),
                    http,
                    pattern,
                    example: String::new(),
                    count: 0,
                    records: HashSet::new(),
                    last_seen: String::new(),
                    samples: Vec::new(),
                    sample_keys: HashSet::new(),
                });
                group.count += 1;
                group.records.insert(identity.clone());
                if ts > group.last_seen {
                    group.last_seen = ts;
                }
                if group.example.is_empty() {
                    group.example = truncate(&raw_message, 240);
                }
                if group.samples.len() < 3 && group.sample_keys.insert(identity.clone()) {
                    group.samples.push(record_identity(record));
                }
            }
        }
    }

    let mut list: Vec<&Group> = groups.values().collect();
    list.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then(right.last_seen.cmp(&left.last_seen))
    });
    list.truncate(limit);
    list.into_iter()
        .map(|group| {
            let (cause, hint) = classify(&group.pattern, &group.example, group.http);
            json!({
                "resource": group.resource,
                "resource_label": group.label,
                "count": group.count,
                "records": group.records.len(),
                "http_status": group.http,
                "last_seen": group.last_seen,
                "cause": cause,
                "hint": hint,
                "pattern": group.pattern,
                "example": group.example,
                "samples": group.samples,
            })
        })
        .collect()
}

fn stores() -> [(&'static str, &'static str, std::path::PathBuf); 7] {
    [
        ("e-resume", "Composition (E-Resume)", paths::eresume_file()),
        ("immunization", "Immunization (Imunisasi)", paths::immunization_file()),
        ("prognas-tb", "EpisodeOfCare (Prognas TB)", paths::prognas_tb_file()),
        ("medication", "Medication (E-Resume)", paths::medication_file()),
        ("hiv-register", "Register HIV", paths::hiv_register_file()),
        ("gizi", "Instruksi Gizi", paths::gizi_orders_file()),
        ("radiologi", "ServiceRequest Radiologi", paths::radiologi_service_requests_file()),
    ]
}

fn record_identity(record: &Value) -> Value {
    json!({
        "id": record.get("id").and_then(Value::as_u64),
        "rm": text(record, "rm"),
        "regno": first_text(record, &["regno", "nota"]),
        "nama": first_text(record, &["nama", "pasien"]),
        "detail": first_text(
            record,
            &[
                "nama_obat",
                "obat",
                "tindakan",
                "diet_name",
                "no_sitb",
                "study_description",
                "diagnosa",
            ],
        ),
    })
}

fn log_success(log: &Value) -> bool {
    log.get("success")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| text(log, "status") == "synced")
}

fn truncate(value: &str, max_chars: usize) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push_str("...");
    out
}

/// Pesan dinormalkan: UUID/tanggal/angka panjang/isi tanda kutip jadi placeholder
/// supaya pesan sejenis untuk pasien berbeda masuk satu kelompok.
fn normalize_message(message: &str) -> String {
    let replaced = replace_dates(&replace_uuids(message));
    let quoted = collapse_quotes(&replaced);
    truncate(&collapse_numbers(&quoted), 200)
}

fn replace_uuids(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    while index < chars.len() {
        match uuid_length(&chars[index..]) {
            Some(length) => {
                out.push_str("<uuid>");
                index += length;
            }
            None => {
                out.push(chars[index]);
                index += 1;
            }
        }
    }
    out
}

fn uuid_length(chars: &[char]) -> Option<usize> {
    const GROUPS: [usize; 5] = [8, 4, 4, 4, 12];
    let mut index = 0;
    for (position, size) in GROUPS.iter().enumerate() {
        for _ in 0..*size {
            if !chars.get(index)?.is_ascii_hexdigit() {
                return None;
            }
            index += 1;
        }
        if position + 1 < GROUPS.len() {
            if *chars.get(index)? != '-' {
                return None;
            }
            index += 1;
        }
    }
    Some(index)
}

fn replace_dates(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    while index < chars.len() {
        if let Some(length) = date_length(&chars[index..]) {
            let is_datetime = chars[index + 10..index + length]
                .iter()
                .any(|ch| *ch == 'T' || *ch == ':');
            out.push_str(if is_datetime { "<datetime>" } else { "<date>" });
            index += length;
            continue;
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

/// Kenali `YYYY-MM-DD` (dengan atau tanpa jam `Thh:mm:ss+00:00`).
fn date_length(chars: &[char]) -> Option<usize> {
    let mut index = digits_index(chars, 0, 4)?;
    if *chars.get(index)? != '-' {
        return None;
    }
    index = digits_index(chars, index + 1, 2)?;
    if *chars.get(index)? != '-' {
        return None;
    }
    index = digits_index(chars, index + 1, 2)?;
    if chars.get(index) == Some(&'T') {
        let mut tail = index + 1;
        while let Some(ch) = chars.get(tail) {
            if ch.is_ascii_digit() || matches!(ch, ':' | '+' | '-' | 'Z' | '.') {
                tail += 1;
            } else {
                break;
            }
        }
        if tail > index + 1 {
            index = tail;
        }
    }
    Some(index)
}

fn digits_index(chars: &[char], start: usize, count: usize) -> Option<usize> {
    for offset in 0..count {
        if !chars.get(start + offset)?.is_ascii_digit() {
            return None;
        }
    }
    Some(start + count)
}

fn collapse_quotes(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '"' {
            if let Some(offset) = chars[index + 1..]
                .iter()
                .take(120)
                .position(|ch| *ch == '"')
            {
                out.push_str("<str>");
                index += offset + 2;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn collapse_numbers(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            index += 1;
            continue;
        }
        if ch.is_ascii_digit() {
            let start = index;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            if index - start >= 6 {
                out.push_str("<n>");
            } else {
                for position in start..index {
                    out.push(chars[position]);
                }
            }
            continue;
        }
        out.push(ch);
        index += 1;
    }
    out.trim().to_owned()
}

fn iso_day_number(ts: &str) -> Option<i64> {
    let date = ts.trim();
    if date.len() < 10 {
        return None;
    }
    let mut parts = date[..10].split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    Some(civil_day_number(year, month, day))
}

fn today_day_number() -> i64 {
    let (year, month, day, ..) = audit::local_parts();
    civil_day_number(i64::from(year), i64::from(month), i64::from(day))
}

/// Nomor hari sejak epoch dari tanggal sipil (algoritma Howard Hinnant).
fn civil_day_number(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_shifted = (month + 9) % 12;
    let day_of_year = (153 * month_shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Dugaan penyebab + saran singkat berdasarkan pola pesan galat SATUSEHAT/SIMRS.
fn classify(pattern: &str, example: &str, http: Option<i64>) -> (&'static str, &'static str) {
    let pattern = pattern.to_lowercase();
    let example = example.to_lowercase();
    let has = |needle: &str| pattern.contains(needle) || example.contains(needle);

    if http == Some(429) || has("rate limit") || has("quota") || has("http 429") {
        return (
            "rate_limit_satusehat",
            "Kuota/rate limit SATUSEHAT penuh sementara; worker retry otomatis (backoff 60s). Jalankan ulang nanti.",
        );
    }
    if has("encounter satusehat belum tersedia") || has("belum tersedia untuk regno") {
        return (
            "encounter_belum_ada",
            "Encounter belum terkirim: buat/kirim dulu (pacs:sync-e-resume --create-encounter) atau minta SIMRS kirim kunjungan.",
        );
    }
    if has("ihs id tidak ditemukan") {
        return (
            "patient_ihs_tidak_ada",
            "Patient IHS belum ada di SATUSEHAT: kirim Patient dulu (cek NIK/Dukcapil), lalu sync ulang.",
        );
    }
    if has("nama_lengkap tidak sesuai") {
        return (
            "dukcapil_nama_tidak_sesuai",
            "Nama pasien di SIMRS beda dengan Dukcapil: perbaiki nama di SIMRS (galat permanen, jangan retry otomatis).",
        );
    }
    if has("nik") && (has("tidak valid") || has("invalid") || has("tidak ditemukan")) {
        return (
            "nik_tidak_valid",
            "NIK pasien ditolak Dukcapil/MPI: perbaiki NIK di SIMRS lalu sync ulang.",
        );
    }
    if has("tidak ditemukan di mpi") || has("mpi satu sehat") {
        return (
            "patient_mpi_tidak_ada",
            "Pasien tidak ada di MPI SATUSEHAT: cek NIK/data demografi lalu kirim Patient.",
        );
    }
    if has("icd") && has("kosong") {
        return (
            "diagnosa_kosong",
            "Diagnosa ICD-10 E-Resume kosong: isi di SIMRS (Encounter finished wajib punya diagnosa).",
        );
    }
    if has("kode kfa") {
        return (
            "kfa_belum_map",
            "Obat belum terpetakan ke KFA: petakan di dashboard (tab Medication/KFA) lalu sync ulang.",
        );
    }
    if has("duplicate") {
        return (
            "duplikat_satusehat",
            "Resource sudah ada di SATUSEHAT: jalankan mode duplicate (--retry-duplicates) atau abaikan.",
        );
    }
    if has("invalid access token") || has("autentikasi api satusehat gagal") {
        return (
            "token_satusehat",
            "Token OAuth SATUSEHAT ditolak/kedaluwarsa: cek credential atau retry (sering sementara).",
        );
    }
    if has("belum dipetakan ke kode loinc") {
        return (
            "loinc_belum_map",
            "Nama pemeriksaan belum dipetakan ke LOINC: tambah di data/radiologi-loinc-map.json lalu pacs:sync-radiologi.",
        );
    }
    if has("transaksi radiologi simrs tidak ditemukan") {
        return (
            "transaksi_radiologi_kosong",
            "Transaksi radiologi SIMRS tidak ada untuk RM/tanggal itu: cek menu transaksi radiologi SIMRS.",
        );
    }
    if has("invalid date time") || has("invalid date") {
        return (
            "format_tanggal_salah",
            "SATUSEHAT butuh format YYYY-MM-DDThh:mm:ss+00:00; periksa tanggal order/registrasi sumber.",
        );
    }
    if has("must match the request target") {
        return (
            "put_id_tidak_cocok",
            "Payload PUT harus menyertakan id yang sama dengan URL target (bug mapping payload).",
        );
    }
    if has("consent or privacy") {
        return (
            "consent_privacy",
            "Ditolak aturan consent/privacy SATUSEHAT untuk pasien ini.",
        );
    }
    if has("unexpected internal error") || has("internal error") {
        return (
            "satusehat_error_internal",
            "Error internal SATUSEHAT (5xx): retry berkala.",
        );
    }
    if http == Some(401) {
        return (
            "unauthorized",
            "Kredensial/token ditolak SATUSEHAT (401): cek client id/secret atau retry.",
        );
    }
    if http.map(|code| code >= 500).unwrap_or(false) {
        return (
            "satusehat_error_server",
            "Server SATUSEHAT sedang bermasalah (5xx): retry berkala.",
        );
    }
    ("lain", "")
}

#[cfg(test)]
mod tests {
    use super::{civil_day_number, classify, collapse_numbers, collapse_quotes, is_satusehat_event, normalize_message, replace_dates, replace_uuids};

    #[test]
    fn satusehat_event_prefixes_are_recognized() {
        assert!(is_satusehat_event("satusehat.send"));
        assert!(is_satusehat_event("e_resume.auto_sync"));
        assert!(is_satusehat_event("radiologi.auto_sync"));
        assert!(!is_satusehat_event("request"));
        assert!(!is_satusehat_event("auth.login"));
    }

    #[test]
    fn message_normalization_groups_similar_errors() {
        let first = normalize_message(
            "Encounter SATUSEHAT belum tersedia untuk Regno A261111125 (No. RM A052168). Pastikan kunjungan sudah berstatus \"Terkirim\".",
        );
        let second = normalize_message(
            "Encounter SATUSEHAT belum tersedia untuk Regno A261299999 (No. RM A050000). Pastikan kunjungan sudah berstatus \"Terkirim\".",
        );
        assert_eq!(first, second);
        assert!(first.contains("Regno A<n>"));
        assert!(!first.contains("A261111125"));

        let uuid = normalize_message("Composition e771322c-d5d3-4ef9-8706-f1cd4d39bdf4 gagal");
        assert_eq!(uuid, "Composition <uuid> gagal");

        let quoted = normalize_message("Kode KFA obat \"KUMORIN CAPS\" belum bisa ditentukan otomatis");
        assert!(!quoted.contains('"'));
        assert!(quoted.contains("<str>"));
    }

    #[test]
    fn numbers_dates_and_uuids_are_collapsed() {
        assert_eq!(collapse_numbers("HTTP 429 pada 123456"), "HTTP 429 pada <n>");
        assert_eq!(
            replace_dates("Invalid date time 2026-12-16 (RuleNumber: 10360)"),
            "Invalid date time <date> (RuleNumber: 10360)"
        );
        assert_eq!(
            replace_dates("2026-12-16T10:11:12+07:00"),
            "<datetime>"
        );
        assert_eq!(
            replace_uuids("id 84b6f1de-65bd-4f6f-a4c1-6e90bbe2a1f0 ok"),
            "id <uuid> ok"
        );
        assert_eq!(
            collapse_quotes("{\"a\":\"b\"}"),
            "{<str>:<str>}"
        );
    }

    #[test]
    fn error_classification_covers_common_causes() {
        assert_eq!(
            classify("", "SATUSEHAT HTTP 429: Rate limit quota violation", Some(429)).0,
            "rate_limit_satusehat"
        );
        assert_eq!(
            classify(
                "Encounter SATUSEHAT belum tersedia untuk Regno A<n>",
                "",
                None
            )
            .0,
            "encounter_belum_ada"
        );
        assert_eq!(
            classify("Pemeriksaan <str> belum dipetakan ke kode LOINC.", "", None).0,
            "loinc_belum_map"
        );
        assert_eq!(classify("galat aneh", "galat aneh", Some(400)).0, "lain");
    }

    #[test]
    fn civil_day_numbers_are_contiguous() {
        let today = civil_day_number(2026, 12, 17);
        assert_eq!(today - civil_day_number(2026, 12, 16), 1);
        assert_eq!(today - civil_day_number(2026, 11, 17), 30);
    }
}
