//! An outcome's trend (docs/design/hive.md §10): its measurements as a line
//! over time, with the target as a dashed one. Painted with GPUI paths. The
//! words beside it say the same numbers, for a screen reader here and for
//! everyone in the card around it.

use super::*;
use gpui::{Bounds, PathBuilder, canvas, fill, point, relative, size};
use halterio_proto::hive::{Better, HiveOutcome, OutcomePoint};

/// The chart's height, and what its line keeps clear of its edges: half of
/// the last measurement's dot.
const HEIGHT: f32 = 96.0;
const INSET: f32 = 5.0;
const LINE: f32 = 2.0;
const DOT: f32 = 8.0;
/// A label with at most this many measurements says each of them.
const SPOKEN: usize = 12;

/// Where the marks go, as fractions of the plot: across from the left, down
/// from the top.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Plot {
    pub line: Vec<(f32, f32)>,
    pub target: Option<f32>,
}

impl Plot {
    pub(super) fn of(points: &[OutcomePoint], target: Option<f64>) -> Self {
        let values = || points.iter().map(|point| point.value).chain(target);
        let low = values().fold(f64::INFINITY, f64::min);
        let high = values().fold(f64::NEG_INFINITY, f64::max);
        let span = high - low;
        // Nothing to compare: the line runs through the middle.
        let down = |value: f64| {
            if span > 0.0 {
                ((high - value) / span) as f32
            } else {
                0.5
            }
        };
        let start = points.first().map(|point| point.at.timestamp_millis());
        let end = points.last().map(|point| point.at.timestamp_millis());
        let time = match (start, end) {
            (Some(start), Some(end)) if end > start => Some((start, (end - start) as f64)),
            _ => None,
        };
        let steps = points.len().saturating_sub(1).max(1) as f32;
        let line = points
            .iter()
            .enumerate()
            .map(|(ix, point)| {
                let across = match time {
                    Some((start, span)) => {
                        (((point.at.timestamp_millis() - start) as f64 / span) as f32)
                            .clamp(0.0, 1.0)
                    }
                    None => ix as f32 / steps,
                };
                (across, down(point.value))
            })
            .collect();
        Self {
            line,
            target: target.filter(|_| !points.is_empty()).map(down),
        }
    }
}

/// "5 or less".
fn target_words(outcome: &HiveOutcome) -> Option<String> {
    let side = match outcome.better {
        Better::Lower => "or less",
        Better::Higher => "or more",
    };
    outcome
        .target
        .map(|target| format!("{} {side}", outcome.value(target)))
}

/// What the chart says without being seen.
pub(super) fn spoken(outcome: &HiveOutcome) -> String {
    let title = &outcome.title;
    let values: Vec<f64> = outcome.points.iter().map(|point| point.value).collect();
    let mut line = match values.as_slice() {
        [] => format!("{title}: not measured yet."),
        few if few.len() <= SPOKEN => {
            let few: Vec<String> = few.iter().map(|value| outcome.value(*value)).collect();
            format!("{title}: {}.", few.join(", "))
        }
        [first, .., last] => {
            let low = values.iter().copied().fold(f64::INFINITY, f64::min);
            let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            format!(
                "{title}: {} measurements, from {} to {}. Lowest {}, highest {}.",
                values.len(),
                outcome.value(*first),
                outcome.value(*last),
                outcome.value(low),
                outcome.value(high)
            )
        }
        [only] => format!("{title}: {}.", outcome.value(*only)),
    };
    if let Some(target) = target_words(outcome) {
        line.push_str(&format!(" Target {target}."));
    }
    line
}

fn day(at: DateTime<Utc>) -> SharedString {
    at.with_timezone(&chrono::Local)
        .format("%b %-d")
        .to_string()
        .into()
}

/// The trend and the dates under it. `None` before the first measurement.
pub(super) fn chart(outcome: &HiveOutcome, theme: &Theme) -> Option<AnyElement> {
    let (first, last) = (outcome.points.first()?, outcome.points.last()?);
    let plot = Plot::of(&outcome.points, outcome.target);
    let (line_color, target_color) = (theme.accent, theme.success);
    let level_color = crate::theme::hairline(0.12);
    // A strip over each measurement says its day and value on hover.
    let bounds: Vec<f32> = std::iter::once(0.0)
        .chain(plot.line.windows(2).map(|pair| (pair[0].0 + pair[1].0) / 2.0))
        .chain([1.0])
        .collect();
    let strips = outcome.points.iter().enumerate().map(|(ix, measured)| {
        let tip = format!("{} · {}", day(measured.at), outcome.value(measured.value));
        div()
            .id(("hive-outcome-point", ix))
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(bounds[ix]))
            .w(relative((bounds[ix + 1] - bounds[ix]).max(0.0)))
            .tooltip(crate::settings::widgets::text_tooltip(tip))
    });
    let drawn = plot.clone();
    let paint = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |(across, down): (f32, f32)| {
                let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                point(
                    bounds.left() + px(INSET + across * (width - 2.0 * INSET).max(0.0)),
                    bounds.top() + px(INSET + down * (height - 2.0 * INSET).max(0.0)),
                )
            };
            if let Some(down) = drawn.target {
                let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.0), px(5.0)]);
                path.move_to(point(bounds.left(), at((0.0, down)).y));
                path.line_to(point(bounds.right(), at((0.0, down)).y));
                if let Ok(path) = path.build() {
                    window.paint_path(path, target_color);
                }
            }
            // One measurement is a level, not a trend yet.
            if let [only] = drawn.line.as_slice() {
                let level = Bounds::new(
                    point(bounds.left(), at(*only).y - px(0.5)),
                    size(bounds.size.width, px(1.0)),
                );
                window.paint_quad(fill(level, level_color));
            }
            if drawn.line.len() > 1 {
                let mut path = PathBuilder::stroke(px(LINE));
                for (ix, mark) in drawn.line.iter().enumerate() {
                    if ix == 0 {
                        path.move_to(at(*mark));
                    } else {
                        path.line_to(at(*mark));
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, line_color);
                }
            }
            if let Some(last) = drawn.line.last() {
                let centre = at(*last);
                let dot = Bounds::new(
                    point(centre.x - px(DOT / 2.0), centre.y - px(DOT / 2.0)),
                    size(px(DOT), px(DOT)),
                );
                window.paint_quad(fill(dot, line_color).corner_radii(px(DOT / 2.0)));
            }
        },
    )
    .size_full();
    let target = outcome.target.map(|target| {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .w(px(16.0))
                    .border_t_1()
                    .border_dashed()
                    .border_color(target_color),
            )
            .child(SharedString::from(format!("target {}", outcome.value(target))))
    });
    let several = outcome.points.len() > 1;
    Some(
        div()
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .id("hive-outcome-chart")
                    .debug_selector(|| "hive-outcome-chart".into())
                    .role(gpui::Role::Image)
                    .aria_label(SharedString::from(spoken(outcome)))
                    .relative()
                    .w_full()
                    .h(px(HEIGHT))
                    .child(paint)
                    .children(strips),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_faint)
                    .child(day(first.at))
                    .children(target)
                    .when(several, |el| el.child(day(last.at))),
            )
            .into_any_element(),
    )
}
