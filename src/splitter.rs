//! Sürüklenebilir ayırıcı: iki bölmenin arasındaki ince çizgi. Tutup sürükleyince bölmeler
//! büyür/küçülür.
//!
//! Fare ayırıcıdan çıksa da sürükleme sürsün diye, sürükleme boyunca fare hareketleri
//! pencere düzeyinde dinlenir (gpui'nin `on_mouse_move`'u yalnızca üstündeyken çalışır).

use gpui::{
    AnyElement, App, Bounds, CursorStyle, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Styled, Window, canvas, div, px,
};

use crate::theme;

#[derive(Clone, Copy, PartialEq)]
pub enum Axis {
    /// Dikey çizgi, yatayda sürüklenir (kenar çubuğu genişliği).
    Vertical,
    /// Yatay çizgi, dikeyde sürüklenir (editör / sonuç).
    Horizontal,
}

/// Ayırıcı çizgi. `on_start`: tutulunca çağrılır (sürükleme başladı).
pub fn handle(
    id: &'static str,
    axis: Axis,
    dragging: bool,
    on_start: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let base = div().id(id).flex_shrink_0().relative();
    let base = match axis {
        Axis::Vertical => base.w(px(1.)).h_full().cursor(CursorStyle::ResizeLeftRight),
        Axis::Horizontal => base.h(px(1.)).w_full().cursor(CursorStyle::ResizeUpDown),
    };
    base.bg(if dragging {
        theme::accent()
    } else {
        theme::line_strong()
    })
    // Tutması kolay olsun: görünen çizgi 1 px, tutulan alan 7 px.
    .child({
        let grip = div().absolute().cursor(match axis {
            Axis::Vertical => CursorStyle::ResizeLeftRight,
            Axis::Horizontal => CursorStyle::ResizeUpDown,
        });
        let grip = match axis {
            Axis::Vertical => grip.top_0().bottom_0().left(px(-3.)).w(px(7.)),
            Axis::Horizontal => grip.left_0().right_0().top(px(-3.)).h(px(7.)),
        };
        grip.hover(|style| style.bg(theme::accent()).opacity(0.5))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                on_start(window, cx);
            })
    })
}

/// Sürükleme sürerken pencere düzeyinde fare hareketi/bırakma dinleyicisi. Sürükleme yokken
/// çağırmayın (`None` döndürün). `on_move`: farenin pencere içindeki konumu.
pub fn drag_listener(
    on_move: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    on_end: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_move = std::rc::Rc::new(on_move);
    let on_end = std::rc::Rc::new(on_end);
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let on_move = on_move.clone();
            let ended = on_end.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, _, window, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    on_move(event.position, window, cx);
                } else {
                    // Bırakma olayı kaçtıysa (dinleyici kurulmadan bırakıldıysa) burada bitir.
                    ended(window, cx);
                }
            });
            let on_end = on_end.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, _, window, cx| on_end(window, cx));
        },
    )
    .size_0()
    .into_any_element()
}

/// Bir kabın ekrandaki yerini her çizimde `cell`'e yazan görünmez eleman (oran hesabı için).
pub fn bounds_tracker(cell: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>) -> AnyElement {
    canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {})
        .absolute()
        .size_full()
        .into_any_element()
}
