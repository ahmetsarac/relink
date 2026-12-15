# tiberius 0.13.0 (relink kopyası)

crates.io'daki 0.13.0'ın kaynağı; testler, örnekler ve geliştirme bağımlılıkları alınmadı.

İki değişiklik var.

1. **İptal:** `Connection::cancel_request` (`src/client/connection.rs`).
SQL Server iptal (Attention) onayını, iptal edilen yanıtın bitişinden sonra ayrı bir mesajla
gönderebiliyor. Özgün kod ilk mesajın sonunda duruyor, onay kabloda kalıyor ve bağlantıdaki
sonraki her sorgu bir önceki sorgunun yanıtını okuyordu. Yama, onayı paket düzeyinde ve
gerekirse sonraki mesajlarda arar.

2. **Windows hesabıyla giriş (`AuthMethod::Windows`):** özgün kod macOS/Linux'ta `sspi`
   paketini istiyor; o da gpui'nin Linux bağımlılığıyla sürüm çakışması yaşıyor. `winauth`'un
   NTLMv2 istemcisi saf Rust olduğu için her platformda o kullanılıyor (`winauth` özelliği);
   `sspi` bağımlılığı çıkarıldı, `sspi-rs` özelliği kullanılmamalı.

Üst sürümde düzelince bu klasör ve `Cargo.toml`'daki `[patch.crates-io]` silinebilir.
