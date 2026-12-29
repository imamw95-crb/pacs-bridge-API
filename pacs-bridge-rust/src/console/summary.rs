use laravel::console::Console;

/// Cetak baris ringkasan worker ke stdout **walau** `--quiet`.
///
/// Cron menjalankan worker dengan `--quiet` supaya `/var/log/pacs-satusehat.log` hanya berisi
/// ringkasan; tetapi `Console::line` dibungkam total saat quiet (verbosity `Normal`), sehingga
/// log cron jadi kosong. Ringkasan tetap ditulis lewat `println!` agar tercatat di log.
pub(crate) fn summary_line(console: &mut Console, message: String) {
    if console.is_quiet() {
        println!("{message}");
    } else {
        console.line(message);
    }
}
