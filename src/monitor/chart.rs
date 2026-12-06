use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::plot::label::{PlotLabel, TEXT_HEIGHT, TEXT_SIZE, Text};
use gpui_kit::component::plot::scale::{Scale as _, ScaleLinear};
use gpui_kit::component::plot::shape::{Area, Line};
use gpui_kit::component::plot::{AxisText, Curve, Grid, IntoPlot, Plot, PlotAxis, axis_gutter};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{
    App, Bounds, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    RenderOnce, StatefulInteractiveElement as _, Styled as _, TextAlign, Window, div,
    linear_color_stop, linear_gradient, point, px,
};

use super::{HostMonitor, LoadSample};

/// An area chart of the one-minute load average over the last ten minutes, with the latest
/// averages above it.
///
/// When the load exceeds the host's core count, the count is drawn as a red line.
#[derive(IntoElement)]
pub struct LoadChart {
    id: ElementId,
    /// The samples to plot, oldest first; there must be at least one.
    samples: Vec<LoadSample>,
    /// The host's number of cores, if known.
    processor_count: Option<u32>,
}

impl LoadChart {
    pub fn new(
        id: impl Into<ElementId>,
        samples: impl IntoIterator<Item = LoadSample>,
        processor_count: Option<u32>,
    ) -> Self {
        Self {
            id: id.into(),
            samples: samples.into_iter().collect(),
            processor_count,
        }
    }

    /// The core count, when any plotted load exceeds it.
    pub fn overloaded_processor_count(&self) -> Option<u32> {
        let count = self.processor_count?;
        self.samples
            .iter()
            .any(|sample| sample.load.one_minute > f64::from(count))
            .then_some(count)
    }

    /// The latest averages, as the line above the chart reads them.
    pub fn summary(&self) -> String {
        let Some(latest) = self.samples.last() else {
            return String::new();
        };
        let load = latest.load;
        let averages = format!(
            "Load average {:.2}, {:.2}, {:.2}",
            load.one_minute, load.five_minutes, load.fifteen_minutes
        );
        match self.processor_count {
            Some(count) => format!("{averages} on {}", describe_cores(count)),
            None => averages,
        }
    }
}

impl RenderOnce for LoadChart {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let summary = self.summary();
        let plot = LoadPlot {
            overloaded_processor_count: self.overloaded_processor_count(),
            samples: self.samples,
            line: cx.theme().chart_1,
            danger: cx.theme().danger,
            muted: cx.theme().muted_foreground,
            grid: cx.theme().border,
        };
        v_flex()
            .gap_1p5()
            .child(
                div()
                    .id(self.id)
                    .tooltip(|window, cx| {
                        Tooltip::new("Over the last 1, 5 and 15 minutes").build(window, cx)
                    })
                    .child(summary),
            )
            .child(div().h_40().w_full().child(plot))
    }
}

/// The plot itself: time across the last [`HostMonitor::HISTORY`], ending at the latest
/// sample so the plot fills from the right, and load up the side.
#[derive(IntoPlot)]
struct LoadPlot {
    samples: Vec<LoadSample>,
    overloaded_processor_count: Option<u32>,
    line: Hsla,
    danger: Hsla,
    muted: Hsla,
    grid: Hsla,
}

/// The distance between labelled times on the x axis.
const TIME_STEP: Duration = Duration::from_secs(2 * 60);

impl Plot for LoadPlot {
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Some(latest) = self.samples.last() else {
            return;
        };
        let width = bounds.size.width.as_f32();
        let height = bounds.size.height.as_f32() - axis_gutter(px(TEXT_SIZE));
        let end = latest.at;
        let start = end.checked_sub(HostMonitor::HISTORY).unwrap_or(UNIX_EPOCH);
        let x = move |at: SystemTime| {
            let offset = at.duration_since(start).unwrap_or_default();
            (offset.as_secs_f32() / HostMonitor::HISTORY.as_secs_f32()) * width
        };

        let highest = self
            .samples
            .iter()
            .map(|sample| sample.load.one_minute)
            .chain(self.overloaded_processor_count.map(f64::from))
            .fold(0.0, f64::max);
        let y_ticks = value_ticks(highest);
        let top = y_ticks.last().copied().unwrap_or(1.0);
        let y = ScaleLinear::new(vec![0.0, top], [height, TEXT_HEIGHT]);
        let y_of = move |value: f64| y.tick(&value).unwrap_or(height);

        // Grid: a line at each labelled load, and at every other minute.
        let times = time_ticks(start, end);
        Grid::new()
            .x(times.iter().map(|&at| x(at)))
            .y(y_ticks.iter().map(|&value| y_of(value)))
            .stroke(self.grid)
            .dash_array(&[px(4.), px(2.)])
            .paint(&bounds, window);
        PlotAxis::new()
            .x(height)
            .x_label(times.iter().map(|&at| {
                AxisText::new(clock_time(at), x(at), self.muted).align(TextAlign::Center)
            }))
            .stroke(self.grid)
            .paint(&bounds, window, cx);
        PlotLabel::new(
            y_ticks
                .iter()
                .skip(1)
                .map(|&value| {
                    Text::new(
                        format_load(value),
                        point(width, y_of(value) - TEXT_HEIGHT),
                        self.muted,
                    )
                    .align(TextAlign::Right)
                })
                .collect(),
        )
        .paint(&bounds, window, cx);

        let points: Vec<(f32, f32)> = self
            .samples
            .iter()
            .map(|sample| (x(sample.at), y_of(sample.load.one_minute)))
            .collect();
        Area::new()
            .data(points.clone())
            .x(|&(x, _)| Some(x))
            .y0(height)
            .y1(|&(_, y)| Some(y))
            .fill(linear_gradient(
                180.,
                linear_color_stop(self.line.opacity(0.4), 0.),
                linear_color_stop(self.line.opacity(0.05), 1.),
            ))
            .curve(Curve::Linear)
            .paint(&bounds, window);
        Line::new()
            .data(points)
            .x(|&(x, _)| Some(x))
            .y(|&(_, y)| Some(y))
            .stroke(self.line)
            .stroke_width(px(1.5))
            .curve(Curve::Linear)
            .paint(&bounds, window);

        if let Some(cores) = self.overloaded_processor_count {
            let cores_y = y_of(f64::from(cores));
            Line::new()
                .data([(0.0, cores_y), (width, cores_y)])
                .x(|&(x, _)| Some(x))
                .y(|&(_, y)| Some(y))
                .stroke(self.danger)
                .stroke_width(px(1.5))
                .curve(Curve::Linear)
                .paint(&bounds, window);
            PlotLabel::new(vec![Text::new(
                describe_cores(cores),
                point(0.0, cores_y - TEXT_HEIGHT - 2.0),
                self.danger,
            )])
            .paint(&bounds, window, cx);
        }
    }
}

/// The times to label between `start` and `end`: every [`TIME_STEP`] on the clock.
fn time_ticks(start: SystemTime, end: SystemTime) -> Vec<SystemTime> {
    let step = TIME_STEP.as_secs();
    let since_epoch = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let first = since_epoch(start).div_ceil(step) * step;
    (first..=since_epoch(end))
        .step_by(step as usize)
        .map(|secs| UNIX_EPOCH + Duration::from_secs(secs))
        .collect()
}

/// Evenly spaced loads from zero to just above `highest`, at most five, on a round step.
fn value_ticks(highest: f64) -> Vec<f64> {
    let highest = highest.max(0.5);
    let step = [
        0.25, 0.5, 1.0, 2.0, 2.5, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0,
    ]
    .into_iter()
    .find(|step| (highest / step).ceil() <= 4.0)
    .unwrap_or_else(|| (highest / 4.0).ceil());
    let count = (highest / step).ceil() as usize;
    (0..=count).map(|i| i as f64 * step).collect()
}

fn format_load(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

fn clock_time(at: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(at)
        .format("%H:%M")
        .to_string()
}

fn describe_cores(count: u32) -> String {
    if count == 1 {
        "1 core".into()
    } else {
        format!("{count} cores")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::LoadAverage;

    fn samples(loads: &[f64]) -> Vec<LoadSample> {
        loads
            .iter()
            .map(|&one| LoadSample {
                at: SystemTime::now(),
                load: LoadAverage::new(one, 0.5, 0.25),
            })
            .collect()
    }

    #[test]
    fn marks_core_count_only_when_load_exceeds_it() {
        assert_eq!(
            LoadChart::new("c", samples(&[1.0, 4.0]), Some(4)).overloaded_processor_count(),
            None
        );
        assert_eq!(
            LoadChart::new("c", samples(&[1.0, 4.01, 2.0]), Some(4)).overloaded_processor_count(),
            Some(4)
        );
        assert_eq!(
            LoadChart::new("c", samples(&[9.0]), None).overloaded_processor_count(),
            None
        );
    }

    #[test]
    fn summarises_the_latest_averages() {
        assert_eq!(
            LoadChart::new("c", samples(&[2.0, 1.0]), Some(1)).summary(),
            "Load average 1.00, 0.50, 0.25 on 1 core"
        );
        assert_eq!(
            LoadChart::new("c", samples(&[1.234]), None).summary(),
            "Load average 1.23, 0.50, 0.25"
        );
    }

    #[test]
    fn labels_every_other_minute_on_the_clock() {
        let start = UNIX_EPOCH + Duration::from_secs(1_000_000_030);
        let ticks = time_ticks(start, start + HostMonitor::HISTORY);
        assert_eq!(ticks.len(), 5);
        for tick in ticks {
            assert_eq!(tick.duration_since(UNIX_EPOCH).unwrap().as_secs() % 120, 0);
        }
    }

    #[test]
    fn rounds_the_load_axis_up_to_a_round_step() {
        assert_eq!(value_ticks(0.0), [0.0, 0.25, 0.5]);
        assert_eq!(value_ticks(0.6), [0.0, 0.25, 0.5, 0.75]);
        assert_eq!(value_ticks(3.2), [0.0, 1.0, 2.0, 3.0, 4.0]);
        assert_eq!(value_ticks(9.0), [0.0, 2.5, 5.0, 7.5, 10.0]);
        assert_eq!(value_ticks(4000.0), [0.0, 1000.0, 2000.0, 3000.0, 4000.0]);
    }
}
