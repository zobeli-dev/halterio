//! IM43: what the Files editor shows for a PDF.
//!
//! The plan was to render pages with hayro, a pure-Rust PDF rasterizer, into
//! the image viewer. Measured on 2026-11-20 (hayro 0.9.0 with only its
//! standard fonts, Linux x86_64, the release profile: fat LTO, one codegen
//! unit, opt-level "s", stripped), it adds about 4.4 MB to a binary that
//! already links `image`, `kurbo` and `moxcms` the way the app does: over the
//! 2 MB the plan allowed. So a PDF gets this panel instead of "Binary files
//! cannot be previewed": the file's name and, when the file is on this
//! computer, a button that opens it in the system's default app (the same
//! launcher the toolbar's "Open in…" menu uses). A PDF on another computer
//! can only be opened there.
use std::path::PathBuf;

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};

use super::FilesSurface;
use crate::{
    external_apps::{self, OpenApp},
    icons::{self, icon},
    settings::widgets::{ActionTone, action_button},
    theme::Theme,
};

pub(super) fn is_pdf(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("pdf"))
}

/// The panel's message: where the file can be opened.
pub(super) fn pdf_message(on_this_computer: bool) -> &'static str {
    if on_this_computer {
        "PDFs can’t be shown here yet. Open it in your default app to read it."
    } else {
        "PDFs can’t be shown here yet. This one is on another computer, so open it there."
    }
}

impl FilesSurface {
    pub(super) fn render_pdf_panel(
        &self,
        path: &str,
        // Where the file is on this computer; `None` on another one.
        system_path: Option<PathBuf>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name: SharedString = path
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(path)
            .to_string()
            .into();
        div()
            .id("files-pdf-panel")
            .debug_selector(|| "files-pdf-panel".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .px(px(24.0))
            .text_center()
            .child(
                crate::file_icons::icon(
                    crate::file_icons::FileIconIdentity::file(path),
                    theme.appearance,
                )
                .size(px(28.0))
                .flex_none(),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(name),
            )
            .child(
                div()
                    .max_w(px(360.0))
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(pdf_message(system_path.is_some())),
            )
            .when_some(system_path, |panel, system_path| {
                panel.child(
                    action_button(theme, ActionTone::Filled)
                        .id("files-pdf-open-default")
                        .debug_selector(|| "files-pdf-open-default".into())
                        .mt(px(4.0))
                        .child(
                            icon(icons::ARROW_UP_RIGHT)
                                .size(px(crate::surface_chrome::ICON_SIZE))
                                .text_color(theme.text_muted),
                        )
                        .child("Open in default app")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            if let Err(message) =
                                external_apps::open(OpenApp::DefaultApp, &system_path, cx)
                            {
                                crate::toast::show(cx, crate::toast::ToastKind::Error, message);
                            }
                        })),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pdf_paths_are_pdfs() {
        for path in ["a.pdf", "docs/Spec.PDF", "/outside/report.Pdf"] {
            assert!(is_pdf(path), "{path}");
        }
        for path in ["a.pdf.txt", "pdf", "a.md", "a.pdfx"] {
            assert!(!is_pdf(path), "{path}");
        }
    }

    fn pdf_surface<'a>(
        cx: &'a mut gpui::TestAppContext,
        device: Option<&str>,
    ) -> &'a mut gpui::VisualTestContext {
        use gpui::AppContext as _;
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::dark());
        });
        let path = "docs/spec.pdf";
        let device = device.map(str::to_string);
        let (_, cx) = cx.add_window_view(move |_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            let mut surface = FilesSurface::new_editor(
                state,
                "chat".into(),
                path.into(),
                false,
                1000,
                13.0,
                false,
                false,
                cx,
            );
            surface.request_context = Some(super::super::client::FilesRequestContext {
                target: halterio_proto::WorkspaceTarget {
                    chat_id: Some("chat".into()),
                    space_id: None,
                    checkout_path: None,
                },
                target_device_id: device,
                cwd: "/workspace".into(),
                checkout_id: Some("checkout".into()),
            });
            let mut document = super::super::document::FileDocument::loading(
                super::super::document::DocumentKey {
                    chat_id: "chat".into(),
                    checkout_id: Some("checkout".into()),
                    path: path.into(),
                },
            );
            // What the engine answers for a PDF: binary, no text.
            document.set_loaded(halterio_proto::WorkspaceFileText {
                checkout_id: "checkout".into(),
                path: path.into(),
                text: None,
                content_hash: None,
                size: 48_213,
                modified_at: None,
                encoding: halterio_proto::WorkspaceTextEncoding::Binary,
                line_ending: None,
                read_only_reason: Some(halterio_proto::WorkspaceReadOnlyReason::Binary),
                truncated: false,
            });
            surface.preview.documents.insert(path.into(), document);
            // Loaded already, so this only makes it the active file.
            surface.open_file(path.into(), cx);
            surface
        });
        cx.update(|window, cx| window.draw(cx).clear());
        cx
    }

    #[gpui::test]
    fn a_local_pdf_offers_its_default_app(cx: &mut gpui::TestAppContext) {
        let cx = pdf_surface(cx, None);
        assert!(cx.debug_bounds("files-pdf-panel").is_some());
        assert!(cx.debug_bounds("files-pdf-open-default").is_some());
    }

    #[gpui::test]
    fn a_pdf_on_another_computer_has_no_open_button(cx: &mut gpui::TestAppContext) {
        let cx = pdf_surface(cx, Some("other-device"));
        assert!(cx.debug_bounds("files-pdf-panel").is_some());
        assert!(cx.debug_bounds("files-pdf-open-default").is_none());
    }

    #[test]
    fn the_message_says_where_the_pdf_can_be_opened() {
        assert!(pdf_message(true).contains("default app"));
        assert!(pdf_message(false).contains("another computer"));
    }
}
