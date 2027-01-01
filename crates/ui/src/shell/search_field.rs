//! Single-line shell searches. The containing menu owns arrows and Enter.

use super::*;

pub(super) fn input(placeholder: &'static str, cx: &mut Context<Shell>) -> Entity<ComposerInput> {
    cx.new(|cx| {
        ComposerInput::with_context(placeholder, "PaletteSearch", cx)
            .with_single_line()
            .with_accessibility_role(gpui::Role::SearchInput)
    })
}

/// Keep the search open and ready for the next query. `set_text` emits the
/// same edit event as typing, so it also cancels outstanding searches.
pub(super) fn clear_button(
    id: &'static str,
    label: &'static str,
    input: Entity<ComposerInput>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    popover::keyboard_button(div(), theme)
        .id(id)
        .debug_selector(move || id.into())
        .aria_label(label)
        .flex_none()
        .size(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|style| style.bg(theme.glass_hover()))
        .tooltip(move |_, cx| cx.new(|_| SurfaceTabTooltip { text: label.into() }).into())
        .on_click(move |_, window, cx| {
            input.update(cx, |input, cx| input.set_text("", cx));
            window.focus(&input.focus_handle(cx), cx);
            cx.stop_propagation();
        })
        .child(
            icon(icons::CLOSE)
                .size(px(14.0))
                .text_color(theme.text_muted),
        )
}
