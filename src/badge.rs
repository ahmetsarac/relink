//! Bağlantının ortam etiketi (DEV / TEST / STAGING / PROD) ve "salt okunur" rozeti.
//! Kenar çubuğunda, sekmelerde ve SQL araç çubuğunda aynı görünür.

use gpui::{Div, ParentElement, Styled, div, prelude::FluentBuilder, px};

use crate::connection::ConnectionConfig;
use crate::theme;

/// Küçük renkli rozet; ortam yoksa ve salt okunur değilse `None`.
pub fn connection_badge(config: &ConnectionConfig) -> Option<Div> {
    let tag = config.environment.tag();
    if tag.is_none() && !config.read_only {
        return None;
    }
    let color = theme::environment(config.environment);
    Some(
        div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .gap_1()
            .when_some(tag, |row, tag| {
                row.child(
                    div()
                        .px(px(5.))
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .rounded_sm()
                        .border_1()
                        .border_color(color)
                        .text_color(color)
                        .text_size(px(9.5))
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(tag),
                )
            })
            .when(config.read_only, |row| {
                row.child(
                    div()
                        .px(px(5.))
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme::line_strong())
                        .text_color(theme::text_muted())
                        .text_size(px(9.5))
                        .font_weight(gpui::FontWeight::BOLD)
                        .child("SALT OKUNUR"),
                )
            }),
    )
}
