//! PNG chart rendering with pure-Rust plotters + ab_glyph.

use std::sync::Once;

use anyhow::{Context, Result};
use plotters::prelude::*;
use plotters::style::register_font;

use crate::config::Language;
use crate::report::aggregate::ReportData;
use crate::report::ReportKind;
use crate::uplink::UplinkPoint;
use crate::util::{format_bitrate, format_bytes, format_si_bytes};

const FONT: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");
const WIDTH: u32 = 1200;
const HEIGHT: u32 = 400;
/// Hourly reports keep the same width so they fill the report card, but use a
/// shorter canvas to stay compact and cheap to encode.
const COMPACT_WIDTH: u32 = 1200;
const COMPACT_HEIGHT: u32 = 300;
const BG: RGBColor = RGBColor(255, 255, 255);
const GRID: RGBColor = RGBColor(226, 232, 240);
const TEXT: RGBColor = RGBColor(51, 65, 85);
const MUTED: RGBColor = RGBColor(100, 116, 139);
const BLUE: RGBColor = RGBColor(37, 99, 235);
const RED: RGBColor = RGBColor(220, 38, 38);
const GREEN: RGBColor = RGBColor(5, 150, 105);
const AMBER: RGBColor = RGBColor(217, 119, 6);
const SKY: RGBColor = RGBColor(14, 165, 233);
const PURPLE: RGBColor = RGBColor(147, 51, 234);
const ORANGE: RGBColor = RGBColor(234, 88, 12);

#[derive(Debug, Clone)]
pub struct Chart {
    pub key: &'static str,
    pub title: String,
    pub png: Vec<u8>,
    /// Native pixel width of the PNG. The HTML <img> must not display a
    /// compact chart wider than this, or the bitmap is upscaled and blurry.
    pub px_width: u32,
}

#[derive(Debug, Clone, Copy)]
enum YFormat {
    Percent,
    Number,
    Bitrate,
    Bytes,
}

impl YFormat {
    fn format(self, value: f64) -> String {
        match self {
            YFormat::Percent => format!("{value:.0}%"),
            YFormat::Number if value.abs() < 10.0 => format!("{value:.1}"),
            YFormat::Number => format!("{value:.0}"),
            YFormat::Bitrate => crate::util::format_bitrate(value),
            YFormat::Bytes => format_bytes(value),
        }
    }
}

fn t(lang: Language, en: &'static str, zh: &'static str) -> &'static str {
    match lang {
        Language::En => en,
        Language::Zh => zh,
    }
}

/// Round an axis maximum up to a readable 1/1.2/1.5/2/2.5/3/4/5/7.5/10 step.
fn nice_ceil(value: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        return 1.0;
    }
    let exponent = value.log10().floor();
    let base = 10f64.powf(exponent);
    let normalized = value / base;
    let nice = if normalized <= 1.0 {
        1.0
    } else if normalized <= 1.2 {
        1.2
    } else if normalized <= 1.5 {
        1.5
    } else if normalized <= 2.0 {
        2.0
    } else if normalized <= 2.5 {
        2.5
    } else if normalized <= 3.0 {
        3.0
    } else if normalized <= 4.0 {
        4.0
    } else if normalized <= 5.0 {
        5.0
    } else if normalized <= 7.5 {
        7.5
    } else {
        10.0
    };
    nice * base
}

// Legend labels are rendered *inside* the PNG by the embedded DejaVuSans font,
// which has no CJK glyphs. Non-ASCII legend text would render as tofu boxes in
// Chinese reports. These series names are universal technical abbreviations,
// so keep them ASCII here; the full Chinese meaning is carried by the chart
// title, which the HTML <div> renders with the reader's own CJK-capable font.
const LEGEND_AVG: &str = "Average";
const LEGEND_PEAK: &str = "Peak";
const LEGEND_LOAD: &str = "Load (1m)";
const LEGEND_TEMP: &str = "Temperature";
const LEGEND_DOWNLOAD: &str = "Download (RX)";
const LEGEND_UPLOAD: &str = "Upload (TX)";
const LEGEND_DISK_PEAK: &str = "Disk peak";

fn ensure_font() {
    // plotters keeps a process-wide font table. Registering from several test
    // or report threads at once can interleave with rendering, so do it once.
    static FONT_INIT: Once = Once::new();
    FONT_INIT.call_once(|| {
        let _ = register_font("sans-serif", FontStyle::Normal, FONT);
    });
}

/// Render every chart that has data. Missing metrics are skipped.
pub fn render_all(data: &ReportData, cfg: &crate::config::Config) -> Vec<Chart> {
    ensure_font();
    let lang = data.language;
    let compact = data.kind == ReportKind::Hourly;
    let (width, height) = if compact {
        (COMPACT_WIDTH, COMPACT_HEIGHT)
    } else {
        (WIDTH, HEIGHT)
    };
    let mut charts = Vec::new();

    if !data.timeline.is_empty() {
        if let Ok(png) = line_chart(
            &data.timeline.labels,
            data.timeline.end_label.as_deref(),
            &[
                (LEGEND_AVG, data.timeline.cpu_avg.clone(), BLUE),
                (LEGEND_PEAK, data.timeline.cpu_max.clone(), AMBER),
            ],
            Some(100.0),
            YFormat::Percent,
            &[],
            (width, height),
        ) {
            charts.push(Chart {
                key: "cpu",
                title: t(lang, "CPU usage", "CPU 使用率").to_string(),
                png,
                px_width: width,
            });
        }

        if let Ok(png) = line_chart(
            &data.timeline.labels,
            data.timeline.end_label.as_deref(),
            &[
                (LEGEND_AVG, data.timeline.mem_avg.clone(), GREEN),
                (LEGEND_PEAK, data.timeline.mem_max.clone(), AMBER),
            ],
            Some(100.0),
            YFormat::Percent,
            &[],
            (width, height),
        ) {
            charts.push(Chart {
                key: "memory",
                title: t(lang, "Memory usage", "内存使用率").to_string(),
                png,
                px_width: width,
            });
        }

        let rate_mode = matches!(data.kind, ReportKind::Hourly | ReportKind::Daily);
        let (rx, tx, format, fixed_max, guides, title) = if rate_mode {
            let rx: Vec<f64> = data.timeline.rx.iter().map(|v| v * 8.0).collect();
            let tx: Vec<f64> = data.timeline.tx.iter().map(|v| v * 8.0).collect();
            let down_cap = cfg.network.public_cap_down_bps().map(|v| v * 8.0);
            let up_cap = cfg.network.public_cap_up_bps().map(|v| v * 8.0);
            let actual = rx
                .iter()
                .chain(tx.iter())
                .fold(0.0f64, |acc, value| acc.max(*value));
            let mut axis = nice_ceil((actual * 1.12).max(1000.0));
            let cap_max = down_cap.unwrap_or(0.0).max(up_cap.unwrap_or(0.0));
            // Only pull the cap into view when traffic is reasonably close to
            // it. An idle 3 Mbps link should not flatten a 20 Kbps chart.
            if cap_max > 0.0 && cap_max <= axis * 1.35 {
                axis = axis.max(nice_ceil(cap_max * 1.05));
            }
            let mut guides = Vec::new();
            match (down_cap, up_cap) {
                (Some(down), Some(up)) if (down - up).abs() < 1.0 => {
                    guides.push((down, format!("Cap {}", format_bitrate(down))));
                }
                (Some(down), Some(up)) => {
                    guides.push((down, format!("RX cap {}", format_bitrate(down))));
                    guides.push((up, format!("TX cap {}", format_bitrate(up))));
                }
                (Some(cap), None) | (None, Some(cap)) => {
                    guides.push((cap, format!("Cap {}", format_bitrate(cap))));
                }
                (None, None) => {}
            }
            (
                rx,
                tx,
                YFormat::Bitrate,
                Some(axis),
                guides,
                t(lang, "Public network throughput", "公网网络吞吐"),
            )
        } else {
            (
                data.timeline.rx.clone(),
                data.timeline.tx.clone(),
                YFormat::Bytes,
                None,
                Vec::new(),
                t(lang, "Daily public traffic", "公网每日流量"),
            )
        };
        if let Ok(png) = line_chart(
            &data.timeline.labels,
            data.timeline.end_label.as_deref(),
            &[(LEGEND_DOWNLOAD, rx, SKY), (LEGEND_UPLOAD, tx, PURPLE)],
            fixed_max,
            format,
            &guides,
            (width, height),
        ) {
            charts.push(Chart {
                key: "network",
                title: title.to_string(),
                png,
                px_width: width,
            });
        }

        if let Some(uplink) = &data.uplink {
            if !uplink.series.is_empty() {
                if let Ok(png) = bar_chart(&uplink.series, (width, height)) {
                    charts.push(Chart {
                        key: "uplink",
                        title: format!(
                            "{} · {}",
                            t(lang, "Uplink traffic", "上行流量"),
                            uplink.granularity.label(lang)
                        ),
                        png,
                        px_width: width,
                    });
                }
            }
        }

        if !compact {
            if let Ok(png) = line_chart(
                &data.timeline.labels,
                data.timeline.end_label.as_deref(),
                &[(LEGEND_LOAD, data.timeline.load.clone(), ORANGE)],
                None,
                YFormat::Number,
                &[],
                (width, height),
            ) {
                charts.push(Chart {
                    key: "load",
                    title: t(lang, "System load", "系统负载").to_string(),
                    png,
                    px_width: width,
                });
            }

            if data.timeline.temp.iter().any(|v| v.is_some()) {
                let values: Vec<f64> = data
                    .timeline
                    .temp
                    .iter()
                    .map(|v| v.unwrap_or(f64::NAN))
                    .collect();
                if let Ok(png) = line_chart(
                    &data.timeline.labels,
                    data.timeline.end_label.as_deref(),
                    &[(LEGEND_TEMP, values, RED)],
                    None,
                    YFormat::Number,
                    &[],
                    (width, height),
                ) {
                    charts.push(Chart {
                        key: "temperature",
                        title: t(lang, "Temperature (°C)", "温度（°C）").to_string(),
                        png,
                        px_width: width,
                    });
                }
            }
        }
    }

    if !compact && !data.mounts.is_empty() {
        if let Ok(png) = disk_chart(data) {
            charts.push(Chart {
                key: "disk",
                title: t(lang, "Disk usage by mount", "各挂载点磁盘使用率").to_string(),
                png,
                px_width: WIDTH,
            });
        }
    }

    if matches!(
        data.kind,
        ReportKind::Weekly
            | ReportKind::Semimonthly
            | ReportKind::Monthly
            | ReportKind::Quarterly
            | ReportKind::Semiannual
            | ReportKind::Annual
    ) && data.timeline.disk_max.iter().any(|v| *v > 0.0)
    {
        if let Ok(png) = line_chart(
            &data.timeline.labels,
            data.timeline.end_label.as_deref(),
            &[(LEGEND_DISK_PEAK, data.timeline.disk_max.clone(), ORANGE)],
            Some(100.0),
            YFormat::Percent,
            &[],
            (width, height),
        ) {
            charts.push(Chart {
                key: "disk_trend",
                title: t(lang, "Disk usage trend", "磁盘使用率趋势").to_string(),
                png,
                px_width: width,
            });
        }
    }

    charts
}

fn line_chart(
    labels: &[String],
    end_label: Option<&str>,
    series: &[(&str, Vec<f64>, RGBColor)],
    fixed_max: Option<f64>,
    format: YFormat,
    guides: &[(f64, String)],
    size: (u32, u32),
) -> Result<Vec<u8>> {
    let (width, height) = size;
    if labels.is_empty() {
        return Ok(Vec::new());
    }
    let mut max = fixed_max.unwrap_or(0.0);
    if fixed_max.is_none() {
        for (_, values, _) in series {
            for v in values {
                if v.is_finite() {
                    max = max.max(*v);
                }
            }
        }
        max = nice_ceil((max * 1.15).max(1.0));
    }
    let n = labels.len();
    // A value represents a whole bucket. Extend the line to the exclusive end
    // boundary so 12 five-minute buckets span 60 minutes, not 55.
    let has_end = end_label.is_some();
    let x_max = if has_end {
        n as f64
    } else {
        (n.saturating_sub(1)).max(1) as f64
    };
    let boundaries = if has_end { n + 1 } else { n };

    let mut buf = vec![0u8; (width * height * 3) as usize];
    {
        let root = BitMapBackend::with_buffer(&mut buf, (width, height)).into_drawing_area();
        root.fill(&BG)?;
        let mut legend_x = 12i32;
        for (name, _, color) in series {
            root.draw(&PathElement::new(
                vec![(legend_x, 18), (legend_x + 18, 18)],
                color.stroke_width(3),
            ))?;
            root.draw(&Text::new(
                (*name).to_string(),
                (legend_x + 22, 12),
                ("sans-serif", 11).into_font().color(&TEXT),
            ))?;
            legend_x += 22 + name.chars().count() as i32 * 7 + 16;
        }
        let mut chart = ChartBuilder::on(&root)
            .margin_left(12)
            .margin_right(24)
            .margin_top(32)
            .margin_bottom(6)
            .x_label_area_size(34)
            .y_label_area_size(64)
            .build_cartesian_2d(0f64..x_max, 0f64..max)?;

        chart
            .configure_mesh()
            .x_labels(boundaries.clamp(2, if height <= COMPACT_HEIGHT { 7 } else { 13 }))
            .y_labels(5)
            .light_line_style(GRID)
            .axis_style(TEXT)
            .label_style(("sans-serif", 12).into_font().color(&MUTED))
            .x_label_formatter(&|x| {
                let idx = x.round() as usize;
                if idx >= n {
                    end_label.unwrap_or_default().to_string()
                } else {
                    labels.get(idx).cloned().unwrap_or_default()
                }
            })
            .y_label_formatter(&|y| format.format(*y))
            .draw()?;

        for (value, _) in guides {
            if *value <= max {
                chart.draw_series(DashedLineSeries::new(
                    vec![(0.0, *value), (x_max, *value)],
                    8,
                    5,
                    RED.mix(0.55).stroke_width(1),
                ))?;
            }
        }

        for (name, values, color) in series {
            // NaN marks a bucket with no data. Split the line into finite
            // segments instead of drawing a fake drop to zero or bridging a
            // gap, so the x-axis still spans the full period.
            let mut segments: Vec<Vec<(f64, f64)>> = Vec::new();
            let mut current: Vec<(f64, f64)> = Vec::new();
            for (i, value) in values.iter().enumerate() {
                if value.is_finite() {
                    current.push((i as f64, *value));
                } else if !current.is_empty() {
                    segments.push(std::mem::take(&mut current));
                }
            }
            if !current.is_empty() {
                segments.push(current);
            }
            if has_end {
                if let Some(last) = segments.last_mut() {
                    if let Some((x, y)) = last.last().copied() {
                        if (x - (n.saturating_sub(1)) as f64).abs() < f64::EPSILON {
                            last.push((n as f64, y));
                        }
                    }
                }
            }
            for (index, segment) in segments.into_iter().enumerate() {
                let series = chart.draw_series(LineSeries::new(segment, color.stroke_width(2)))?;
                if index == 0 {
                    series.label(*name).legend(|(x, y)| {
                        PathElement::new(vec![(x, y), (x + 18, y)], color.stroke_width(3))
                    });
                }
            }
        }

        for (value, label) in guides {
            let text = if *value <= max {
                label.clone()
            } else {
                format!("{label} (above)")
            };
            let text_width = text.chars().count() as i32 * 6;
            if *value <= max {
                let (px, py) = chart.plotting_area().map_coordinate(&(x_max, *value));
                let tx = (px - 8 - text_width).max(8);
                let ty = if py > 20 { py - 14 } else { py + 4 };
                root.draw(&Text::new(
                    text,
                    (tx, ty),
                    ("sans-serif", 11).into_font().color(&RED),
                ))?;
            } else {
                let tx = (width as i32 - 8 - text_width).max(8);
                root.draw(&Text::new(
                    text,
                    (tx, 6),
                    ("sans-serif", 11).into_font().color(&RED),
                ))?;
            }
        }
    }
    encode_png(width, height, &buf)
}

fn bar_chart(points: &[UplinkPoint], size: (u32, u32)) -> Result<Vec<u8>> {
    let (width, height) = size;
    if points.is_empty() {
        return Ok(Vec::new());
    }
    let max = points
        .iter()
        .map(|point| point.bytes as f64)
        .fold(0.0f64, f64::max);
    let max = nice_ceil((max * 1.12).max(1.0));
    let n = points.len();
    let x_max = n as f64;
    let mut buf = vec![0u8; (width * height * 3) as usize];
    {
        let root = BitMapBackend::with_buffer(&mut buf, (width, height)).into_drawing_area();
        root.fill(&BG)?;
        let mut chart = ChartBuilder::on(&root)
            .margin_left(12)
            .margin_right(24)
            .margin_top(20)
            .margin_bottom(6)
            .x_label_area_size(34)
            .y_label_area_size(64)
            .build_cartesian_2d(0f64..x_max, 0f64..max)?;
        chart
            .configure_mesh()
            .x_labels(if height <= COMPACT_HEIGHT { 7 } else { 13 })
            .y_labels(5)
            .light_line_style(GRID)
            .axis_style(TEXT)
            .label_style(("sans-serif", 12).into_font().color(&MUTED))
            .x_label_formatter(&|x| {
                let index = (x.floor() as usize).min(n.saturating_sub(1));
                points
                    .get(index)
                    .map(|point| point.label.clone())
                    .unwrap_or_default()
            })
            .y_label_formatter(&|value| format_si_bytes(*value))
            .draw()?;
        for (index, point) in points.iter().enumerate() {
            let left = index as f64 + 0.15;
            let right = index as f64 + 0.85;
            chart.draw_series(std::iter::once(Rectangle::new(
                [(left, 0.0), (right, point.bytes as f64)],
                PURPLE.filled(),
            )))?;
        }
    }
    encode_png(width, height, &buf)
}

fn disk_chart(data: &ReportData) -> Result<Vec<u8>> {
    let count = data.mounts.len().max(1);
    let height = (70 + count as u32 * 40).max(180);
    let mut buf = vec![0u8; (WIDTH * height * 3) as usize];
    {
        let root = BitMapBackend::with_buffer(&mut buf, (WIDTH, height)).into_drawing_area();
        root.fill(&BG)?;
        let label_width = 250i32;
        let right = WIDTH as i32 - 70;
        let bar_area = (right - label_width).max(100);
        let row_height = 40i32;

        for (i, mount) in data.mounts.iter().enumerate() {
            let y = 20 + i as i32 * row_height;
            // The embedded DejaVuSans font has no CJK glyphs. Fall back to
            // the (ASCII) device name when a mount path is non-ASCII so the
            // chart never renders tofu boxes.
            let mut label = if mount.mount.is_ascii() {
                mount.mount.clone()
            } else if !mount.device.is_empty() && mount.device.is_ascii() {
                mount.device.clone()
            } else {
                format!("mount {}", i + 1)
            };
            if label.chars().count() > 30 {
                label = format!(
                    "...{}",
                    label
                        .chars()
                        .rev()
                        .take(29)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect::<String>()
                );
            }
            root.draw(&Text::new(
                label,
                (8, y + 8),
                ("sans-serif", 13).into_font().color(&TEXT),
            ))?;
            root.draw(&Text::new(
                format!("{} · {}", mount.fs, format_bytes(mount.total_bytes as f64)),
                (8, y + 24),
                ("sans-serif", 10).into_font().color(&MUTED),
            ))?;

            root.draw(&Rectangle::new(
                [(label_width, y + 4), (label_width + bar_area, y + 30)],
                RGBColor(241, 245, 249).filled(),
            ))?;
            let pct = mount.usage_max.clamp(0.0, 100.0);
            let color = if pct >= 90.0 {
                RED
            } else if pct >= 80.0 {
                AMBER
            } else {
                GREEN
            };
            let filled = (bar_area as f64 * pct / 100.0).max(1.0) as i32;
            root.draw(&Rectangle::new(
                [
                    (label_width, y + 4),
                    (label_width + filled.min(bar_area), y + 30),
                ],
                color.filled(),
            ))?;
            let text = format!("{pct:.1}%");
            let tx = (label_width + filled + 8).min(right + 2);
            root.draw(&Text::new(
                text,
                (tx, y + 10),
                ("sans-serif", 13).into_font().color(&TEXT),
            ))?;
        }
    }
    encode_png(WIDTH, height, &buf)
}

fn encode_png(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Best);
        let mut writer = encoder.write_header().context("write PNG header")?;
        writer
            .write_image_data(rgb)
            .context("write PNG image data")?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::aggregate::ReportData;
    use crate::report::aggregate::Timeline;
    use crate::report::{Period, ReportKind};
    use chrono::NaiveDate;

    fn data() -> ReportData {
        let cfg = crate::config::Config::default();
        let tz = cfg.tz().unwrap();
        ReportData {
            kind: ReportKind::Daily,
            period: Period {
                kind: ReportKind::Daily,
                key: "2026-12-01".into(),
                start: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
                end: NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(),
                label: "Dec 1".into(),
                window: None,
            },
            hostname: "host".into(),
            distro: "Debian".into(),
            kernel: "6.1".into(),
            cpu_model: "CPU".into(),
            cores: 2,
            mem_total_bytes: 1024,
            timezone: "UTC".into(),
            generated_at: chrono::Utc::now().with_timezone(&tz),
            language: Language::En,
            timeline: Timeline {
                end_label: None,
                labels: vec!["00:00".into(), "01:00".into(), "02:00".into()],
                cpu_avg: vec![10.0, 20.0, 30.0],
                cpu_max: vec![15.0, 25.0, 35.0],
                mem_avg: vec![40.0, 50.0, 60.0],
                mem_max: vec![45.0, 55.0, 65.0],
                load: vec![0.1, 0.2, 0.3],
                rx: vec![100.0, 200.0, 300.0],
                tx: vec![50.0, 60.0, 70.0],
                disk_max: vec![50.0, 50.0, 50.0],
                temp: vec![Some(40.0), Some(42.0), Some(44.0)],
                tcp: vec![None, None, None],
                procs: vec![None, None, None],
            },
            expected_days: 1,
            data_days: 1,
            coverage_pct: 100.0,
            downtime_secs: 0,
            total_samples: 100,
            cpu: Default::default(),
            cpu_breakdown: Default::default(),
            mem: Default::default(),
            swap: Default::default(),
            load: Default::default(),
            mounts: vec![crate::summary::MountSummary {
                mount: "/".into(),
                device: "/dev/sda1".into(),
                fs: "ext4".into(),
                total_bytes: 1000,
                used_bytes: 500,
                avail_bytes: 500,
                usage_avg: 50.0,
                usage_max: 55.0,
                usage_end: 50.0,
                ..Default::default()
            }],
            disks: vec![],
            nets: vec![],
            public: Default::default(),
            private: Default::default(),
            tcp: None,
            procs: None,
            temp: None,
            alerts: Default::default(),
            peaks: Default::default(),
            core_peak: 0.0,
            core_peak_index: 0,
            daily: vec![],
            pressure: None,
            mem_detail: Default::default(),
            uplink: None,
        }
    }

    #[test]
    fn axis_max_uses_readable_steps() {
        assert_eq!(nice_ceil(0.0), 1.0);
        assert_eq!(nice_ceil(95.37), 100.0);
        assert!((nice_ceil(3.15) - 4.0).abs() < f64::EPSILON);
        assert!((nice_ceil(6.9) - 7.5).abs() < f64::EPSILON);
    }

    #[test]
    fn chart_legends_stay_ascii_for_the_embedded_font() {
        for legend in [
            LEGEND_AVG,
            LEGEND_PEAK,
            LEGEND_LOAD,
            LEGEND_TEMP,
            LEGEND_DOWNLOAD,
            LEGEND_UPLOAD,
            LEGEND_DISK_PEAK,
        ] {
            assert!(legend.is_ascii(), "non-ASCII legend: {legend}");
        }
    }

    #[test]
    fn renders_charts_as_png() {
        let charts = render_all(&data(), &crate::config::Config::default());
        assert!(charts.len() >= 4);
        for chart in &charts {
            assert!(chart.png.starts_with(&[0x89, b'P', b'N', b'G']));
            assert!(chart.png.len() > 500);
        }
    }

    #[test]
    fn hourly_reports_use_three_compact_charts() {
        let mut d = data();
        d.kind = ReportKind::Hourly;
        let charts = render_all(&d, &crate::config::Config::default());
        let keys: Vec<&str> = charts.iter().map(|chart| chart.key).collect();
        assert_eq!(keys, vec!["cpu", "memory", "network"]);
        for chart in &charts {
            let width = u32::from_be_bytes(chart.png[16..20].try_into().unwrap());
            let height = u32::from_be_bytes(chart.png[20..24].try_into().unwrap());
            assert_eq!((width, height), (COMPACT_WIDTH, COMPACT_HEIGHT));
        }
    }

    #[test]
    fn line_chart_draws_bandwidth_guide() {
        ensure_font();
        let labels = vec!["00:00".into(), "00:05".into()];
        let series = vec![("RX", vec![1_000_000.0, 2_000_000.0], SKY)];
        let png = line_chart(
            &labels,
            Some("00:10"),
            &series,
            Some(3_000_000.0),
            YFormat::Bitrate,
            &[(3_000_000.0, "Cap 3.00 Mbps".to_string())],
            (COMPACT_WIDTH, COMPACT_HEIGHT),
        )
        .unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn line_chart_handles_missing_buckets_and_endpoint() {
        ensure_font();
        let labels = vec!["00:00".into(), "00:05".into(), "00:10".into()];
        let series = vec![("Average", vec![1.0, f64::NAN, 3.0], BLUE)];
        let png = line_chart(
            &labels,
            Some("00:15"),
            &series,
            Some(10.0),
            YFormat::Percent,
            &[],
            (COMPACT_WIDTH, COMPACT_HEIGHT),
        )
        .unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn empty_data_renders_nothing() {
        let mut d = data();
        d.timeline = Timeline::default();
        d.mounts.clear();
        assert!(render_all(&d, &crate::config::Config::default()).is_empty());
    }
}
