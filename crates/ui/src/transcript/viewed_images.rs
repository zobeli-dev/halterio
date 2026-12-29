//! Images the agent opened (a `Read` of a screenshot, Codex's `imageView`),
//! kept in view as a thumbnail row under their tool group, the way T3 Code
//! shows them. The group can stay collapsed and the pictures still show; a
//! click opens one in the lightbox, a right click offers the image menu.
//!
//! Pixels come from [`crate::tool_images`]: the same bounded thumbnails the
//! expanded chips use, loaded from the agent's device and released when the
//! row leaves the transcript.

use super::*;
use crate::tool_images::{ImageKey, Loader, Thumb};

/// Thumbnail frame height; widths follow each image's aspect.
const THUMB_HEIGHT: f32 = 160.0;
const THUMB_MAX_WIDTH: f32 = 320.0;
const THUMB_GAP: f32 = 8.0;
/// Thumbnails per gallery. A turn that opens dozens of images shows the
/// first ones and a count; every one stays in its chip.
const MAX_THUMBS: usize = 12;

/// The distinct images the group's calls opened, in viewing order. Only
/// reads count: a written or printed image is output, not something the
/// agent looked at, and stays in its chip's preview.
pub(super) fn viewed_paths(tools: &[ToolItem]) -> Vec<SharedString> {
    let mut paths: Vec<SharedString> = Vec::new();
    for tool in tools {
        if tool.kind != ToolItemKind::Call || tool.is_error {
            continue;
        }
        let ToolCall::ReadFile { path } = &tool.call else {
            continue;
        };
        if crate::tool_images::is_image_path(path)
            && !crate::tool_images::is_remote_or_device_path(path)
            && !paths.iter().any(|known| known.as_ref() == path)
        {
            paths.push(path.clone().into());
        }
    }
    paths
}

/// The gallery row for a tool group, when its calls opened any images.
pub(super) fn row(group_id: &str, entry_id: &str, tools: &[ToolItem]) -> Option<Row> {
    let paths = viewed_paths(tools);
    if paths.is_empty() {
        return None;
    }
    let mut key = String::new();
    for path in &paths {
        key.push_str(path);
        key.push('\0');
    }
    Some(Row {
        id: format!("{group_id}#images").into(),
        version: fnv1a(key.as_bytes()),
        turn_start: false,
        kind: RowKind::ViewedImages {
            paths: paths.into(),
        },
        entry_id: entry_id.to_owned().into(),
        timestamp: None,
        copy_text: None,
        compact_fold: None,
    })
}

/// Read an image in full from the first device that has it. SVG is markup an
/// agent may have written: it comes back parsed and re-serialized (no
/// scripts or external resources), as previews render it.
pub(crate) async fn read_full_image(
    engine: &crate::state::EngineHandle,
    executor: &gpui::BackgroundExecutor,
    local: Option<&str>,
    devices: &[String],
    path: &str,
) -> Option<gpui::Image> {
    for device in devices {
        let target = (local != Some(device.as_str())).then_some(device.as_str());
        let Some((_, mime, bytes)) =
            crate::attachments::read_attachment_bytes(engine, executor, target, path, None).await
        else {
            continue;
        };
        let format = gpui::ImageFormat::from_mime_type(&mime)
            .or_else(|| crate::attachments::format_by_extension(std::path::Path::new(path)))
            .unwrap_or(gpui::ImageFormat::Png);
        let bytes = if format == gpui::ImageFormat::Svg {
            executor
                .spawn(async move {
                    usvg::Tree::from_data(&bytes, &crate::image_media::svg_options())
                        .map(|tree| tree.to_string(&usvg::WriteOptions::default()))
                })
                .await
                .ok()?
                .into_bytes()
        } else {
            bytes
        };
        return Some(gpui::Image::from_bytes(format, bytes));
    }
    None
}

impl Transcript {
    pub(super) fn render_viewed_images(
        &mut self,
        row_id: &SharedString,
        paths: &[SharedString],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (device, cwd) = self.image_host(cx);
        let shown = &paths[..paths.len().min(MAX_THUMBS)];
        let keys: Vec<ImageKey> = shown
            .iter()
            .map(|path| ImageKey {
                device: device.clone().unwrap_or_default(),
                path: crate::tool_images::resolve_path(path, cwd.as_deref()),
            })
            .collect();
        let loader = Loader {
            engine: device
                .as_ref()
                .and_then(|_| self.state.read(cx).engine().cloned()),
            local_device: self.state.read(cx).local_device_id.clone(),
        };
        let holder = SharedString::from(format!("{row_id}#d0"));
        let thumbs =
            self.tool_images
                .hold(&holder, keys.clone(), &loader, Self::tool_images_of, cx);
        let devices: Rc<[String]> = device.into_iter().collect();
        let all_failed = thumbs.iter().all(|thumb| matches!(thumb, Thumb::Failed));

        let mut gallery = div()
            .id(SharedString::from(format!("{row_id}-gallery")))
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(THUMB_GAP));
        if all_failed {
            let what = if shown.len() == 1 {
                "The image the agent opened is no longer available."
            } else {
                "The images the agent opened are no longer available."
            };
            return gallery
                .text_size(px(TOOL_TEXT_SIZE))
                .text_color(theme.text_faint)
                .child(what)
                .into_any_element();
        }
        for (ix, (key, thumb)) in keys.into_iter().zip(thumbs).enumerate() {
            let (image, aspect) = match thumb {
                // A file that's gone (a temp screenshot) leaves no hole.
                Thumb::Failed => continue,
                Thumb::Loading => (None, 4.0 / 3.0),
                Thumb::Ready { image, aspect } => (Some(image), aspect),
            };
            let width = (THUMB_HEIGHT * aspect).clamp(48.0, THUMB_MAX_WIDTH);
            let name = SharedString::from(file_badge_name(&key.path).to_owned());
            let mut frame = div()
                .id(SharedString::from(format!("{row_id}-img{ix}")))
                .w(px(width))
                .h(px(THUMB_HEIGHT))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .overflow_hidden()
                .border_1()
                .border_color(crate::theme::hairline(0.07))
                .bg(crate::theme::ink(0.035));
            if let Some(image) = image {
                let menu_path = key.path.clone();
                let menu_devices = devices.clone();
                let open_path = key.path.clone();
                let open_devices = devices.clone();
                let open_name = name.clone();
                let accent = theme.accent;
                frame = frame
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!("Open {name}")))
                    .tab_index(0)
                    .cursor_pointer()
                    .focus_visible(move |style| style.border_2().border_color(accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_viewed_image(
                            open_path.clone(),
                            open_name.clone(),
                            open_devices.to_vec(),
                            window,
                            cx,
                        );
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_image_menu(
                                menu_path.clone(),
                                menu_devices.to_vec(),
                                event.position,
                                None,
                                window,
                                cx,
                            );
                        }),
                    )
                    // Explicit dims: img layout honors intrinsic aspect over
                    // a percent height (see the attachment strip).
                    .child(
                        img(image)
                            .w(px(width - 2.0))
                            .h(px(THUMB_HEIGHT - 2.0))
                            .rounded(px(7.0))
                            .object_fit(ObjectFit::Contain),
                    );
            } else {
                frame = frame.aria_label(name);
            }
            gallery = gallery.child(frame);
        }
        let hidden = paths.len() - shown.len();
        if hidden > 0 {
            gallery = gallery.child(
                div()
                    .h(px(THUMB_HEIGHT))
                    .px(px(12.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .text_size(px(TOOL_TEXT_SIZE))
                    .text_color(theme.text_faint)
                    .child(format!("{hidden} more in the steps above")),
            );
        }
        gallery.into_any_element()
    }

    /// Open a viewed image at full size in the lightbox. The thumbnail is a
    /// bounded copy, so the original is read again from its device.
    fn open_viewed_image(
        &mut self,
        path: String,
        name: SharedString,
        devices: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        let return_focus = window.focused(cx);
        cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let image =
                read_full_image(&engine, &executor, local.as_deref(), &devices, &path).await;
            this.update_in(cx, |this, window, cx| match image {
                Some(image) => {
                    this.attachment_preview_return_focus = return_focus;
                    this.attachment_preview =
                        Some(crate::attachments::PreviewImage::new(name, Arc::new(image)));
                    window.focus(&this.attachment_preview_focus, cx);
                    cx.notify();
                }
                None => crate::toast::error(
                    cx,
                    "Couldn’t open the image. It may have been moved or deleted.",
                ),
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(feature = "ui-fixture")]
impl Transcript {
    /// Click the first thumbnail of the first gallery, as a user would.
    pub fn fixture_open_viewed_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.rows.iter().find_map(|row| match &row.kind {
            RowKind::ViewedImages { paths } => paths.first().cloned(),
            _ => None,
        }) else {
            return;
        };
        let (device, cwd) = self.image_host(cx);
        let path = crate::tool_images::resolve_path(&path, cwd.as_deref());
        let name = SharedString::from(file_badge_name(&path).to_owned());
        self.open_viewed_image(path, name, device.into_iter().collect(), window, cx);
    }

    /// The row index of the first gallery.
    pub fn fixture_first_gallery_row(&self) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| matches!(row.kind, RowKind::ViewedImages { .. }))
    }

    /// The lightbox's image name, while one is open.
    pub fn fixture_preview_name(&self) -> Option<SharedString> {
        self.attachment_preview
            .as_ref()
            .map(|preview| preview.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(call: ToolCall, is_error: bool) -> ToolItem {
        ToolItem {
            part_id: "p".into(),
            call,
            is_error,
            resolved: true,
            detail: None,
            invocation: None,
            output_ref: None,
            output_bytes: None,
            diff_ref: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
            kind: ToolItemKind::Call,
            images: Arc::new([]),
        }
    }

    fn read(path: &str) -> ToolCall {
        ToolCall::ReadFile { path: path.into() }
    }

    #[test]
    fn collects_distinct_image_reads_in_order() {
        let tools = vec![
            call(read("/repo/shots/sidebar.png"), false),
            call(read("/repo/notes.md"), false),
            call(read("/repo/shots/sidebar.png"), false),
            call(read("shots/topbar.JPG"), false),
            call(
                ToolCall::Exec {
                    command: "open /repo/shots/other.png".into(),
                },
                false,
            ),
            call(
                ToolCall::WriteFile {
                    path: "/repo/out.png".into(),
                    content: None,
                },
                false,
            ),
        ];
        let paths: Vec<String> = viewed_paths(&tools).iter().map(|p| p.to_string()).collect();
        assert_eq!(paths, ["/repo/shots/sidebar.png", "shots/topbar.JPG"]);
    }

    #[test]
    fn failed_and_remote_reads_are_left_out() {
        let tools = vec![
            call(read("/repo/missing.png"), true),
            call(read(r"\\host\share\shot.png"), false),
        ];
        assert!(viewed_paths(&tools).is_empty());
        assert!(row("e#g0", "e", &tools).is_none());
    }

    fn assistant(status: MessageStatus, parts: Vec<MessagePart>) -> SessionMessageEntry {
        SessionMessageEntry {
            id: "a1".into(),
            role: MessageRole::Assistant,
            parts,
            created_at: 0,
            device_id: "dev".into(),
            status: Some(status),
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn part(id: &str, call: ToolCall) -> MessagePart {
        MessagePart::Tool {
            id: id.into(),
            call,
            is_error: false,
            resolved: true,
            output: None,
            diff: None,
            output_ref: None,
            output_bytes: None,
            diff_ref: None,
            diff_stats: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
        }
    }

    fn text(id: &str, text: &str) -> MessagePart {
        MessagePart::Text {
            id: id.into(),
            text: text.into(),
        }
    }

    fn rows(status: MessageStatus, compact: bool) -> Vec<Row> {
        let entry = assistant(
            status,
            vec![
                part("t1", read("/repo/shots/home.png")),
                part("t2", read("/repo/src/main.rs")),
                text("n1", "Now the second screen."),
                part("t3", read("/repo/shots/settings.png")),
                text("r1", "Both screens look right."),
            ],
        );
        rows_for_entry(&entry, false, compact, &mut |_, text| {
            Arc::new(parse_full(text))
        })
    }

    fn kinds(rows: &[&Row]) -> Vec<&'static str> {
        rows.iter()
            .map(|row| match &row.kind {
                RowKind::ToolGroup { .. } => "group",
                RowKind::ViewedImages { .. } => "images",
                RowKind::Markdown { .. } | RowKind::LiveMarkdown { .. } => "text",
                _ => "other",
            })
            .collect()
    }

    fn gallery_paths(row: &Row) -> Vec<String> {
        let RowKind::ViewedImages { paths } = &row.kind else {
            panic!("expected a gallery, got {}", row.id);
        };
        paths.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn each_tool_group_shows_the_images_it_opened_under_it() {
        let rows = rows(MessageStatus::Complete, false);
        let all: Vec<&Row> = rows.iter().collect();
        assert_eq!(
            kinds(&all),
            ["group", "images", "text", "group", "images", "text"]
        );
        assert_eq!(gallery_paths(&rows[1]), ["/repo/shots/home.png"]);
        assert_eq!(gallery_paths(&rows[4]), ["/repo/shots/settings.png"]);
        assert_eq!(rows[1].id.as_ref(), "a1#g0#images");
    }

    #[test]
    fn compact_turns_show_live_images_under_the_closed_fold() {
        let rows = rows(MessageStatus::Streaming, true);
        let visible: Vec<&Row> = rows
            .iter()
            .filter(|row| row.compact_fold.is_none())
            .collect();
        assert_eq!(kinds(&visible), ["group", "images"]);
        assert_eq!(
            gallery_paths(visible[1]),
            ["/repo/shots/home.png", "/repo/shots/settings.png"]
        );
        // Opening the fold doesn't show them twice, and the gallery stays
        // after the work.
        assert!(
            rows.iter()
                .filter(|row| row.compact_fold.is_some())
                .all(|row| !matches!(row.kind, RowKind::ViewedImages { .. }))
        );
        assert!(matches!(
            rows.last().map(|row| &row.kind),
            Some(RowKind::ViewedImages { .. })
        ));
    }

    #[test]
    fn settled_compact_turns_keep_images_inside_the_fold() {
        let rows = rows(MessageStatus::Complete, true);
        let visible: Vec<&Row> = rows
            .iter()
            .filter(|row| row.compact_fold.is_none())
            .collect();
        assert_eq!(kinds(&visible), ["group", "text"]);
        let folded: Vec<&Row> = rows
            .iter()
            .filter(|row| row.compact_fold.is_some())
            .collect();
        assert_eq!(
            kinds(&folded),
            ["group", "images", "text", "group", "images"]
        );
    }

    #[test]
    fn row_version_follows_its_paths() {
        let one = row("e#g0", "e", &[call(read("/a.png"), false)]).unwrap();
        let same = row("e#g0", "e", &[call(read("/a.png"), false)]).unwrap();
        let two = row(
            "e#g0",
            "e",
            &[call(read("/a.png"), false), call(read("/b.png"), false)],
        )
        .unwrap();
        assert_eq!(one.id.as_ref(), "e#g0#images");
        assert_eq!(one.version, same.version);
        assert_ne!(one.version, two.version);
    }
}
