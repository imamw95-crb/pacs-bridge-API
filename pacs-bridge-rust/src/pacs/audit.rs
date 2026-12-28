use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::pacs::paths;

const MAX_BYTES: u64 = 5_242_880;
const TAIL_BYTES: u64 = 524_288;

/// Siapa yang melakukan aksi (sesi login / API key / belum login).
#[derive(Debug, Clone, Default)]
pub struct Actor {
    pub via: String,
    pub user: Option<String>,
    pub role: Option<String>,
    pub ip: Option<String>,
}

impl Actor {
    pub fn anonymous(ip: Option<String>) -> Self {
        Self {
            via: "none".to_owned(),
            user: None,
            role: None,
            ip,
        }
    }

    pub fn label(&self) -> String {
        if self.via == "session" {
            return format!(
                "session:{}",
                self.user.clone().unwrap_or_else(|| "-".to_owned())
            );
        }

        self.via.clone()
    }
}

/// Audit log JSON Lines di `data/audit.log` (rotasi ke `audit.log.1` bila > 5 MB).
pub fn event(actor: &Actor, event: &str, data: Option<&Map<String, Value>>) {
    let mut entry = Map::new();
    entry.insert("event".to_owned(), Value::String(event.to_owned()));
    if let Some(data) = data {
        for (key, value) in data {
            entry.insert(key.clone(), value.clone());
        }
    }

    write(&actor_context(actor, entry));
}

pub fn request(
    actor: &Actor,
    method: &str,
    path: &str,
    status: u16,
    duration_ms: u128,
    query: &str,
    accession: Option<&str>,
) {
    let mut entry = Map::new();
    entry.insert("event".to_owned(), Value::String("request".to_owned()));
    entry.insert("method".to_owned(), Value::String(method.to_owned()));
    entry.insert("path".to_owned(), Value::String(path.to_owned()));
    entry.insert("status".to_owned(), Value::from(status));
    entry.insert("duration_ms".to_owned(), Value::from(duration_ms as u64));
    if !query.is_empty() {
        entry.insert("query".to_owned(), Value::String(query.to_owned()));
    }
    if let Some(accession) = accession.filter(|value| !value.is_empty()) {
        entry.insert("accession".to_owned(), Value::String(accession.to_owned()));
    }

    write(&actor_context(actor, entry));
}

fn actor_context(actor: &Actor, entry: Map<String, Value>) -> Map<String, Value> {
    let mut row = Map::new();
    row.insert("ts".to_owned(), Value::String(now_rfc3339()));
    row.insert("auth".to_owned(), Value::String(actor.via.clone()));
    row.insert(
        "user".to_owned(),
        actor.user.clone().map(Value::String).unwrap_or(Value::Null),
    );
    row.insert(
        "role".to_owned(),
        actor.role.clone().map(Value::String).unwrap_or(Value::Null),
    );
    row.insert(
        "ip".to_owned(),
        actor.ip.clone().map(Value::String).unwrap_or(Value::Null),
    );
    for (key, value) in entry {
        row.insert(key, value);
    }

    row
}

fn write(entry: &Map<String, Value>) {
    let path = paths::audit_file();
    paths::ensure_parent(&path);

    if let Ok(metadata) = fs::metadata(&path)
        && metadata.len() > MAX_BYTES
    {
        let _ = fs::rename(&path, path.with_extension("log.1"));
    }

    let Ok(json) = serde_json::to_string(&Value::Object(entry.clone())) else {
        return;
    };

    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{json}");
    }
}

/// Entri terakhir (urut lama → baru) dengan filter opsional.
pub fn tail(limit: usize, filters: &[(String, String)]) -> Vec<Value> {
    let path = paths::audit_file();
    let Ok(file) = fs::File::open(&path) else {
        return Vec::new();
    };

    let mut reader = std::io::BufReader::new(file);
    let size = reader.get_ref().metadata().map(|m| m.len()).unwrap_or(0);
    if size > TAIL_BYTES {
        let _ = reader.seek(SeekFrom::End(-(TAIL_BYTES as i64)));
    }

    let mut content = String::new();
    let _ = reader.read_to_string(&mut content);

    let mut lines: Vec<&str> = content.lines().collect();
    if size > TAIL_BYTES {
        // Baris pertama bisa terpotong saat mulai dari tengah file.
        lines.remove(0);
    }

    let mut rows: Vec<Value> = Vec::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() || !line.starts_with('{') {
            continue;
        }
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(object) = row.as_object() else {
            continue;
        };

        let matches = filters.iter().all(|(key, value)| {
            if value.is_empty() {
                return true;
            }
            match object.get(key) {
                Some(found) => scalar_text(found) == *value,
                None => false,
            }
        });
        if matches {
            rows.push(row);
        }
    }

    if limit > 0 && rows.len() > limit {
        rows = rows.split_off(rows.len() - limit);
    }

    rows
}

/// Riwayat event satu accession (urut lama → baru).
pub fn history(accession: &str, limit: usize) -> Vec<Value> {
    let rows = tail(limit, &[("accession".to_owned(), accession.to_owned())]);
    let mut rows = rows;
    rows.reverse();

    rows
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

pub fn now_rfc3339() -> String {
    chrono_like_now()
}

/// Format waktu lokal `YYYY-MM-DDTHH:MM:SS±HH:MM` tanpa menambah dependency `chrono`.
fn chrono_like_now() -> String {
    rfc3339_from_unix(unix_seconds())
}

/// Format epoch detik menjadi `YYYY-MM-DDTHH:MM:SS±HH:MM` (waktu lokal, offset TZ aplikasi).
/// `0`/negatif = string kosong.
pub fn rfc3339_from_unix(seconds: i64) -> String {
    if seconds <= 0 {
        return String::new();
    }
    let offset = tz_offset_seconds();
    let local = seconds + offset;
    let (year, month, day, hour, minute, second) = civil_from_unix(local);
    let sign = if offset < 0 { '-' } else { '+' };
    let offset_abs = offset.abs();
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{:02}:{:02}",
        offset_abs / 3600,
        (offset_abs % 3600) / 60
    )
}

pub fn local_parts() -> (i32, u32, u32, u32, u32, u32) {
    use std::time::{SystemTime, UNIX_EPOCH};

    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let local = seconds + tz_offset_seconds();

    civil_from_unix(local)
}

pub fn unix_seconds() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};

    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn tz_offset_seconds() -> i64 {
    // Zona waktu Asia/Jakarta (WIB, UTC+7) adalah default aplikasi; bisa dioverride lewat env.
    match std::env::var("PACS_TIMEZONE").as_deref() {
        Ok("UTC") => 0,
        Ok("Asia/Makassar") | Ok("Asia/Singapore") => 8 * 3600,
        Ok("Asia/Jayapura") => 9 * 3600,
        _ => 7 * 3600,
    }
}

fn civil_from_unix(seconds: i64) -> (i32, u32, u32, u32, u32, u32) {
    let days = seconds.div_euclid(86_400);
    let remainder = seconds.rem_euclid(86_400);
    let hour = (remainder / 3600) as u32;
    let minute = ((remainder % 3600) / 60) as u32;
    let second = (remainder % 60) as u32;

    // Algoritma days-from-civil terbalik (Howard Hinnant).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { year + 1 } else { year } as i32;

    (year, month, day, hour, minute, second)
}

pub fn log_path() -> PathBuf {
    paths::audit_file()
}
