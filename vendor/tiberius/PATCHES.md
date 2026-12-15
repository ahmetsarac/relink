# tiberius 0.13.0 (relink kopyası)

crates.io'daki 0.13.0'ın kaynağı; testler, örnekler ve geliştirme bağımlılıkları alınmadı.

Tek davranış değişikliği: `Connection::cancel_request` (`src/client/connection.rs`).
SQL Server iptal (Attention) onayını, iptal edilen yanıtın bitişinden sonra ayrı bir mesajla
gönderebiliyor. Özgün kod ilk mesajın sonunda duruyor, onay kabloda kalıyor ve bağlantıdaki
sonraki her sorgu bir önceki sorgunun yanıtını okuyordu. Yama, onayı paket düzeyinde ve
gerekirse sonraki mesajlarda arar.

Üst sürümde düzelince bu klasör ve `Cargo.toml`'daki `[patch.crates-io]` silinebilir.
