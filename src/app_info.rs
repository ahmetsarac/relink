//! Uygulama kimliği — ismin tek kaynağı.
//!
//! Uygulamayı yeniden adlandırmak için:
//!   1. `Cargo.toml` içindeki `[package] name` alanını değiştir (binary adı).
//!   2. Aşağıdaki `APP_NAME` ve `APP_ID` sabitlerini güncelle.
//!
//! Kodun geri kalanı ismi asla doğrudan yazmaz; her zaman bu sabitleri kullanır.

/// Kullanıcıya gösterilen isim (pencere başlığı, menüler vb.).
pub const APP_NAME: &str = "Relink";

/// Ters-DNS uygulama kimliği (Linux app_id, ileride macOS bundle id, config dizinleri).
pub const APP_ID: &str = "dev.relink.app";

/// Sürüm — doğrudan `Cargo.toml`'dan okunur.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
