use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::pacs::error::BridgeError;
use crate::pacs::paths;

pub const ROLE_ADMIN: &str = "admin";
pub const ROLE_OPERATOR: &str = "operator";
/// Perawat: hanya boleh membaca hasil USG (study dengan modalitas US).
pub const ROLE_PERAWAT: &str = "perawat";
pub const ROLES: [&str; 3] = [ROLE_ADMIN, ROLE_OPERATOR, ROLE_PERAWAT];

#[derive(Debug, Clone)]
pub struct UserRecord {
    pub username: String,
    pub role: String,
    pub password_hash: String,
}

#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub aet: String,
    pub modality: String,
    pub host: String,
    pub port: u16,
    pub station: String,
}

impl Device {
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "name": self.name,
            "aet": self.aet,
            "modality": self.modality,
            "host": self.host,
            "port": self.port,
            "station": self.station,
        })
    }
}

/// Pengaturan bridge yang bisa diubah dari dashboard (`data/settings.json`).
#[derive(Debug, Clone)]
pub struct Settings {
    pub path: PathBuf,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            path: paths::settings_file(),
        }
    }
}

impl Settings {
    pub fn all(&self) -> Map<String, Value> {
        crate::pacs::config::read_json_object(&self.path).unwrap_or_default()
    }

    /// Nilai yang aman ditampilkan ke UI (tanpa hash password / daftar user).
    pub fn public_values(&self) -> Map<String, Value> {
        let mut data = self.all();
        data.remove("admin_password_hash");
        data.remove("users");

        data.insert("admin_user".to_owned(), Value::String(self.admin_user()));
        data.insert(
            "has_password".to_owned(),
            Value::Bool(self.has_any_password()),
        );

        let has_api_key = data
            .get("api_key")
            .and_then(|value| value.as_str())
            .map(|key| !key.is_empty())
            .unwrap_or(false);
        data.insert("has_api_key".to_owned(), Value::Bool(has_api_key));
        if has_api_key && let Some(key) = data.get("api_key").and_then(|value| value.as_str()) {
            data.insert("api_key".to_owned(), Value::String(mask_key(key)));
        }

        let has_callback_url = data
            .get("callback_url")
            .and_then(|value| value.as_str())
            .map(|url| !url.is_empty())
            .unwrap_or(false);
        data.insert("has_callback_url".to_owned(), Value::Bool(has_callback_url));

        let has_callback_key = data
            .get("callback_key")
            .and_then(|value| value.as_str())
            .map(|key| !key.is_empty())
            .unwrap_or(false);
        data.insert("has_callback_key".to_owned(), Value::Bool(has_callback_key));
        if has_callback_key
            && let Some(key) = data.get("callback_key").and_then(|value| value.as_str())
        {
            data.insert("callback_key".to_owned(), Value::String(mask_key(key)));
        }

        let has_simrs_password = data
            .get("simrs_password")
            .and_then(|value| value.as_str())
            .map(|key| !key.is_empty())
            .unwrap_or(false);
        data.insert(
            "has_simrs_password".to_owned(),
            Value::Bool(has_simrs_password),
        );
        if has_simrs_password
            && let Some(password) = data.get("simrs_password").and_then(|value| value.as_str())
        {
            data.insert(
                "simrs_password".to_owned(),
                Value::String(mask_key(password)),
            );
        } else {
            data.remove("simrs_password");
        }

        let has_satusehat_secret = data
            .get("satusehat_client_secret")
            .and_then(|value| value.as_str())
            .map(|value| !value.is_empty())
            .unwrap_or(false);
        data.insert(
            "has_satusehat_client_secret".to_owned(),
            Value::Bool(has_satusehat_secret),
        );
        if has_satusehat_secret
            && let Some(secret) = data
                .get("satusehat_client_secret")
                .and_then(|value| value.as_str())
        {
            data.insert(
                "satusehat_client_secret".to_owned(),
                Value::String(mask_key(secret)),
            );
        } else {
            data.remove("satusehat_client_secret");
        }

        data
    }

    /// AET stasiun yang boleh dilihat peran `perawat` (kosong = semua hasil USG).
    /// Dicocokkan dengan metadata Orthanc `RemoteAET` (AET pengirim C-STORE).
    pub fn perawat_aet(&self) -> String {
        self.all()
            .get("perawat_aet")
            .and_then(|value| value.as_str())
            .map(|value| value.trim().to_uppercase())
            .unwrap_or_default()
    }

    /// (AET, StationName) pembatas peran perawat; keduanya kosong = tidak dibatasi.
    pub fn perawat_scope(&self) -> (String, String) {
        (self.perawat_aet(), self.perawat_station())
    }

    /// StationName DICOM alat khusus peran `perawat` (kosong = tidak dibatasi).
    /// Menangkap study lama yang dikirim sebelum AET alat diubah.
    pub fn perawat_station(&self) -> String {
        self.all()
            .get("perawat_station")
            .and_then(|value| value.as_str())
            .map(|value| value.trim().to_uppercase())
            .unwrap_or_default()
    }

    pub fn has_any_password(&self) -> bool {
        self.users()
            .iter()
            .any(|user| !user.password_hash.is_empty())
    }

    pub fn admin_user(&self) -> String {
        for user in self.users() {
            if user.role == ROLE_ADMIN {
                return user.username;
            }
        }

        match self.all().get("admin_user").and_then(|v| v.as_str()) {
            Some(name) if !name.is_empty() => name.to_owned(),
            _ => "admin".to_owned(),
        }
    }

    /// Daftar user (manager & operator); instalasi lama diturunkan dari admin_user/admin_password_hash.
    pub fn users(&self) -> Vec<UserRecord> {
        let data = self.all();
        let mut users = Vec::new();

        if let Some(rows) = data.get("users").and_then(|value| value.as_array()) {
            for row in rows {
                let Some(object) = row.as_object() else {
                    continue;
                };
                let username = object
                    .get("username")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if username.is_empty() {
                    continue;
                }
                users.push(UserRecord {
                    username,
                    role: normalize_role(object.get("role").and_then(|v| v.as_str()).unwrap_or("")),
                    password_hash: object
                        .get("password_hash")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned(),
                });
            }
        }

        if users.is_empty() {
            users.push(UserRecord {
                username: data
                    .get("admin_user")
                    .and_then(|v| v.as_str())
                    .filter(|name| !name.is_empty())
                    .unwrap_or("admin")
                    .to_owned(),
                role: ROLE_ADMIN.to_owned(),
                password_hash: data
                    .get("admin_password_hash")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned(),
            });
        }

        users
    }

    pub fn find_user(&self, username: &str) -> Option<UserRecord> {
        self.users()
            .into_iter()
            .find(|user| user.username.eq_ignore_ascii_case(username))
    }

    pub fn verify_credentials(&self, username: &str, password: &str) -> bool {
        let Some(user) = self.find_user(username) else {
            return false;
        };

        if !user.password_hash.is_empty() {
            return verify_password(password, &user.password_hash);
        }

        // Default pertama kali: admin / admin
        password == "admin"
    }

    pub fn role_of(&self, username: &str) -> String {
        self.find_user(username)
            .map(|user| user.role)
            .unwrap_or_else(|| ROLE_OPERATOR.to_owned())
    }

    pub fn count_admins(&self) -> usize {
        self.users()
            .iter()
            .filter(|user| user.role == ROLE_ADMIN)
            .count()
    }

    pub fn set_user_password(&self, username: &str, password: &str) -> Result<(), BridgeError> {
        let Some(user) = self.find_user(username) else {
            return Err(BridgeError::validation(format!(
                "User tidak ditemukan: {username}"
            )));
        };

        let hash = hash_password(password)?;
        let users = self.replace_user(&user.username, &[("password_hash", Value::String(hash))]);

        self.put_users(&users)
    }

    pub fn add_user(&self, username: &str, password: &str, role: &str) -> Result<(), BridgeError> {
        let username = username.trim();
        if !is_valid_username(username) {
            return Err(BridgeError::validation(
                "Username tidak valid (3-32 karakter: huruf, angka, . _ -)",
            ));
        }
        if password.len() < 4 {
            return Err(BridgeError::validation("Password minimal 4 karakter"));
        }
        if self.find_user(username).is_some() {
            return Err(BridgeError::validation(format!(
                "Username sudah dipakai: {username}"
            )));
        }

        let role = role.trim().to_lowercase();
        if !ROLES.contains(&role.as_str()) {
            return Err(BridgeError::validation(
                "Peran harus \"admin\" (manager), \"operator\", atau \"perawat\" (hasil USG)",
            ));
        }

        let mut users = self.users();
        users.push(UserRecord {
            username: username.to_owned(),
            role: role.clone(),
            password_hash: hash_password(password)?,
        });

        self.put_users(&users)
    }

    pub fn update_user(
        &self,
        username: &str,
        role: Option<&str>,
        password: Option<&str>,
    ) -> Result<(), BridgeError> {
        let Some(user) = self.find_user(username) else {
            return Err(BridgeError::validation(format!(
                "User tidak ditemukan: {username}"
            )));
        };

        let mut changes: Vec<(&str, Value)> = Vec::new();

        if let Some(role) = role.filter(|value| !value.trim().is_empty()) {
            let new_role = role.trim().to_lowercase();
            if !ROLES.contains(&new_role.as_str()) {
                return Err(BridgeError::validation(
                    "Peran harus \"admin\" (manager), \"operator\", atau \"perawat\" (hasil USG)",
                ));
            }
            if user.role == ROLE_ADMIN && new_role != ROLE_ADMIN && self.count_admins() <= 1 {
                return Err(BridgeError::validation(
                    "Tidak bisa menurunkan peran manager terakhir",
                ));
            }
            changes.push(("role", Value::String(new_role)));
        }

        if let Some(password) = password.filter(|value| !value.is_empty()) {
            if password.len() < 4 {
                return Err(BridgeError::validation("Password minimal 4 karakter"));
            }
            changes.push(("password_hash", Value::String(hash_password(password)?)));
        }

        if changes.is_empty() {
            return Ok(());
        }

        let users = self.replace_user(&user.username, &changes);

        self.put_users(&users)
    }

    pub fn delete_user(&self, username: &str) -> Result<(), BridgeError> {
        let Some(user) = self.find_user(username) else {
            return Err(BridgeError::validation(format!(
                "User tidak ditemukan: {username}"
            )));
        };
        if user.role == ROLE_ADMIN && self.count_admins() <= 1 {
            return Err(BridgeError::validation(
                "Tidak bisa menghapus manager terakhir",
            ));
        }

        let users: Vec<UserRecord> = self
            .users()
            .into_iter()
            .filter(|row| !row.username.eq_ignore_ascii_case(&user.username))
            .collect();

        self.put_users(&users)
    }

    fn replace_user(&self, username: &str, changes: &[(&str, Value)]) -> Vec<UserRecord> {
        self.users()
            .into_iter()
            .map(|mut row| {
                if row.username.eq_ignore_ascii_case(username) {
                    for (key, value) in changes {
                        match *key {
                            "role" => row.role = value.as_str().unwrap_or("").to_owned(),
                            "password_hash" => {
                                row.password_hash = value.as_str().unwrap_or("").to_owned()
                            }
                            _ => {}
                        }
                    }
                }
                row
            })
            .collect()
    }

    fn put_users(&self, users: &[UserRecord]) -> Result<(), BridgeError> {
        let mut data = self.all();
        let rows: Vec<Value> = users
            .iter()
            .map(|user| {
                serde_json::json!({
                    "username": user.username,
                    "role": user.role,
                    "password_hash": user.password_hash,
                })
            })
            .collect();
        data.insert("users".to_owned(), Value::Array(rows));
        data.remove("admin_user");
        data.remove("admin_password_hash");

        self.write(&data)
    }

    /// Simpan nilai; `null`/string kosong menghapus kunci.
    pub fn save(&self, values: &Map<String, Value>) -> Result<(), BridgeError> {
        let mut data = self.all();

        for (key, value) in values {
            let empty = match value {
                Value::Null => true,
                Value::String(text) => text.is_empty(),
                _ => false,
            };
            if empty {
                data.remove(key);
            } else {
                data.insert(key.clone(), value.clone());
            }
        }

        self.write(&data)
    }

    fn write(&self, data: &Map<String, Value>) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);

        let json = serde_json::to_string_pretty(&Value::Object(data.clone()))
            .map_err(|error| BridgeError::internal(format!("Gagal encode settings: {error}")))?;

        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis settings (cek izin folder data/)")
        })?;
        std::fs::rename(&tmp, &self.path)
            .map_err(|_| BridgeError::internal("Tidak bisa menyimpan settings"))
    }

    /// Validasi input `PUT /settings` dan kembalikan nilai yang sudah dinormalisasi.
    pub fn validate_bridge_settings(
        &self,
        input: &Map<String, Value>,
    ) -> Result<Map<String, Value>, BridgeError> {
        let mut clean = Map::new();

        let text_of = |key: &str| -> Option<String> {
            input.get(key).map(|value| match value {
                Value::String(text) => text.trim().to_owned(),
                Value::Null => String::new(),
                other => other.to_string(),
            })
        };

        for (key, uppercase) in [
            ("server_ip", false),
            ("called_aet", true),
            ("calling_aet", true),
            ("modality", true),
            ("client_ip", false),
        ] {
            let Some(value) = text_of(key) else {
                continue;
            };
            let valid = match key {
                "server_ip" => value.is_empty() || is_ipv4_like(&value),
                "client_ip" => value.is_empty() || is_ipv4_like(&value),
                _ => is_aet_like(&value),
            };
            if !valid {
                return Err(BridgeError::validation(format!(
                    "Nilai tidak valid untuk {key}: {value}"
                )));
            }
            clean.insert(
                key.to_owned(),
                Value::String(if uppercase {
                    value.to_uppercase()
                } else {
                    value
                }),
            );
        }

        for (key, min, max) in [
            ("http_port", 1, 65535),
            ("dicom_port", 1, 65535),
            ("timeout", 1, 300),
        ] {
            let Some(value) = input.get(key) else {
                continue;
            };
            let number = as_i64(value).unwrap_or(0);
            if number < min || number > max {
                return Err(BridgeError::validation(format!(
                    "Nilai {key} harus di antara {min}-{max}"
                )));
            }
            clean.insert(key.to_owned(), Value::from(number));
        }

        if let Some(value) = text_of("api_key") {
            clean.insert("api_key".to_owned(), Value::String(value));
        }

        if let Some(value) = text_of("callback_url") {
            if !value.is_empty() && !is_http_url(&value) {
                return Err(BridgeError::validation(
                    "callback_url harus URL http/https yang valid",
                ));
            }
            clean.insert("callback_url".to_owned(), Value::String(value));
        }

        if let Some(value) = text_of("callback_key") {
            if !value.is_empty() && value.len() < 8 {
                return Err(BridgeError::validation("callback_key minimal 8 karakter"));
            }
            clean.insert("callback_key".to_owned(), Value::String(value));
        }

        if let Some(value) = text_of("simrs_url") {
            let value = value.trim_end_matches('/').to_owned();
            if !value.is_empty() && !is_http_url(&value) {
                return Err(BridgeError::validation(
                    "simrs_url harus URL http/https yang valid",
                ));
            }
            clean.insert("simrs_url".to_owned(), Value::String(value));
        }
        if let Some(value) = text_of("simrs_user") {
            if value.chars().count() > 128 {
                return Err(BridgeError::validation("simrs_user maksimal 128 karakter"));
            }
            clean.insert("simrs_user".to_owned(), Value::String(value));
        }
        if let Some(value) = text_of("simrs_password") {
            if value.chars().count() > 256 {
                return Err(BridgeError::validation(
                    "simrs_password maksimal 256 karakter",
                ));
            }
            clean.insert("simrs_password".to_owned(), Value::String(value));
        }
        if let Some(value) = text_of("satusehat_client_id") {
            if value.chars().count() > 256 {
                return Err(BridgeError::validation(
                    "satusehat_client_id maksimal 256 karakter",
                ));
            }
            clean.insert("satusehat_client_id".to_owned(), Value::String(value));
        }
        if let Some(value) = text_of("satusehat_client_secret") {
            if value.chars().count() > 256 {
                return Err(BridgeError::validation(
                    "satusehat_client_secret maksimal 256 karakter",
                ));
            }
            clean.insert("satusehat_client_secret".to_owned(), Value::String(value));
        }
        if let Some(value) = text_of("satusehat_org_id") {
            if value.chars().count() > 64 {
                return Err(BridgeError::validation(
                    "satusehat_org_id maksimal 64 karakter",
                ));
            }
            clean.insert("satusehat_org_id".to_owned(), Value::String(value));
        }
        if let Some(value) = text_of("dcmrouter_aet") {
            let value = value.to_uppercase();
            if !value.is_empty() && !is_aet_like(&value) {
                return Err(BridgeError::validation(
                    "dcmrouter_aet harus AE Title (1-16 huruf/angka/_/-) atau kosong",
                ));
            }
            clean.insert("dcmrouter_aet".to_owned(), Value::String(value));
        }
        if let Some(value) = input.get("satusehat_days") {
            let number = as_i64(value).unwrap_or(0);
            if !(1..=30).contains(&number) {
                return Err(BridgeError::validation(
                    "Nilai satusehat_days harus di antara 1-30",
                ));
            }
            clean.insert("satusehat_days".to_owned(), Value::from(number));
        }
        if let Some(value) = input.get("satusehat_enabled") {
            clean.insert(
                "satusehat_enabled".to_owned(),
                Value::Bool(crate::pacs::config::is_truthy(value)),
            );
        }

        if let Some(value) = text_of("study_filter") {
            if !matches!(value.as_str(), "today" | "all") {
                return Err(BridgeError::validation("study_filter harus today atau all"));
            }
            clean.insert("study_filter".to_owned(), Value::String(value));
        }

        // Kosong = peran perawat melihat semua hasil USG (perilaku lama).
        if let Some(value) = text_of("perawat_aet") {
            if !value.is_empty() && !is_aet_like(&value) {
                return Err(BridgeError::validation(
                    "perawat_aet harus AE Title (1-16 huruf/angka/_/-) atau kosong",
                ));
            }
            clean.insert(
                "perawat_aet".to_owned(),
                Value::String(value.to_uppercase()),
            );
        }

        // StationName alat (0008,1010) untuk menangkap study lama sebelum AET diubah.
        if let Some(value) = text_of("perawat_station") {
            if value.chars().count() > 64 {
                return Err(BridgeError::validation(
                    "perawat_station maksimal 64 karakter",
                ));
            }
            clean.insert(
                "perawat_station".to_owned(),
                Value::String(value.to_uppercase()),
            );
        }

        if let Some(value) = input.get("auto_modality_tabs") {
            clean.insert(
                "auto_modality_tabs".to_owned(),
                Value::Bool(crate::pacs::config::is_truthy(value)),
            );
        }

        if let Some(value) = input.get("worklist_devices") {
            let devices = self.validate_devices(value)?;
            clean.insert("worklist_devices".to_owned(), devices);
        }

        if let Some(value) = input.get("ollama_enabled") {
            clean.insert(
                "ollama_enabled".to_owned(),
                Value::Bool(crate::pacs::config::is_truthy(value)),
            );
        }

        if let Some(value) = text_of("ollama_url") {
            let value = value.trim_end_matches('/').to_owned();
            if !value.is_empty() && !is_http_url(&value) {
                return Err(BridgeError::validation(
                    "ollama_url harus URL http/https yang valid",
                ));
            }
            clean.insert("ollama_url".to_owned(), Value::String(value));
        }

        if let Some(value) = text_of("ollama_model") {
            if !value.is_empty() && !is_ollama_model(&value) {
                return Err(BridgeError::validation("Nama model Ollama tidak valid"));
            }
            clean.insert("ollama_model".to_owned(), Value::String(value));
        }

        if let Some(value) = input.get("ollama_timeout") {
            let number = as_i64(value).unwrap_or(0);
            if !(5..=600).contains(&number) {
                return Err(BridgeError::validation(
                    "Nilai ollama_timeout harus di antara 5-600",
                ));
            }
            clean.insert("ollama_timeout".to_owned(), Value::from(number));
        }

        Ok(clean)
    }

    fn validate_devices(&self, input: &Value) -> Result<Value, BridgeError> {
        let Value::Array(rows) = input else {
            return Err(BridgeError::validation(
                "worklist_devices harus berupa array",
            ));
        };

        let mut devices: Vec<Value> = Vec::new();
        for row in rows {
            let Some(object) = row.as_object() else {
                continue;
            };
            let name = object
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            // Huruf AE Title dipertahankan apa adanya: pencocokan ScheduledStationAETitle
            // di MWL bersifat case-sensitive (alat GE memakai "VersanaB-000000").
            let aet = object
                .get("aet")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            let modality = object
                .get("modality")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_uppercase();
            let host = object
                .get("host")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            let port = object.get("port").and_then(as_i64).unwrap_or(0);
            // StationName DICOM alat (0008,1010) — dipakai untuk membedakan dua alat
            // bermodalitas sama, mis. USG (DESKTOP-I6P3F1V) vs USG Jantung (DESKTOP-G0OC186).
            let station = object
                .get("station")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();

            if name.is_empty() && aet.is_empty() {
                continue;
            }
            if !is_aet_like(&aet) {
                return Err(BridgeError::validation(format!(
                    "AE Title alat tidak valid: {aet}"
                )));
            }
            if !modality.is_empty() && !is_modality_like(&modality) {
                return Err(BridgeError::validation(format!(
                    "Modality alat tidak valid: {modality}"
                )));
            }
            if !host.is_empty() && !is_host_like(&host) {
                return Err(BridgeError::validation(format!(
                    "IP/host alat tidak valid: {host}"
                )));
            }
            if port != 0 && !(1..=65535).contains(&port) {
                return Err(BridgeError::validation(format!(
                    "Port DICOM alat harus 1-65535: {port}"
                )));
            }

            devices.push(serde_json::json!({
                "name": if name.is_empty() { aet.clone() } else { name },
                "aet": aet,
                "modality": if modality.is_empty() { "DX".to_owned() } else { modality },
                "host": host,
                "port": if port > 0 { port } else { 104 },
                "station": station,
            }));
        }

        Ok(Value::Array(devices))
    }

    pub fn devices(&self) -> Vec<Device> {
        let Some(raw) = self.all().get("worklist_devices").cloned() else {
            return Vec::new();
        };

        let Ok(Value::Array(rows)) = self.validate_devices(&raw) else {
            // Data lama/tidak valid tidak boleh mematikan halaman Pengaturan.
            return Vec::new();
        };

        rows.iter()
            .filter_map(|row| {
                let object = row.as_object()?;
                Some(Device {
                    name: object.get("name")?.as_str()?.to_owned(),
                    aet: object.get("aet")?.as_str()?.to_owned(),
                    modality: object.get("modality")?.as_str()?.to_owned(),
                    host: object.get("host")?.as_str()?.to_owned(),
                    port: object.get("port")?.as_u64().unwrap_or(104) as u16,
                    station: object
                        .get("station")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                })
            })
            .collect()
    }

    /// Cari alat berdasarkan AE Title (peka huruf besar/kecil, sama seperti MWL).
    pub fn find_device(&self, aet: &str) -> Option<Device> {
        self.devices().into_iter().find(|device| device.aet == aet)
    }
}

fn mask_key(key: &str) -> String {
    if key.len() > 12 {
        format!("{}...{}", &key[..8], &key[key.len() - 4..])
    } else {
        "********".to_owned()
    }
}

fn normalize_role(role: &str) -> String {
    let role = role.trim().to_lowercase();

    if ROLES.contains(&role.as_str()) {
        role
    } else {
        ROLE_OPERATOR.to_owned()
    }
}

pub fn hash_password(password: &str) -> Result<String, BridgeError> {
    bcrypt::hash(password, bcrypt::DEFAULT_COST)
        .map_err(|error| BridgeError::internal(format!("Gagal membuat hash password: {error}")))
}

/// Verifikasi hash bcrypt; hash `$2y$` dari PHP diperlakukan sama dengan `$2b$`.
pub fn verify_password(password: &str, hash: &str) -> bool {
    let normalized = if hash.starts_with("$2y$") {
        format!("$2b${}", &hash[4..])
    } else {
        hash.to_owned()
    };

    bcrypt::verify(password, &normalized).unwrap_or(false)
}

fn as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

pub fn is_ipv4_like(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty() && part.len() <= 3 && part.chars().all(|c| c.is_ascii_digit())
        })
}

fn is_aet_like(value: &str) -> bool {
    let length = value.chars().count();
    (1..=16).contains(&length)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_modality_like(value: &str) -> bool {
    let length = value.chars().count();

    (1..=16).contains(&length) && value.chars().all(|c| c.is_ascii_alphanumeric())
}

fn is_host_like(value: &str) -> bool {
    let length = value.chars().count();
    if !(1..=64).contains(&length) {
        return false;
    }
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }

    chars.all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

fn is_valid_username(value: &str) -> bool {
    let length = value.chars().count();

    (3..=32).contains(&length)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

fn is_ollama_model(value: &str) -> bool {
    let length = value.chars().count();

    (1..=80).contains(&length)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))
}

pub fn is_http_url(value: &str) -> bool {
    if let Some(rest) = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"))
    {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");

        return !host.is_empty() && !host.contains(char::is_whitespace);
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_bcrypt_dapat_diverifikasi() {
        let generated = hash_password("rahasia").expect("hash");

        assert!(verify_password("rahasia", &generated));
        assert!(!verify_password("salah", &generated));
    }

    #[test]
    fn hash_php_2y_dinormalisasi_ke_2b() {
        // Prefix `$2y$` (PHP) dan `$2b$` (Rust) kompatibel.
        let generated = hash_password("rahasia").expect("hash");
        let php_style = format!("$2y${}", &generated[4..]);

        assert!(verify_password("rahasia", &php_style));
    }

    #[test]
    fn validasi_server_ip_mengikuti_pola_php() {
        assert!(is_ipv4_like("10.4.0.10"));
        assert!(!is_ipv4_like("10.4.0"));
        assert!(!is_ipv4_like("10.4.0.10.1"));
    }
}
