//! Sürüklenebilir ayırıcı: iki bölmenin arasındaki ince çizgi. Tutup sürükleyince bölmeler
//! büyür/küçülür.
//!
//! Fare ayırıcıdan çıksa da sürükleme sürsün diye, sürükleme boyunca fare hareketleri
//! pencere düzeyinde dinlenir (gpui'nin `on_mouse_move`'u yalnızca üstündeyken çalışır).

use gpui::{
    AnyElement, AppContext, Bounds, CursorStyle, InteractiveElement, IntoElement, ParentElement,
    Pixels, StatefulInteractiveElement, Styled, Window, canvas, div, px,
};

use crate::theme;

#[derive(Clone, Copy, PartialEq)]
pub enum Axis {
    /// Dikey çizgi, yatayda sürüklenir (kenar çubuğu genişliği).
    Vertical,
    /// Yatay çizgi, dikeyde sürüklenir (editör / sonuç).
    Horizontal,
}

/// Sürüklenirken imlecin yanında gösterilecek bir şey yok: boş görünüm.
struct NoPreview;

impl gpui::Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Ayırıcı çizgi. Sürüklemeyi gpui'nin kendi sürükleme sistemi yürütür: `value` sürüklenen
/// şeyin etiketidir; sahibi `on_drag_move::<T>` ile hareketleri alır. Fare bırakılınca
/// gpui sürüklemeyi kendisi bitirir (bırakma olayı bir yerde tüketilse bile).
/// `dragging`: şu an bu ayırıcı sürükleniyor mu (vurgu için).
pub fn handle<T: Clone + 'static>(
    id: &'static str,
    axis: Axis,
    dragging: bool,
    value: T,
) -> impl IntoElement {
    let cursor = match axis {
        Axis::Vertical => CursorStyle::ResizeLeftRight,
        Axis::Horizontal => CursorStyle::ResizeUpDown,
    };
    let base = div().flex_shrink_0().relative();
    let base = match axis {
        Axis::Vertical => base.w(px(1.)).h_full(),
        Axis::Horizontal => base.h(px(1.)).w_full(),
    };
    base.bg(if dragging {
        theme::accent()
    } else {
        theme::line_strong()
    })
    // Tutması kolay olsun: görünen çizgi 1 px, tutulan alan 7 px.
    .child({
        let grip = div().id(id).absolute().cursor(cursor);
        let grip = match axis {
            Axis::Vertical => grip.top_0().bottom_0().left(px(-3.)).w(px(7.)),
            Axis::Horizontal => grip.left_0().right_0().top(px(-3.)).h(px(7.)),
        };
        // Hover rengi yok: çizgi sürüklenirken imleçle birlikte kaydığı için gpui hover
        // durumunu bırakınca güncellemiyor ve vurgu takılı kalıyordu. Üstüne gelince imleç
        // değişir; sürüklerken çizgi vurgulanır (`dragging`).
        grip.on_drag(value, |_, _, _, cx| cx.new(|_| NoPreview))
    })
}

/// Bir kabın ekrandaki yerini her çizimde `cell`'e yazan görünmez eleman (oran hesabı için).
pub fn bounds_tracker(cell: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>) -> AnyElement {
    canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {})
        .absolute()
        .size_full()
        .into_any_element()
}
