//! Şifreleri macOS Keychain'de saklar. Bağlantı dosyasına (connections.json) yalnızca
//! şifreye ulaşmak için kullanılan anahtar (`secret_id`) yazılır, şifrenin kendisi değil.

use crate::app_info::APP_ID;

fn entry(secret_id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(APP_ID, secret_id).map_err(|error| error.to_string())
}

/// Yeni bir bağlantı için rastgele, benzersiz bir anahtar.
pub fn new_secret_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn save_password(secret_id: &str, password: &str) -> Result<(), String> {
    entry(secret_id)?
        .set_password(password)
        .map_err(|error| format!("şifre Keychain'e kaydedilemedi: {error}"))
}

/// Kayıtlı şifre; yoksa ya da okunamazsa `None`.
pub fn load_password(secret_id: &str) -> Option<String> {
    entry(secret_id).ok()?.get_password().ok()
}

/// İstemci sertifikasının (.p12) şifresi, bağlantının şifresinin yanında saklanır.
pub fn identity_secret_id(secret_id: &str) -> String {
    format!("{secret_id}.p12")
}

pub fn delete_password(secret_id: &str) {
    if let Ok(entry) = entry(secret_id) {
        // Zaten yoksa hata verir; önemi yok.
        let _ = entry.delete_credential();
    }
}
