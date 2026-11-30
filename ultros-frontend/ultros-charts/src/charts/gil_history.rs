//! Gil balance-over-time and daily net profit/loss chart layouts.
//! Pure `Scene` builders consumed by the Leptos SVG renderer on `/profile/gil`.

use ultros_api_types::gil::{GilBalancePoint, GilCharacterSeries, GilDailyNet};

use crate::scale::{LinearScale, TimeScale, short_gil_i64};
use crate::scene::{Color, Node, Scene, Stroke, TextAnchor};
use crate::svg::rects_path_d;
use crate::theme::Theme;

#[derive(Clone, Debug)]
pub struct GilChartOptions {
    pub width: f32,
    pub height: f32,
    pub label_offset_minutes: i32,
    pub theme: Theme,
}

impl Default for GilChartOptions {
    fn default() -> Self {
        Self {
            width: 760.0,
            height: 260.0,
            label_offset_minutes: 0,
            theme: Theme::site(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GilSeriesLegend {
    pub character_id: String,
    pub name: String,
    pub color: Color,
    pub latest_gil: i64,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GilBalanceChartModel {
    pub scene: Scene,
    pub legend: Vec<GilSeriesLegend>,
}

/// Build the account total + per-character balance-over-time chart scene.
pub fn build_gil_balance_chart(
    account: &[GilBalancePoint],
    characters: &[GilCharacterSeries],
    hidden_characters: &[String],
    show_account_total: bool,
    options: &GilChartOptions,
) -> GilBalanceChartModel {
    let theme = &options.theme;
    let mut scene = Scene {
        width: options.width,
        height: options.height,
        background: theme.background,
        font_family: theme.font_family.clone(),
        nodes: Vec::new(),
    };

    let legend: Vec<GilSeriesLegend> = characters
        .iter()
        .enumerate()
        .map(|(idx, ch)| GilSeriesLegend {
            character_id: ch.character_id.clone(),
            name: ch.name.clone(),
            color: theme.palette[idx % theme.palette.len()],
            latest_gil: ch.points.last().map(|p| p.total_gil).unwrap_or(0),
            hidden: hidden_characters.iter().any(|h| h == &ch.character_id),
        })
        .collect();

    if account.is_empty() && characters.iter().all(|c| c.points.is_empty()) {
        return GilBalanceChartModel { scene, legend };
    }

    let pad_left = 68.0_f32;
    let pad_right = 18.0_f32;
    let pad_top = 14.0_f32;
    let pad_bottom = 28.0_f32;
    let plot_left = pad_left;
    let plot_right = (options.width - pad_right).max(plot_left + 10.0);
    let plot_top = pad_top;
    let plot_bottom = (options.height - pad_bottom).max(plot_top + 10.0);

    // Gather visible time and value bounds.
    let mut min_ts: Option<chrono::NaiveDateTime> = None;
    let mut max_ts: Option<chrono::NaiveDateTime> = None;
    let mut min_val = i64::MAX;
    let mut max_val = i64::MIN;

    {
        let mut include_point = |pt: &GilBalancePoint| {
            let naive = pt.timestamp.naive_utc();
            min_ts = Some(min_ts.map_or(naive, |cur| cur.min(naive)));
            max_ts = Some(max_ts.map_or(naive, |cur| cur.max(naive)));
            min_val = min_val.min(pt.total_gil);
            max_val = max_val.max(pt.total_gil);
        };

        if show_account_total {
            for pt in account {
                include_point(pt);
            }
        }
        for (idx, ch) in characters.iter().enumerate() {
            if legend[idx].hidden {
                continue;
            }
            for pt in &ch.points {
                include_point(pt);
            }
        }
    }

    // If every series was hidden, fall back to account series domain so axes stay valid.
    if min_ts.is_none() {
        for pt in account {
            let naive = pt.timestamp.naive_utc();
            min_ts = Some(min_ts.map_or(naive, |cur| cur.min(naive)));
            max_ts = Some(max_ts.map_or(naive, |cur| cur.max(naive)));
            min_val = min_val.min(pt.total_gil);
            max_val = max_val.max(pt.total_gil);
        }
    }
    let (Some(start_ts), Some(end_ts)) = (min_ts, max_ts) else {
        return GilBalanceChartModel { scene, legend };
    };

    let span = (max_val - min_val).max(0) as f64;
    let pad = if span > 0.0 {
        span * 0.12
    } else {
        (max_val.abs() as f64 * 0.1).max(1_000.0)
    };
    let y_min = ((min_val as f64) - pad).max(0.0);
    let y_max = (max_val as f64) + pad;

    let y_scale = LinearScale::new((y_min, y_max), (plot_bottom, plot_top));
    let x_scale = TimeScale::new(start_ts, end_ts, (plot_left, plot_right));

    // Horizontal grid lines + Y labels.
    for tick in y_scale.ticks(5) {
        let y = y_scale.scale(tick).clamp(plot_top, plot_bottom);
        scene.nodes.push(Node::Line {
            x1: plot_left,
            y1: y,
            x2: plot_right,
            y2: y,
            stroke: Stroke {
                color: theme.grid,
                width: 1.0,
                dash: None,
            },
        });
        scene.nodes.push(Node::Text {
            x: plot_left - 8.0,
            y: y + 4.0,
            content: short_gil_i64(tick.round() as i64, false),
            size: 11.0,
            color: theme.text_muted,
            anchor: TextAnchor::End,
            bold: false,
        });
    }

    // X time ticks.
    for tick in x_scale.ticks(6, options.label_offset_minutes) {
        let x = x_scale.scale(tick.ts).clamp(plot_left, plot_right);
        scene.nodes.push(Node::Line {
            x1: x,
            y1: plot_bottom,
            x2: x,
            y2: plot_bottom + 4.0,
            stroke: Stroke {
                color: theme.grid,
                width: 1.0,
                dash: None,
            },
        });
        scene.nodes.push(Node::Text {
            x,
            y: plot_bottom + 17.0,
            content: tick.label,
            size: 11.0,
            color: theme.text_muted,
            anchor: TextAnchor::Middle,
            bold: false,
        });
    }

    // Per-character overlay lines.
    for (idx, ch) in characters.iter().enumerate() {
        if legend[idx].hidden || ch.points.is_empty() {
            continue;
        }
        let color = legend[idx].color;
        let pts: Vec<(f32, f32)> = ch
            .points
            .iter()
            .map(|p| {
                (
                    x_scale.scale(p.timestamp.naive_utc()),
                    y_scale
                        .scale(p.total_gil as f64)
                        .clamp(plot_top, plot_bottom),
                )
            })
            .collect();
        if pts.len() == 1 {
            scene.nodes.push(Node::Circle {
                cx: pts[0].0,
                cy: pts[0].1,
                r: 3.5,
                fill: color,
            });
        } else {
            scene.nodes.push(Node::Polyline {
                points: pts,
                stroke: Stroke {
                    color,
                    width: 1.6,
                    dash: None,
                },
            });
        }
    }

    // Account total line + soft gold fill on top.
    if show_account_total && !account.is_empty() {
        let total_color = theme.market_average;
        let pts: Vec<(f32, f32)> = account
            .iter()
            .map(|p| {
                (
                    x_scale.scale(p.timestamp.naive_utc()),
                    y_scale
                        .scale(p.total_gil as f64)
                        .clamp(plot_top, plot_bottom),
                )
            })
            .collect();
        if pts.len() == 1 {
            scene.nodes.push(Node::Line {
                x1: plot_left,
                y1: pts[0].1,
                x2: plot_right,
                y2: pts[0].1,
                stroke: Stroke {
                    color: total_color.with_alpha(0.45),
                    width: 1.5,
                    dash: Some((4.0, 4.0)),
                },
            });
            scene.nodes.push(Node::Circle {
                cx: pts[0].0,
                cy: pts[0].1,
                r: 4.5,
                fill: total_color,
            });
        } else {
            scene.nodes.push(Node::Area {
                points: pts.clone(),
                baseline_y: plot_bottom,
                fill: total_color.with_alpha(0.14),
            });
            scene.nodes.push(Node::Polyline {
                points: pts,
                stroke: Stroke {
                    color: total_color,
                    width: 2.4,
                    dash: None,
                },
            });
        }
    }

    GilBalanceChartModel { scene, legend }
}

/// Build the diverging daily net profit/loss bar chart scene.
pub fn build_gil_daily_net_chart(days: &[GilDailyNet], options: &GilChartOptions) -> Scene {
    let theme = &options.theme;
    let mut scene = Scene {
        width: options.width,
        height: options.height,
        background: theme.background,
        font_family: theme.font_family.clone(),
        nodes: Vec::new(),
    };
    if days.is_empty() {
        return scene;
    }

    let pad_left = 68.0_f32;
    let pad_right = 18.0_f32;
    let pad_top = 14.0_f32;
    let pad_bottom = 28.0_f32;
    let plot_left = pad_left;
    let plot_right = (options.width - pad_right).max(plot_left + 10.0);
    let plot_top = pad_top;
    let plot_bottom = (options.height - pad_bottom).max(plot_top + 10.0);
    let plot_w = plot_right - plot_left;

    let mut min_v = 0_i64;
    let mut max_v = 0_i64;
    for d in days {
        min_v = min_v.min(d.net);
        max_v = max_v.max(d.net);
    }
    let max_mag = min_v.abs().max(max_v.abs()).max(1_000) as f64;
    let y_min = if min_v < 0 {
        (min_v as f64) - max_mag * 0.12
    } else {
        0.0
    };
    let y_max = if max_v > 0 {
        (max_v as f64) + max_mag * 0.12
    } else {
        max_mag * 0.12
    };
    let y_scale = LinearScale::new((y_min, y_max), (plot_bottom, plot_top));
    let zero_y = y_scale.scale(0.0).clamp(plot_top, plot_bottom);

    for tick in y_scale.ticks(5) {
        let y = y_scale.scale(tick).clamp(plot_top, plot_bottom);
        let is_zero = tick.abs() < 1e-6;
        scene.nodes.push(Node::Line {
            x1: plot_left,
            y1: y,
            x2: plot_right,
            y2: y,
            stroke: Stroke {
                color: if is_zero {
                    theme.text_muted.with_alpha(0.45)
                } else {
                    theme.grid
                },
                width: 1.0,
                dash: is_zero.then_some((3.0, 3.0)),
            },
        });
        scene.nodes.push(Node::Text {
            x: plot_left - 8.0,
            y: y + 4.0,
            content: short_gil_i64(tick.round() as i64, true),
            size: 11.0,
            color: theme.text_muted,
            anchor: TextAnchor::End,
            bold: false,
        });
    }

    let slot_w = plot_w / days.len() as f32;
    let bar_w = (slot_w * 0.65).clamp(3.0, 36.0);
    let mut positive_bars = Vec::new();
    let mut negative_bars = Vec::new();

    for (idx, d) in days.iter().enumerate() {
        let cx = plot_left + (idx as f32 + 0.5) * slot_w;
        let y = y_scale.scale(d.net as f64).clamp(plot_top, plot_bottom);
        if d.net > 0 {
            let h = (zero_y - y).max(1.5);
            positive_bars.push((cx - bar_w / 2.0, zero_y - h, bar_w, h));
        } else if d.net < 0 {
            let h = (y - zero_y).max(1.5);
            negative_bars.push((cx - bar_w / 2.0, zero_y, bar_w, h));
        }
    }

    if let Some(d) = rects_path_d(&positive_bars) {
        scene.nodes.push(Node::Path {
            d,
            fill: Some(theme.candle_up),
            stroke: None,
        });
    }
    if let Some(d) = rects_path_d(&negative_bars) {
        scene.nodes.push(Node::Path {
            d,
            fill: Some(theme.candle_down),
            stroke: None,
        });
    }

    // X labels spaced to stay legible.
    let max_labels = 6usize;
    let stride = days.len().div_ceil(max_labels).max(1);
    for (idx, d) in days.iter().enumerate() {
        if idx % stride != 0 && idx != days.len() - 1 {
            continue;
        }
        let cx = plot_left + (idx as f32 + 0.5) * slot_w;
        let label = d.day.get(5..).unwrap_or(&d.day).to_string();
        scene.nodes.push(Node::Text {
            x: cx,
            y: plot_bottom + 17.0,
            content: label,
            size: 11.0,
            color: theme.text_muted,
            anchor: TextAnchor::Middle,
            bold: false,
        });
    }

    scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    fn pt(secs: i64, total: i64) -> GilBalancePoint {
        GilBalancePoint {
            timestamp: DateTime::from_timestamp(1_760_000_000 + secs, 0).unwrap(),
            pocket_gil: total,
            retainer_gil: 0,
            total_gil: total,
        }
    }

    #[test]
    fn balance_chart_handles_empty_single_and_multi_character() {
        let opts = GilChartOptions::default();
        let empty = build_gil_balance_chart(&[], &[], &[], true, &opts);
        assert!(empty.scene.nodes.is_empty());

        let single = build_gil_balance_chart(&[pt(0, 5_000_000)], &[], &[], true, &opts);
        assert!(
            single
                .scene
                .nodes
                .iter()
                .any(|n| matches!(n, Node::Circle { .. }))
        );

        let chars = vec![
            GilCharacterSeries {
                character_id: "1".into(),
                name: "Alpha".into(),
                home_world: 63,
                points: vec![pt(0, 10_000_000), pt(86_400, 12_000_000)],
            },
            GilCharacterSeries {
                character_id: "2".into(),
                name: "Beta".into(),
                home_world: 63,
                points: vec![pt(0, 4_000_000), pt(86_400, 5_000_000)],
            },
        ];
        let account = vec![pt(0, 14_000_000), pt(86_400, 17_000_000)];
        let model = build_gil_balance_chart(&account, &chars, &["2".into()], true, &opts);
        assert_eq!(model.legend.len(), 2);
        assert!(!model.legend[0].hidden);
        assert!(model.legend[1].hidden);
        // 1 account polyline + 1 visible character polyline = 2 polylines.
        let polylines = model
            .scene
            .nodes
            .iter()
            .filter(|n| matches!(n, Node::Polyline { .. }))
            .count();
        assert_eq!(polylines, 2);
    }

    #[test]
    fn daily_net_chart_draws_positive_and_negative_bars() {
        let days = vec![
            GilDailyNet {
                day: "2026-11-27".into(),
                net: 1_500_000,
                earned: 2_000_000,
                spent: 500_000,
                transfer_net: 0,
            },
            GilDailyNet {
                day: "2026-11-28".into(),
                net: -400_000,
                earned: 100_000,
                spent: 500_000,
                transfer_net: 0,
            },
        ];
        let scene = build_gil_daily_net_chart(&days, &GilChartOptions::default());
        let paths = scene
            .nodes
            .iter()
            .filter(|n| matches!(n, Node::Path { .. }))
            .count();
        assert_eq!(paths, 2, "one batched positive path and one negative path");
    }
}
