//! Uygulamanın renk paleti — tüm renkler buradan gelir.
//!
//! Fikir: şema aracı → "mavi kopya" (blueprint). Mürekkep lacivert yüzeyler; amber vurgu
//! YALNIZCA "şu an neredesin" bilgisi için (aktif sekme, odak, seçim). Nesne türleri
//! (tablo, view, index...) kendi sakin renkleriyle ayrışır.

use gpui::{Rgba, rgb, rgba};

// ---- Yüzeyler (koyudan açığa) ----

/// Metin kutularının içi: zeminden bir ton koyu, "çukur" hissi.
pub fn bg_sunken() -> Rgba {
    rgb(0x0e1520)
}
/// Ana içerik zemini (grid'in arkası).
pub fn bg_app() -> Rgba {
    rgb(0x121a26)
}
/// Yan panel, sekme çubuğu, durum çubuğu.
pub fn bg_panel() -> Rgba {
    rgb(0x172131)
}
/// Yüzen yüzeyler: dialog, menü, grid başlığı.
pub fn bg_raised() -> Rgba {
    rgb(0x1d2a3d)
}
/// Grid'de her ikinci satır.
pub fn bg_zebra() -> Rgba {
    rgb(0x151e2b)
}
/// Fare üstündeyken.
pub fn hover() -> Rgba {
    rgb(0x22314a)
}
/// Modal dialog açıkken arkayı karartan katman.
pub fn overlay() -> Rgba {
    rgba(0x070b11b3)
}

// ---- Çizgiler ----

pub fn line() -> Rgba {
    rgb(0x243246)
}
pub fn line_strong() -> Rgba {
    rgb(0x33445e)
}

// ---- Metin ----

pub fn text() -> Rgba {
    rgb(0xd8e0ea)
}
pub fn text_muted() -> Rgba {
    rgb(0x8796ab)
}
pub fn text_faint() -> Rgba {
    rgb(0x56657b)
}
/// Amber zemin üstündeki yazı.
pub fn text_on_accent() -> Rgba {
    rgb(0x1a1206)
}

// ---- Vurgu: yalnızca aktif / odak / seçim ----

pub fn accent() -> Rgba {
    rgb(0xf0b453)
}
pub fn accent_hover() -> Rgba {
    rgb(0xf6c677)
}
/// Seçili satırın/hücrenin dolgusu: amberin çok saydam hali.
pub fn selection() -> Rgba {
    rgba(0xf0b45333)
}
/// Metin kutusunda seçili yazının dolgusu.
pub fn text_selection() -> Rgba {
    rgba(0xf0b45347)
}

// ---- Bekleyen (kaydedilmemiş) değişiklikler ----

/// Değiştirilmiş hücre.
pub fn changed_cell() -> Rgba {
    rgba(0x5cc8e026)
}
/// Eklenmiş (henüz kaydedilmemiş) satır.
pub fn inserted_row() -> Rgba {
    rgba(0x7fd1a81f)
}
/// Silinmek üzere işaretlenmiş satır.
pub fn deleted_row() -> Rgba {
    rgba(0xf2777a1f)
}

pub fn success() -> Rgba {
    rgb(0x7fd1a8)
}

/// Ortam etiketinin rengi.
pub fn environment(environment: crate::connection::Environment) -> Rgba {
    use crate::connection::Environment;
    match environment {
        Environment::None => text_faint(),
        Environment::Development => rgb(0x7fd1a8),
        Environment::Test => rgb(0x5cc8e0),
        Environment::Staging => rgb(0xf0b453),
        Environment::Production => rgb(0xf2777a),
    }
}

pub fn danger() -> Rgba {
    rgb(0xf2777a)
}

// ---- Kaydırma çubuğu ----

pub fn scrollbar() -> Rgba {
    rgba(0x8796ab4d)
}
pub fn scrollbar_hover() -> Rgba {
    rgba(0x8796ab99)
}

// ---- Nesne türleri (ağaç ikonları) ----

pub fn icon_database() -> Rgba {
    rgb(0x5cc8e0)
}
pub fn icon_schema() -> Rgba {
    rgb(0x9fb6d0)
}
pub fn icon_folder() -> Rgba {
    rgb(0x6f84a3)
}
pub fn icon_table() -> Rgba {
    rgb(0x5cc8e0)
}
pub fn icon_view() -> Rgba {
    rgb(0xb59cf0)
}
pub fn icon_index() -> Rgba {
    rgb(0x7fd1a8)
}
pub fn icon_trigger() -> Rgba {
    rgb(0xe6a3d0)
}

/// Grid hücrelerindeki veri için eşit genişlikli font: sayılar alt alta hizalanır.
pub const DATA_FONT: &str = "Menlo";

// ---- SQL vurgulama ----

pub fn syntax_keyword() -> Rgba {
    rgb(0x7fb4ff)
}
pub fn syntax_string() -> Rgba {
    rgb(0x7fd1a8)
}
pub fn syntax_number() -> Rgba {
    rgb(0xe6a3d0)
}
pub fn syntax_comment() -> Rgba {
    rgb(0x56657b)
}
pub fn icon_query() -> Rgba {
    rgb(0xb59cf0)
}
