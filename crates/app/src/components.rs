use crate::theme::Palette;
use gpui::{
    AnyElement, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, rgba,
};

pub fn icon(symbol: &str, color: Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(22.))
        .h(px(22.))
        .text_size(px(18.))
        .text_color(color)
        .child(symbol.to_owned())
}
pub fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    p: Palette,
) -> gpui::Stateful<Div> {
    let base = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .h(px(34.))
        .px_3()
        .rounded(px(9.))
        .border_1()
        .cursor_pointer()
        .text_sm()
        .font_weight(gpui::FontWeight::MEDIUM);
    if primary {
        base.bg(p.accent)
            .border_color(p.accent)
            .text_color(rgba(0x111827ff))
            .hover(|s| s.bg(rgba(0xffa078ff)))
            .active(|s| s.bg(rgba(0xe97045ff)))
            .child(label.into())
    } else {
        base.bg(p.panel_alt)
            .border_color(p.border)
            .text_color(p.text)
            .hover(|s| s.bg(p.hover))
            .active(|s| s.bg(p.accent_soft))
            .child(label.into())
    }
}
pub fn badge(label: impl Into<SharedString>, color: Hsla, p: Palette) -> Div {
    div()
        .px_2()
        .py(px(3.))
        .rounded(px(6.))
        .bg(p.panel_alt)
        .border_1()
        .border_color(p.border)
        .text_xs()
        .text_color(color)
        .child(label.into())
}
pub fn panel(p: Palette) -> Div {
    div()
        .bg(p.panel)
        .border_1()
        .border_color(p.border)
        .rounded(px(14.))
        .shadow_sm()
}
pub fn label(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_xs()
        .text_color(p.muted)
        .font_weight(gpui::FontWeight::MEDIUM)
        .child(text.into())
}
pub fn heading(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_size(px(23.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(p.text)
        .child(text.into())
}
pub fn text(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.into())
}
pub fn any(element: impl IntoElement) -> AnyElement {
    element.into_any_element()
}
