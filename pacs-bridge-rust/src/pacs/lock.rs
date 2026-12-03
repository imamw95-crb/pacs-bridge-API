use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fs2::FileExt;

/// Kunci proses lintas-platform berbasis `flock` (setara `flock()` versi PHP).
///
/// Berbeda dengan "buat file baru sebagai kunci", kunci ini dilepas otomatis oleh kernel saat
/// proses berhenti/crash, sehingga file kunci sisa proses lama tidak lagi memblokir worker.
pub struct FileLock {
    _file: File,
    path: PathBuf,
}

impl FileLock {
    /// Coba kunci tanpa menunggu; `None` bila proses lain masih memegang kunci.
    pub fn try_acquire(path: &Path) -> Option<Self> {
        let file = Self::open(path)?;
        if file.try_lock_exclusive().is_ok() {
            Some(Self {
                _file: file,
                path: path.to_path_buf(),
            })
        } else {
            None
        }
    }

    /// Tunggu sampai kunci didapat (mis. dua jadwal cron berbunyi bersamaan).
    pub fn acquire(path: &Path, wait: Duration) -> Option<Self> {
        let file = Self::open(path)?;
        let deadline = Instant::now() + wait;

        loop {
            if file.try_lock_exclusive().is_ok() {
                return Some(Self {
                    _file: file,
                    path: path.to_path_buf(),
                });
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn open(path: &Path) -> Option<File> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .ok()
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = self._file.unlock();
        // File kunci dibiarkan ada (seperti versi PHP); kuncinya yang dilepas.
    }
}
