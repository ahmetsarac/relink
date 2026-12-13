//! Kullanıcı ayarları: `settings.json`'da saklanır, uygulama genelinde bir gpui `Global`.
//!
//! Yazı boyutları ve satır partisi, pencereye erişimi olmayan yerlerde de (editörün imleç
//! hesapları, arka plan sorguları) okunabilsin diye ayrıca atomik değerlerde tutulur.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use crate::storage;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Arayüz yazı boyutu (px).
    pub ui_font_size: f32,
    /// SQL editörü yazı boyutu (px).
    pub editor_font_size: f32,
    /// Sonuç grid'i yazı boyutu (px).
    pub grid_font_size: f32,
    /// Bir seferde okunan satır sayısı (kaydırdıkça sonraki parti gelir).
    pub row_batch: usize,
    /// Yeni SQL sekmelerinde otomatik commit açık mı.
    pub auto_commit: bool,
    /// Prod bağlantılarında veriyi değiştiren ifadelerden önce onay iste.
    pub confirm_production: bool,
    /// Açılışta önceki oturumun sekmelerini geri yükle.
    pub restore_session: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_font_size: 13.,
            editor_font_size: 13.,
            grid_font_size: 12.,
            row_batch: 10_000,
            auto_commit: true,
            confirm_production: true,
            restore_session: true,
        }
    }
}

impl Global for Settings {}

static EDITOR_FONT: AtomicU32 = AtomicU32::new(13);
static GRID_FONT: AtomicU32 = AtomicU32::new(12);
static ROW_BATCH: AtomicUsize = AtomicUsize::new(10_000);

/// Editör yazı boyutu ve satır yüksekliği (px).
pub fn editor_font_size() -> f32 {
    EDITOR_FONT.load(Ordering::Relaxed) as f32
}
pub fn editor_line_height() -> f32 {
    (editor_font_size() * 1.54).round()
}
pub fn grid_font_size() -> f32 {
    GRID_FONT.load(Ordering::Relaxed) as f32
}
/// Bir seferde okunan satır sayısı.
pub fn row_batch() -> usize {
    ROW_BATCH.load(Ordering::Relaxed)
}

impl Settings {
    fn apply(&self) {
        EDITOR_FONT.store(self.editor_font_size.round() as u32, Ordering::Relaxed);
        GRID_FONT.store(self.grid_font_size.round() as u32, Ordering::Relaxed);
        ROW_BATCH.store(self.row_batch.max(100), Ordering::Relaxed);
    }

    /// Açılışta bir kez: dosyadan oku, uygula.
    pub fn init(cx: &mut App) {
        let settings = storage::load_settings();
        settings.apply();
        cx.set_global(settings);
    }

    pub fn get(cx: &App) -> &Settings {
        cx.global::<Settings>()
    }

    /// Ayarı değiştirir, kaydeder ve tüm pencereleri yeniden çizer.
    pub fn update(cx: &mut App, change: impl FnOnce(&mut Settings)) {
        let mut settings = cx.global::<Settings>().clone();
        change(&mut settings);
        settings.apply();
        if let Err(error) = storage::save_settings(&settings) {
            log::warn!("ayarlar kaydedilemedi: {error}");
        }
        cx.set_global(settings);
        cx.refresh_windows();
    }
}
