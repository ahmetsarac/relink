//! ⌘P arama kutusu: tablolar, görünümler, açık sekmeler ve komutlar tek listede.
//!
//! Kutunun içeriğini (`Entry` listesi) kök görünüm verir, seçileni de o açar; burada yalnızca
//! arama, sıralama ve klavye var. `>` ile başlayan arama yalnızca komutları gösterir; boş
//! kutu açık sekmeleri.

use gpui::{
    Action, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, MouseButton,
    ScrollHandle, SharedString, Subscription, Window, actions, div, prelude::*, px, svg,
};

use crate::assets::icon;
use crate::connection::ConnectionConfig;
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;

actions!(palette, [SelectPrevious, SelectNext]);

const CONTEXT: &str = "Palette";
/// Listede en fazla bu kadar sonuç: daha fazlası varsa biraz daha yazmak yeter.
const MAX_RESULTS: usize = 50;

/// `text_input::bind_keys`'ten SONRA çağrılmalı: Tab burada sonraki sonuca geçer.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("tab", SelectNext, Some("Palette > TextInput")),
        KeyBinding::new("shift-tab", SelectPrevious, Some("Palette > TextInput")),
    ]);
}

/// Seçilince ne olacak.
pub enum Target {
    Object {
        connection_id: usize,
        schema: String,
        name: String,
        view: bool,
    },
    /// Açık sekme, kendi kimliğiyle. `object`: tablo sekmesiyse hangi tablo.
    Tab {
        id: usize,
        icon: &'static str,
        object: Option<(usize, String, String)>,
    },
    Command(Box<dyn Action>),
}

impl Clone for Target {
    fn clone(&self) -> Self {
        match self {
            Target::Object {
                connection_id,
                schema,
                name,
                view,
            } => Target::Object {
                connection_id: *connection_id,
                schema: schema.clone(),
                name: name.clone(),
                view: *view,
            },
            Target::Tab { id, icon, object } => Target::Tab {
                id: *id,
                icon,
                object: object.clone(),
            },
            Target::Command(action) => Target::Command(action.boxed_clone()),
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    pub title: String,
    /// Sağda soluk: bağlantının (ve gerekirse şemanın) adı ya da komutun kısayolu.
    pub detail: String,
    /// Ortam rozeti (DEV, PROD...) için.
    pub config: Option<ConnectionConfig>,
    pub target: Target,
}

pub enum PaletteEvent {
    Dismiss,
    Confirm(Target),
}

pub struct Palette {
    input: Entity<TextInput>,
    entries: Vec<Entry>,
    /// Aramaya uyanların `entries` içindeki sıraları, en iyisi başta.
    matches: Vec<usize>,
    selected: usize,
    query: String,
    /// Tablo listesi hâlâ okunuyor.
    loading: bool,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Palette {
    pub fn new(entries: Vec<Entry>, loading: bool, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| TextInput::new("Tablo, görünüm ya da sekme ara; komutlar için >", cx));
        let subscriptions = vec![
            cx.subscribe(&input, |this, _, event, cx| match event {
                TextInputEvent::Submit => this.confirm(this.selected, cx),
                TextInputEvent::Cancel => cx.emit(PaletteEvent::Dismiss),
            }),
            cx.observe(&input, |this, input, cx| {
                let query = input.read(cx).text().to_string();
                if query != this.query {
                    this.query = query;
                    this.selected = 0;
                    this.search();
                    this.scroll.scroll_to_item(0);
                    cx.notify();
                }
            }),
        ];
        let mut palette = Self {
            input,
            entries,
            matches: Vec::new(),
            selected: 0,
            query: String::new(),
            loading,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        palette.search();
        palette
    }

    /// Arka planda okunan tablolar geldi: listeyi yenile, seçili satır aynı kalsın.
    pub fn set_entries(&mut self, entries: Vec<Entry>, loading: bool, cx: &mut Context<Self>) {
        let key = |entry: &Entry| (entry.title.clone(), entry.detail.clone());
        // Kullanıcı henüz oklarla gezmediyse en iyi sonuç seçili kalmalı.
        let current = (self.selected > 0)
            .then(|| self.matches.get(self.selected))
            .flatten()
            .map(|ix| key(&self.entries[*ix]));
        self.entries = entries;
        self.loading = loading;
        self.search();
        self.selected = current
            .and_then(|current| {
                self.matches
                    .iter()
                    .position(|ix| key(&self.entries[*ix]) == current)
            })
            .unwrap_or(0);
        cx.notify();
    }

    fn search(&mut self) {
        self.matches = search(&self.entries, &self.query);
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.matches.is_empty() {
            let len = self.matches.len() as isize;
            self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
            self.scroll.scroll_to_item(self.selected);
            cx.notify();
        }
    }

    fn confirm(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(ix) = self.matches.get(index) {
            cx.emit(PaletteEvent::Confirm(self.entries[*ix].target.clone()));
        }
    }
}

// ---- Arama ----

/// Aramaya uyan girdiler, en iyisi başta.
fn search(entries: &[Entry], query: &str) -> Vec<usize> {
    let query = query.trim();
    let (commands_only, query) = match query.strip_prefix('>') {
        Some(rest) => (true, rest),
        None => (false, query),
    };
    let words: Vec<Vec<char>> = query.split_whitespace().map(fold).collect();
    let is_command = |entry: &Entry| matches!(entry.target, Target::Command(_));

    if words.is_empty() {
        let has_tabs = entries
            .iter()
            .any(|entry| matches!(entry.target, Target::Tab { .. }));
        return (0..entries.len())
            .filter(|ix| match entries[*ix].target {
                Target::Command(_) => commands_only || !has_tabs,
                Target::Tab { .. } => !commands_only,
                Target::Object { .. } => false,
            })
            .take(MAX_RESULTS)
            .collect();
    }

    let mut found: Vec<(i32, usize)> = Vec::new();
    for (ix, entry) in entries.iter().enumerate() {
        if commands_only && !is_command(entry) {
            continue;
        }
        // Tablo zaten kendi satırında çıkıyor; aynı tablonun sekmesini ikinci kez gösterme.
        if let Target::Tab {
            object: Some((id, schema, name)),
            ..
        } = &entry.target
            && entries.iter().any(|other| {
                matches!(&other.target, Target::Object { connection_id, schema: s, name: n, .. }
                    if connection_id == id && s == schema && n == name)
            })
        {
            continue;
        }
        let title = fold(&entry.title);
        let mut detail = fold(&entry.detail);
        if let Some(tag) = entry.config.as_ref().and_then(|c| c.environment.tag()) {
            detail.push(' ');
            detail.extend(fold(tag));
        }
        // Her sözcük adda ya da bağlantı adında geçmeli: "orders prod". En az biri adda
        // geçmeli; yoksa bağlantının adı bütün tablolarını listelerdi.
        let mut total = 0;
        let mut in_title = false;
        let matched = words.iter().all(|word| {
            if let Some(score) = score(&title, word) {
                total += score;
                in_title = true;
                true
            } else {
                contains(&detail, word).is_some() && !is_command(entry)
            }
        });
        if matched && in_title {
            // Eşit uyumda tablolar ve sekmeler komutlardan önce.
            found.push((total - if is_command(entry) { 50 } else { 0 }, ix));
        }
    }
    found.sort_by_key(|(score, ix)| (-score, *ix));
    found
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, ix)| ix)
        .collect()
}

/// Karşılaştırma için: küçük harf, Türkçe harfler sade karşılığına ("bağlantı" = "baglanti").
fn fold(text: &str) -> Vec<char> {
    text.chars()
        .map(|ch| match ch {
            'ı' | 'I' | 'İ' => 'i',
            'ğ' | 'Ğ' => 'g',
            'ş' | 'Ş' => 's',
            'ç' | 'Ç' => 'c',
            'ö' | 'Ö' => 'o',
            'ü' | 'Ü' => 'u',
            other => other.to_lowercase().next().unwrap_or(other),
        })
        .collect()
}

fn contains(text: &[char], word: &[char]) -> Option<usize> {
    text.windows(word.len()).position(|window| window == word)
}

/// `word`, `title`'a ne kadar uyuyor? Tam ad > baş > sözcük başı > içinde > harfleri sırayla
/// (`ordit` → `order_items`). Uymuyorsa `None`.
fn score(title: &[char], word: &[char]) -> Option<i32> {
    let starts_word = |ix: usize| ix == 0 || !title[ix - 1].is_alphanumeric();
    // Kısa adlar önce: `orders`, `orders_archive_2019`'dan iyidir.
    let length = (title.len() as i32).min(90);
    if title == word {
        return Some(1000);
    }
    if title.starts_with(word) {
        return Some(800 - length);
    }
    if contains(title, word).is_some() {
        let at_word = (0..title.len()).any(|ix| starts_word(ix) && title[ix..].starts_with(word));
        return Some(if at_word { 600 } else { 400 } - length);
    }
    // Harfleri sırayla: sözcük başına ya da bir öncekinin yanına denk gelenler puan kazandırır.
    let mut bonus = 0;
    let mut from = 0;
    let mut last = None;
    for ch in word {
        let ix = from + title[from..].iter().position(|other| other == ch)?;
        if starts_word(ix) || last.is_some_and(|last: usize| last + 1 == ix) {
            bonus += 10;
        }
        last = Some(ix);
        from = ix + 1;
    }
    // Dağınık tek tük eşleşmeler gürültüdür.
    (bonus >= word.len() as i32 * 5).then_some(100 + bonus.min(150) - length)
}

// ---- Çizim ----

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.matches.iter().enumerate().map(|(row, ix)| {
            let entry = &self.entries[*ix];
            let selected = row == self.selected;
            let (path, color) = match &entry.target {
                Target::Object { view: false, .. } => (icon::TABLE, theme::icon_table()),
                Target::Object { view: true, .. } => (icon::VIEW, theme::icon_table()),
                Target::Tab { icon, .. } => (*icon, theme::icon_query()),
                Target::Command(_) => (icon::CHEVRON_RIGHT, theme::accent()),
            };
            let kind = match &entry.target {
                Target::Object { view: false, .. } => "tablo",
                Target::Object { view: true, .. } => "görünüm",
                Target::Tab { .. } => "sekme",
                Target::Command(_) => "",
            };
            div()
                .id(("palette-row", row))
                .flex_shrink_0()
                .h(px(32.))
                .px_3()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |row| row.bg(theme::selection()))
                .when(!selected, |row| row.hover(|style| style.bg(theme::hover())))
                .on_click(cx.listener(move |this, _, _, cx| this.confirm(row, cx)))
                .child(
                    svg()
                        .path(path)
                        .size(px(14.))
                        .flex_shrink_0()
                        .text_color(color),
                )
                .child(div().min_w_0().truncate().child(entry.title.clone()))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child(kind),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .max_w(px(220.))
                        .truncate()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(entry.detail.clone()),
                )
                .children(
                    entry
                        .config
                        .as_ref()
                        .and_then(crate::badge::connection_badge),
                )
        });
        let hint: Option<SharedString> = if self.loading {
            Some("Tablolar okunuyor...".into())
        } else if self.matches.is_empty() {
            Some("Sonuç yok. Yalnızca açık bağlantılarda aranır.".into())
        } else {
            None
        };
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            // Kutunun içine tıklamak onu kapatmasın (arkasındaki örtü kapatır).
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(600.))
            .max_h(px(440.))
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::bg_raised())
            .shadow_lg()
            .overflow_hidden()
            .child(div().p_2().flex_shrink_0().child(self.input.clone()))
            .child(
                div()
                    .id("palette-list")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows),
            )
            .children(hint.map(|hint| {
                div()
                    .px_4()
                    .pb_3()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(hint)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(name: &str) -> Entry {
        Entry {
            title: name.into(),
            detail: "Shop".into(),
            config: None,
            target: Target::Object {
                connection_id: 1,
                schema: "main".into(),
                name: name.into(),
                view: false,
            },
        }
    }

    fn tab(title: &str, object: Option<&str>) -> Entry {
        Entry {
            title: title.into(),
            detail: "Shop".into(),
            config: None,
            target: Target::Tab {
                id: 0,
                icon: icon::QUERY,
                object: object.map(|name| (1, "main".into(), name.into())),
            },
        }
    }

    fn command(title: &str) -> Entry {
        Entry {
            title: title.into(),
            detail: String::new(),
            config: None,
            target: Target::Command(Box::new(SelectNext)),
        }
    }

    fn titles(entries: &[Entry], query: &str) -> Vec<String> {
        search(entries, query)
            .into_iter()
            .map(|ix| entries[ix].title.clone())
            .collect()
    }

    #[test]
    fn best_match_comes_first() {
        let entries = [
            object("old_orders"),
            object("order_items"),
            object("orders"),
            object("customers"),
        ];
        // `order_items` harfleri sırayla içeriyor: gelir ama en sonda.
        assert_eq!(
            titles(&entries, "orders"),
            ["orders", "old_orders", "order_items"]
        );
        assert_eq!(titles(&entries, "ordit"), ["order_items"]);
        assert_eq!(
            titles(&entries, "orders shop"),
            ["orders", "old_orders", "order_items"]
        );
        // Yalnızca bağlantının adı bütün tabloları getirmesin.
        assert!(titles(&entries, "shop").is_empty());
    }

    #[test]
    fn commands_and_tabs() {
        let entries = [
            tab("orders", Some("orders")),
            tab("SQL 1", None),
            object("orders"),
            command("Yeni bağlantı"),
        ];
        assert_eq!(titles(&entries, ""), ["orders", "SQL 1"]);
        assert_eq!(titles(&entries, ">"), ["Yeni bağlantı"]);
        assert_eq!(titles(&entries, "baglanti"), ["Yeni bağlantı"]);
        assert_eq!(titles(&entries, "YENİ BAĞ"), ["Yeni bağlantı"]);
        // Açık tablo iki kez çıkmaz.
        assert_eq!(search(&entries, "orders"), [2]);
        // Hiç sekme yoksa boş kutu komutları gösterir.
        assert_eq!(titles(&entries[2..], ""), ["Yeni bağlantı"]);
    }
}
