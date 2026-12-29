use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::pacs::satusehat::subtract_days;

/// Rentang `YYYY-MM-DD` untuk `days` hari terakhir (termasuk hari ini), dari `(tahun, bulan, tanggal)`.
pub fn last_days_window(days: u32, today: (i32, u32, u32)) -> (String, String) {
    let (year, month, day) = today;
    let (fy, fm, fd) = subtract_days(year, month, day, days.saturating_sub(1));
    (
        format!("{fy:04}-{fm:02}-{fd:02}"),
        format!("{year:04}-{month:02}-{day:02}"),
    )
}

/// Apakah tanggal `YYYY-MM-DD...` berada dalam rentang `[from, to]`.
pub fn date_in_window(value: &str, from: &str, to: &str) -> bool {
    let date = value.trim().get(0..10).unwrap_or("").trim();
    if date.is_empty() {
        return false;
    }
    date >= from && date <= to
}

/// Apakah entri `satusehat-sent.json` (`sent`) berada dalam rentang: `study_date` (`YYYYMMDD`)
/// bila ada, fallback tanggal `sent_at` (ISO).
pub fn sent_study_in_window(entry: &Value, from: &str, to: &str) -> bool {
    let study_date = entry
        .get("study_date")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if study_date.len() == 8 && study_date.chars().all(|ch| ch.is_ascii_digit()) {
        let ymd = format!(
            "{}-{}-{}",
            &study_date[0..4],
            &study_date[4..6],
            &study_date[6..8]
        );
        return ymd.as_str() >= from && ymd.as_str() <= to;
    }
    let sent_at = entry.get("sent_at").and_then(Value::as_str).unwrap_or("");
    date_in_window(sent_at, from, to)
}

/// Hitung (terkirim, gagal, menunggu) dari status `satusehat_sync_status` record.
pub fn status_counts(items: &[Value]) -> (u64, u64, u64) {
    let mut sent = 0u64;
    let mut failed = 0u64;
    for row in items {
        match row
            .get("satusehat_sync_status")
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "synced" => sent += 1,
            "error" => failed += 1,
            _ => {}
        }
    }
    let total = items.len() as u64;
    (sent, failed, total.saturating_sub(sent + failed))
}

/// Hitung status resource obat (`Medication`/`MedicationRequest`/`MedicationDispense`/
/// `MedicationStatement`): terkirim bila ID SATUSEHAT terisi.
pub fn medication_resource_counts(records: &[Value], id_field: &str, source: &str) -> (u64, u64, u64) {
    let mut sent = 0u64;
    let mut failed = 0u64;
    let mut waiting = 0u64;
    for row in records {
        let is_statement = row.get("source").and_then(Value::as_str).unwrap_or("") == "rm_digital";
        if (source == "rm_digital") != is_statement {
            continue;
        }
        let has_id = row
            .get(id_field)
            .and_then(Value::as_str)
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        let status = row
            .get("satusehat_sync_status")
            .and_then(Value::as_str)
            .unwrap_or("pending");
        if has_id {
            sent += 1;
        } else if status == "error" {
            failed += 1;
        } else {
            waiting += 1;
        }
    }
    (sent, failed, waiting)
}

/// Hitung status resource tambahan E-Resume (AllergyIntolerance, ClinicalImpression, dst).
pub fn eresume_extra_counts(items: &[Value]) -> (u64, u64, u64) {
    let mut sent = 0u64;
    let mut failed = 0u64;
    let mut waiting = 0u64;
    for row in items {
        let status = row
            .get("satusehat_extra_status")
            .and_then(Value::as_str)
            .unwrap_or("");
        let has_any = [
            "satusehat_clinical_impression_id",
            "satusehat_careplan_id",
            "satusehat_questionnaire_response_id",
        ]
        .iter()
        .any(|key| {
            row.get(*key)
                .and_then(Value::as_str)
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false)
        }) || ["satusehat_allergy_ids", "satusehat_procedure_ids", "satusehat_observation_ids"]
            .iter()
            .any(|key| {
                row.get(*key)
                    .and_then(Value::as_array)
                    .map(|items| !items.is_empty())
                    .unwrap_or(false)
            });
        if status == "synced" || has_any {
            sent += 1;
        } else if status == "error" {
            failed += 1;
        } else {
            waiting += 1;
        }
    }
    (sent, failed, waiting)
}

/// Persentase 1 desimal dari `part / total` (basis total data, termasuk yang menunggu).
pub fn percent(part: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    ((part as f64) * 1000.0 / total as f64).round() / 10.0
}

/// Nilai jumlah + persentase (basis total) yang dipakai bersama baris resource & penjamin.
pub fn count_fields(sent: u64, failed: u64, waiting: u64) -> serde_json::Map<String, Value> {
    let total = sent + failed + waiting;
    let mut map = serde_json::Map::new();
    map.insert("sent".to_owned(), json!(sent));
    map.insert("failed".to_owned(), json!(failed));
    map.insert("waiting".to_owned(), json!(waiting));
    map.insert("total".to_owned(), json!(total));
    map.insert("sent_pct".to_owned(), json!(percent(sent, total)));
    map.insert("failed_pct".to_owned(), json!(percent(failed, total)));
    map.insert("waiting_pct".to_owned(), json!(percent(waiting, total)));
    map
}

/// Satu baris resource ringkasan/laporan (jumlah + persentase).
pub fn resource_row(
    key: &str,
    label: &str,
    sent: u64,
    failed: u64,
    waiting: u64,
    note: &str,
) -> Value {
    let mut map = count_fields(sent, failed, waiting);
    map.insert("key".to_owned(), json!(key));
    map.insert("label".to_owned(), json!(label));
    map.insert("note".to_owned(), json!(note));
    Value::Object(map)
}

/// Kelompokkan record per penjamin/eselon (`field` = `eselon`/`penjamin`) + persentase.
/// Nama kosong menjadi `(Tidak diisi)`; urut total terbesar lalu nama.
pub fn penjamin_breakdown(items: &[Value], field: &str) -> Vec<Value> {
    let mut groups: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    for row in items {
        let raw = row
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = if raw.is_empty() {
            "(Tidak diisi)".to_owned()
        } else {
            raw.to_uppercase()
        };
        let entry = groups.entry(name).or_insert((0, 0, 0));
        match row
            .get("satusehat_sync_status")
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "synced" => entry.0 += 1,
            "error" => entry.1 += 1,
            _ => entry.2 += 1,
        }
    }
    let mut rows: Vec<Value> = groups
        .into_iter()
        .map(|(penjamin, (sent, failed, waiting))| {
            let mut map = count_fields(sent, failed, waiting);
            map.insert("penjamin".to_owned(), json!(penjamin));
            Value::Object(map)
        })
        .collect();
    rows.sort_by(|a, b| {
        let total_a = a.get("total").and_then(Value::as_u64).unwrap_or(0);
        let total_b = b.get("total").and_then(Value::as_u64).unwrap_or(0);
        total_b.cmp(&total_a).then_with(|| {
            a.get("penjamin")
                .and_then(Value::as_str)
                .unwrap_or("")
                .cmp(b.get("penjamin").and_then(Value::as_str).unwrap_or(""))
        })
    });
    rows
}

/// Bagian laporan per penjamin untuk satu sumber data.
pub fn penjamin_section(key: &str, label: &str, field: &str, items: &[Value]) -> Value {
    json!({
        "key": key,
        "label": label,
        "field": field,
        "items": penjamin_breakdown(items, field),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_uses_total_basis_with_one_decimal() {
        assert_eq!(percent(0, 0), 0.0);
        assert_eq!(percent(1, 3), 33.3);
        assert_eq!(percent(423, 1319), 32.1);
        assert_eq!(percent(2, 2), 100.0);
    }

    #[test]
    fn last_days_window_spans_inclusive_days() {
        assert_eq!(
            last_days_window(30, (2026, 12, 29)),
            ("2026-11-30".to_owned(), "2026-12-29".to_owned())
        );
        assert_eq!(
            last_days_window(1, (2026, 3, 1)),
            ("2026-03-01".to_owned(), "2026-03-01".to_owned())
        );
        assert_eq!(
            last_days_window(2, (2024, 3, 1)),
            ("2024-02-29".to_owned(), "2024-03-01".to_owned())
        );
    }

    #[test]
    fn date_in_window_compares_ymd_prefix() {
        assert!(date_in_window("2026-11-30", "2026-11-30", "2026-12-29"));
        assert!(date_in_window("2026-12-01T08:00:00+07:00", "2026-11-30", "2026-12-29"));
        assert!(!date_in_window("2026-11-29", "2026-11-30", "2026-12-29"));
        assert!(!date_in_window("2026-12-30", "2026-11-30", "2026-12-29"));
        assert!(!date_in_window("", "2026-11-30", "2026-12-29"));
    }

    #[test]
    fn sent_study_uses_study_date_then_sent_at() {
        let entry = json!({ "study_date": "20261205", "sent_at": "2026-12-20T10:00:00+07:00" });
        assert!(sent_study_in_window(&entry, "2026-11-30", "2026-12-29"));
        assert!(!sent_study_in_window(&entry, "2026-12-06", "2026-12-29"));
        let fallback = json!({ "study_date": "", "sent_at": "2026-12-20T10:00:00+07:00" });
        assert!(sent_study_in_window(&fallback, "2026-11-30", "2026-12-29"));
        assert!(!sent_study_in_window(&fallback, "2026-12-21", "2026-12-29"));
    }

    #[test]
    fn penjamin_breakdown_groups_eselon_with_percent() {
        let items = vec![
            json!({ "eselon": "BPJS KESEHATAN", "satusehat_sync_status": "synced" }),
            json!({ "eselon": "bpjs kesehatan ", "satusehat_sync_status": "error" }),
            json!({ "eselon": "PIII CASH", "satusehat_sync_status": "pending" }),
            json!({ "eselon": "", "satusehat_sync_status": "pending" }),
        ];
        let rows = penjamin_breakdown(&items, "eselon");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["penjamin"], "BPJS KESEHATAN");
        assert_eq!(rows[0]["total"], 2);
        assert_eq!(rows[0]["sent"], 1);
        assert_eq!(rows[0]["failed"], 1);
        assert_eq!(rows[0]["sent_pct"], 50.0);
        assert_eq!(rows[0]["failed_pct"], 50.0);
        assert_eq!(rows[1]["penjamin"], "(Tidak diisi)");
        assert_eq!(rows[1]["waiting_pct"], 100.0);
        assert_eq!(rows[2]["penjamin"], "PIII CASH");
    }

    #[test]
    fn resource_counts_ignore_waiting_status() {
        let items = vec![
            json!({ "satusehat_sync_status": "synced" }),
            json!({ "satusehat_sync_status": "error" }),
            json!({ "satusehat_sync_status": "pending" }),
            json!({ "satusehat_sync_status": "waiting_kfa" }),
        ];
        assert_eq!(status_counts(&items), (1, 1, 2));
    }

    #[test]
    fn eresume_extra_sent_when_any_id_present() {
        let items = vec![
            json!({ "satusehat_extra_status": "synced" }),
            json!({ "satusehat_extra_status": "", "satusehat_allergy_ids": ["abc"] }),
            json!({ "satusehat_extra_status": "error" }),
            json!({ "satusehat_extra_status": "" }),
        ];
        assert_eq!(eresume_extra_counts(&items), (2, 1, 1));
    }
}
