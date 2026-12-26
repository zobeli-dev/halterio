//! IM43: the Files editor's viewers on made-up files, no engine.
//!
//! - default: `data/orders.csv` as a table (sticky header, quoted commas, a
//!   cell with a line break, a short row, right-aligned numbers, 400 rows).
//! - `HALTERIO_VIEWERS_RAW`: the same file as raw text.
//! - `HALTERIO_VIEWERS_TSV`: a TSV file instead.
//! - `HALTERIO_VIEWERS_PDF`: `docs/spec.pdf`, a PDF on this computer, with
//!   its "Open in default app" button; `HALTERIO_VIEWERS_REMOTE` puts it on
//!   another computer.
//! - `HALTERIO_VIEWERS_WIDE`: a 5,000-column matrix (only the first columns
//!   are drawn, with a notice).
//! - `HALTERIO_PALETTE_LIGHT`: the light appearance.
//!
//! On Linux, grab the window with `xwd` under Xvfb + openbox.
//!
//! `cargo run -p halterio-ui --example files-viewers-fixture --features files-viewers-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;

/// The pane's background, as the window around the editor paints it.
struct Fixture {
    files: Entity<files::FilesSurface>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.files.clone())
    }
}

fn orders_csv() -> String {
    let mut csv = String::from(
        "\u{feff}order_id,customer,city,items,total,status,note\r\n\
         1001,\"Smith, Jane\",Zürich,3,149.90,shipped,\r\n\
         1002,Okafor Ltd,Lagos,12,\"1,204.00\",shipped,\"Leave at the \"\"back\"\" door\"\r\n\
         1003,Nakamura,Ōsaka,1,9.50,pending,\"Two lines:\nsecond line\"\r\n\
         1004,Short row,Lyon\r\n",
    );
    let cities = [
        "Berlin",
        "Austin",
        "São Paulo",
        "Toronto",
        "Nairobi",
        "Hanoi",
    ];
    let statuses = ["shipped", "pending", "returned", "cancelled"];
    for n in 5..400 {
        csv.push_str(&format!(
            "{},Customer {},{},{},{:.2},{},\r\n",
            1000 + n,
            n * 7 % 113,
            cities[n % cities.len()],
            n % 17 + 1,
            (n * 37 % 997) as f64 + 0.25,
            statuses[n % statuses.len()],
        ));
    }
    csv
}

fn metrics_tsv() -> String {
    let mut tsv = String::from("metric\tp50 ms\tp95 ms\tsamples\tcomment\n");
    for (n, name) in ["cold start", "open file", "send", "resize", "scroll"]
        .iter()
        .enumerate()
    {
        tsv.push_str(&format!(
            "{name}\t{}\t{}\t{}\tmeasured on the bench, run {}\n",
            12 + n * 9,
            40 + n * 23,
            1000 + n * 250,
            n + 1
        ));
    }
    tsv
}

fn wide_csv() -> String {
    let columns = 5_000;
    let header: Vec<String> = (0..columns).map(|i| format!("g{i}")).collect();
    let mut csv = format!("{}\n", header.join(","));
    for row in 0..60 {
        let values: Vec<String> = (0..columns)
            .map(|i| format!("{:.2}", ((row * 31 + i * 7) % 1000) as f64 / 100.0))
            .collect();
        csv.push_str(&values.join(","));
        csv.push('\n');
    }
    csv
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let raw = std::env::var_os("HALTERIO_VIEWERS_RAW").is_some();
    let pdf = std::env::var_os("HALTERIO_VIEWERS_PDF").is_some();
    let remote = std::env::var_os("HALTERIO_VIEWERS_REMOTE").is_some();
    let (path, text) = if pdf {
        ("docs/spec.pdf", String::new())
    } else if std::env::var_os("HALTERIO_VIEWERS_WIDE").is_some() {
        ("data/matrix.csv", wide_csv())
    } else if std::env::var_os("HALTERIO_VIEWERS_TSV").is_some() {
        ("bench/metrics.tsv", metrics_tsv())
    } else {
        ("data/orders.csv", orders_csv())
    };
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = settings::UiSettings::default();
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family.clone(),
                settings.ui_font_size,
                settings.terminal_font_family.clone(),
                settings.terminal_font_size,
                settings.code_font_family.clone(),
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data.clone(), cx);
            appearance::init(
                if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.local_device_id = Some("local".into());
                s
            });
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(980.), px(620.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    let files = cx.new(|cx| {
                        let mut files = files::FilesSurface::new_editor(
                            state,
                            "fixture".into(),
                            path.into(),
                            false,
                            1000,
                            13.0,
                            false,
                            false,
                            cx,
                        );
                        if pdf {
                            files.fixture_open_binary(path, remote, cx);
                        } else {
                            files.fixture_open_text(path, text, raw, cx);
                        }
                        files
                    });
                    cx.new(|_| Fixture { files })
                },
            )
            .expect("open the viewers fixture");
            cx.activate(true);
        });
    Ok(())
}
