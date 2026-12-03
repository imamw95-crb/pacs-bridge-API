use laravel::console::{Console, command};

use crate::pacs::settings::Settings;

/// Tambah user dashboard tanpa perlu sesi manager (operasi server/console).
///
/// Contoh: pacs:user-add perawat perawat --role=perawat
#[command("pacs:user-add")]
pub async fn user_add(
    /// Username (3-32 karakter: huruf, angka, . _ -).
    username: String,
    /// Password (minimal 4 karakter).
    password: String,
    /// Peran: admin | operator | perawat.
    #[arg(long, default_value = "operator")]
    role: String,
    console: &mut Console,
) -> laravel::Result<u8> {
    let settings = Settings::default();

    match settings.add_user(&username, &password, &role) {
        Ok(()) => {
            console.line(format!("user '{username}' dibuat dengan peran '{role}'"));

            Ok(0)
        }
        Err(error) => {
            console.error(format!("gagal menambah user: {}", error.message));

            Ok(1)
        }
    }
}

/// Daftar user dashboard (tanpa hash password).
#[command("pacs:user-list")]
pub async fn user_list(console: &mut Console) -> laravel::Result<u8> {
    for user in Settings::default().users() {
        console.line(format!(
            "{:<32} {:<10} hash={}",
            user.username,
            user.role,
            if user.password_hash.is_empty() {
                "belum"
            } else {
                "ada"
            }
        ));
    }

    Ok(0)
}
