//! Bir SQL sekmesinin bağlı olduğu `.sql` dosyası: okuma, yazma, "kaydedilmedi mi?".
//!
//! Editör yalnızca `\n` ile çalışır. Windows'ta yazılmış bir dosya (`\r\n`, baştaki BOM)
//! kaydedilince biçimi değişmesin diye bunlar hatırlanıp geri konur.

use std::path::{Path, PathBuf};
use std::{fs, io};

/// Editör bütün satırları çizer; bundan büyük dosyalar (döküm dosyaları) onu kilitler.
const MAX_SIZE: u64 = 5 * 1024 * 1024;
const BOM: char = '\u{feff}';

#[derive(Clone, Debug, PartialEq)]
pub struct SqlFile {
    pub path: PathBuf,
    /// Dosyanın bildiğimiz son içeriği (editördeki biçimiyle). `None`: diskte ne olduğunu
    /// bilmiyoruz; yazmadan önce sorulmalı.
    saved: Option<String>,
    crlf: bool,
    bom: bool,
}

impl SqlFile {
    /// Henüz yazılmamış yeni dosya.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            saved: None,
            crlf: false,
            bom: false,
        }
    }

    /// Dosyayı okur; metin `saved_text` ile alınır.
    pub fn open(path: &Path) -> Result<Self, String> {
        let size = fs::metadata(path).map_err(|error| error.to_string())?.len();
        if size > MAX_SIZE {
            return Err(format!(
                "Dosya çok büyük ({} MB). En fazla {} MB açılabilir.",
                size / 1024 / 1024,
                MAX_SIZE / 1024 / 1024
            ));
        }
        let bytes = fs::read(path).map_err(|error| error.to_string())?;
        let text = String::from_utf8(bytes)
            .map_err(|_| "Dosya UTF-8 metin değil; açmak onu bozabilirdi.".to_string())?;
        let bom = text.starts_with(BOM);
        Ok(Self {
            path: path.to_path_buf(),
            crlf: text.contains("\r\n"),
            bom,
            saved: Some(text.trim_start_matches(BOM).replace("\r\n", "\n")),
        })
    }

    /// Oturumdan geri gelen sekme: `text` editördeki metin. Diskteki hali farklıysa hangisinin
    /// yeni olduğunu bilemeyiz; kaydederken sorulur.
    pub fn restore(path: PathBuf, text: &str) -> Self {
        match Self::open(&path) {
            Ok(file) if file.saved.as_deref() == Some(text) => file,
            Ok(file) => Self {
                saved: None,
                ..file
            },
            Err(_) => Self::new(path),
        }
    }

    pub fn saved_text(&self) -> &str {
        self.saved.as_deref().unwrap_or_default()
    }

    pub fn is_dirty(&self, text: &str) -> bool {
        self.saved.as_deref() != Some(text)
    }

    /// Dosya, bizim bildiğimizden farklı mı (başka bir program değiştirdi)? Dosya yoksa
    /// üzerine yazılacak bir şey de yoktur.
    pub fn changed_on_disk(&self) -> bool {
        match fs::read(&self.path) {
            Ok(bytes) => Some(bytes) != self.saved.as_ref().map(|text| self.encode(text)),
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    }

    fn encode(&self, text: &str) -> Vec<u8> {
        let mut result = String::new();
        if self.bom {
            result.push(BOM);
        }
        if self.crlf {
            result.push_str(&text.replace('\n', "\r\n"));
        } else {
            result.push_str(text);
        }
        result.into_bytes()
    }

    pub fn write(&mut self, text: &str) -> Result<(), String> {
        fs::write(&self.path, self.encode(text)).map_err(|error| error.to_string())?;
        self.saved = Some(text.to_string());
        Ok(())
    }

    /// Sekmede görünen ad.
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("relink-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn keeps_windows_format() {
        let path = temp("crlf.sql");
        fs::write(&path, "\u{feff}select 1;\r\nselect 2;").unwrap();
        let mut file = SqlFile::open(&path).unwrap();
        assert_eq!(file.saved_text(), "select 1;\nselect 2;");
        assert!(!file.changed_on_disk());
        assert!(file.is_dirty("select 3;\n"));
        file.write("select 3;\n").unwrap();
        assert!(!file.is_dirty("select 3;\n"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}select 3;\r\n");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn notices_outside_changes() {
        let path = temp("outside.sql");
        assert!(!SqlFile::new(path.clone()).changed_on_disk());
        fs::write(&path, "a").unwrap();
        let file = SqlFile::open(&path).unwrap();
        fs::write(&path, "b").unwrap();
        assert!(file.changed_on_disk());
        // Geri yüklenen sekme: metin diskle aynıysa temiz, değilse yazmadan önce sorulur.
        assert!(!SqlFile::restore(path.clone(), "b").is_dirty("b"));
        let restored = SqlFile::restore(path.clone(), "a");
        assert!(restored.is_dirty("a") && restored.changed_on_disk());
        fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        assert!(SqlFile::open(&path).is_err());
        fs::remove_file(&path).unwrap();
    }
}
