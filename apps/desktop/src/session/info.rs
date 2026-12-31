//! A panel over the picture that tells how the session is going.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::{
    Bounds, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels, Point, SharedString,
    Styled, canvas, div, fill, point, px, rgba, size,
};
use zestrel_session::Info;

use crate::theme;

/// How much of the past the graph shows.
const SPAN: Duration = Duration::from_secs(60);
/// Rates are the average over this long, so they can be read.
const RATE_SPAN: Duration = Duration::from_secs(2);
const WIDTH: Pixels = px(268.);
const GRAPH_HEIGHT: f32 = 44.;
/// The graph never shows less than this many milliseconds, or tiny changes would look big.
const LEAST_HEIGHT: f32 = 20.;

/// What was measured lately.
#[derive(Default)]
pub struct History(VecDeque<(Instant, Info)>);

impl History {
    pub fn add(&mut self, info: Info, now: Instant) {
        while (self.0.front()).is_some_and(|(at, _)| now.duration_since(*at) > SPAN) {
            self.0.pop_front();
        }
        self.0.push_back((now, info));
    }

    pub fn last(&self) -> Option<&Info> {
        self.0.back().map(|(_, info)| info)
    }

    /// How much something grows in a second.
    fn rate(&self, count: impl Fn(&Info) -> u64) -> f64 {
        let Some((end, last)) = self.0.back() else { return 0. };
        let recent = self.0.iter().find(|(at, _)| end.duration_since(*at) <= RATE_SPAN);
        let Some((start, first)) = recent else { return 0. };
        let seconds = end.duration_since(*start).as_secs_f64();
        match seconds > 0. {
            true => count(last).saturating_sub(count(first)) as f64 / seconds,
            false => 0.,
        }
    }

    /// Where the points of the graph are, from 0 to 1, with 0 at the left and at the top.
    fn points(&self, highest: f32) -> Vec<(f32, f32)> {
        let Some((end, _)) = self.0.back() else {
            return Vec::new();
        };
        let points = self.0.iter().map(|(at, info)| {
            let age = end.duration_since(*at).as_secs_f32() / SPAN.as_secs_f32();
            (1. - age.min(1.), 1. - (milliseconds(info) / highest).min(1.))
        });
        points.collect()
    }

    fn longest(&self) -> f32 {
        self.0.iter().map(|(_, info)| milliseconds(info)).fold(0., f32::max)
    }
}

pub fn milliseconds(info: &Info) -> f32 {
    info.round_trip.as_secs_f32() * 1000.
}

/// Neighbors answer in less than a millisecond.
pub fn short(milliseconds: f32) -> String {
    let digits = usize::from(milliseconds < 10.);
    format!("{milliseconds:.digits$} ms")
}

/// What only the window knows.
pub struct Sizes {
    /// The other computer's monitor.
    pub monitor: Option<(u32, u32)>,
    /// Where the picture appears, in this computer's pixels.
    pub here: (u32, u32),
}

pub fn panel(history: &History, sizes: &Sizes) -> gpui_kit::Stateful<Div> {
    let panel = div()
        .id("session info")
        .relative()
        .occlude()
        .cursor_default()
        .flex()
        .flex_col()
        .gap(px(8.))
        .w(WIDTH)
        .p(px(12.))
        .bg(theme::night())
        .text_size(px(12.))
        .line_height(px(17.));
    let Some(info) = history.last() else {
        return panel.child("Measuring…");
    };
    let megabytes = |count: fn(&Info) -> u64| format!("{:.2} MB/s", history.rate(count) / 1e6);
    let pixels = |(width, height): (u32, u32)| format!("{width} × {height}");
    let some = |has: bool, text: String| if has { text } else { "–".to_owned() };
    let numbers = &info.host;
    let longest = history.longest();
    let graph = div()
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .child(
                    div()
                        .font_family(theme::DISPLAY)
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(18.))
                        .line_height(px(24.))
                        .child(short(milliseconds(info))),
                )
                .child(quiet(format!("At most {} in a minute", short(longest)))),
        )
        .child(graph(history, longest.max(LEAST_HEIGHT)));
    let rows = [
        ("Received", megabytes(|info| info.received)),
        ("Sent", megabytes(|info| info.sent)),
        (
            "Pictures",
            format!("{:.0} per second", history.rate(|info| info.pictures)),
        ),
        ("Its screen", sizes.monitor.map_or("–".to_owned(), pixels)),
        ("Video", pixels((info.size.0.into(), info.size.1.into()))),
        ("This window", pixels(sizes.here)),
        (
            "Encoding",
            some(numbers.encode_ms > 0., format!("{:.1} ms", numbers.encode_ms)),
        ),
        ("Decoding", format!("{:.1} ms", info.show_ms)),
        (
            "Video limit",
            some(
                numbers.bits_per_second > 0,
                format!("{:.1} Mbit/s", f64::from(numbers.bits_per_second) / 1e6),
            ),
        ),
        ("Lost packets", format!("{:.1} %", info.loss * 100.)),
        ("Repaired, unusable", format!("{}, {}", info.repaired, info.unusable)),
        (
            "Way",
            if info.is_relayed { "Through the relay" } else { "Direct" }.to_owned(),
        ),
        ("Codec", "H.264".to_owned()),
        ("Its card", some(!numbers.card.is_empty(), numbers.card.clone())),
        ("This card", some(!info.card.is_empty(), info.card.clone())),
    ];
    let rows = rows.into_iter().map(|(name, value)| {
        div()
            .flex()
            .justify_between()
            .gap(px(12.))
            .child(quiet(name).flex_none())
            .child(div().min_w_0().truncate().child(value))
    });
    panel.child(graph).child(div().flex().flex_col().children(rows))
}

fn quiet(text: impl Into<SharedString>) -> Div {
    div().text_color(theme::haze()).child(text.into())
}

/// How long packets took in the last minute.
fn graph(history: &History, highest: f32) -> impl IntoElement + use<> {
    let points = history.points(highest);
    canvas(
        |_, _, _| {},
        move |area: Bounds<Pixels>, (), window, _| {
            // Room for the thickness of the line.
            let area = area.inset(px(1.5));
            for part in [0., 0.5, 1.] {
                let line = Bounds::new(
                    point(area.left(), area.top() + area.size.height * part),
                    size(area.size.width, px(1.)),
                );
                window.paint_quad(fill(line, rgba(0xffffff1a)));
            }
            let place = |(x, y): (f32, f32)| -> Point<Pixels> {
                area.origin + point(area.size.width * x, area.size.height * y)
            };
            let mut points = points.into_iter().map(place);
            let mut path = PathBuilder::stroke(px(2.));
            let Some(first) = points.next() else { return };
            path.move_to(first);
            points.for_each(|next| path.line_to(next));
            if let Ok(path) = path.build() {
                window.paint_path(path, theme::ember());
            }
        },
    )
    .mt(px(6.))
    .w_full()
    .h(px(GRAPH_HEIGHT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_and_points_come_from_the_recent_past() {
        let mut history = History::default();
        let start = Instant::now();
        for second in 0..100u64 {
            let info = Info {
                round_trip: Duration::from_millis(10),
                received: second * second * 1000,
                ..Info::default()
            };
            history.add(info, start + Duration::from_secs(second));
        }
        // From 97 to 99 seconds.
        assert_eq!(history.rate(|info| info.received), (99. * 99. - 97. * 97.) * 1000. / 2.);
        assert_eq!(history.0.len(), 61);
        let points = history.points(20.);
        assert_eq!((points[0], points[60]), ((0., 0.5), (1., 0.5)));
    }
}
