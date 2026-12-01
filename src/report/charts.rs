//! PNG chart rendering with pure-Rust plotters + ab_glyph.

use std::sync::Once;

use anyhow::{Context, Result};
use plotters::prelude::*;
use plotters::style::register_font;

use crate::config::Language;
use crate::report::aggregate::ReportData;
use crate::report::ReportKind;
use crate::util::format_bytes;

const FONT: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");
const WIDTH: u32 = 960;
const HEIGHT: u32 = 320;
/// Hourly reports are generated 24x more often, so their charts stay smaller.
const COMPACT_WIDTH: u32 = 720;
const COMPACT_HEIGHT: u32 = 230;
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
}

impl YFormat {
    fn format(self, value: f64) -> String {
        match self {
            YFormat::Percent => format!("{value:.0}%"),
            YFormat::Number => format!("{value:.0}"),
        }
    }
}

fn t(lang: Language, en: &'static str, zh: &'static str) -> &'static str {
    match lang {
        Language::En => en,
        Language::Zh => zh,
    }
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

fn ensure_font() {
    // plotters keeps a process-wide font table. Registering from several test
    // or report threads at once can interleave with rendering, so do it once.
    static FONT_INIT: Once = Once::new();
    FONT_INIT.call_once(|| {
        let _ = register_font("sans-serif", FontStyle::Normal, FONT);
    });
}

/// Render every chart that has data. Missing metrics are skipped.
pub fn render_all(data: &ReportData) -> Vec<Chart> {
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
            &[
                (LEGEND_AVG, data.timeline.cpu_avg.clone(), BLUE),
                (LEGEND_PEAK, data.timeline.cpu_max.clone(), AMBER),
            ],
            Some(100.0),
            YFormat::Percent,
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
            &[
                (LEGEND_AVG, data.timeline.mem_avg.clone(), GREEN),
                (LEGEND_PEAK, data.timeline.mem_max.clone(), AMBER),
            ],
            Some(100.0),
            YFormat::Percent,
            (width, height),
        ) {
            charts.push(Chart {
                key: "memory",
                title: t(lang, "Memory usage", "内存使用率").to_string(),
                png,
                px_width: width,
            });
        }

        if let Ok(png) = network_chart(data, (width, height)) {
            charts.push(Chart {
                key: "network",
                title: t(lang, "Public network traffic", "公网网络流量").to_string(),
                png,
                px_width: width,
            });
        }

        if !compact {
            if let Ok(png) = line_chart(
                &data.timeline.labels,
                &[(LEGEND_LOAD, data.timeline.load.clone(), ORANGE)],
                None,
                YFormat::Number,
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
                    .map(|v| v.unwrap_or(0.0))
                    .collect();
                if let Ok(png) = line_chart(
                    &data.timeline.labels,
                    &[(LEGEND_TEMP, values, RED)],
                    None,
                    YFormat::Number,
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

    charts
}

fn line_chart(
    labels: &[String],
    series: &[(&str, Vec<f64>, RGBColor)],
    fixed_max: Option<f64>,
    format: YFormat,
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
        max = (max * 1.15).max(1.0);
    }
    let n = labels.len();
    let x_max = (n.saturating_sub(1)).max(1) as f64;

    let mut buf = vec![0u8; (width * height * 3) as usize];
    {
        let root = BitMapBackend::with_buffer(&mut buf, (width, height)).into_drawing_area();
        root.fill(&BG)?;
        let mut chart = ChartBuilder::on(&root)
            .margin_left(12)
            .margin_right(12)
            .margin_top(14)
            .margin_bottom(6)
            .x_label_area_size(34)
            .y_label_area_size(58)
            .build_cartesian_2d(0f64..x_max, 0f64..max)?;

        chart
            .configure_mesh()
            .x_labels(n.clamp(1, 12))
            .y_labels(5)
            .light_line_style(GRID)
            .axis_style(TEXT)
            .label_style(("sans-serif", 12).into_font().color(&MUTED))
            .x_label_formatter(&|x| {
                let idx = (x.round() as usize).min(n.saturating_sub(1));
                labels.get(idx).cloned().unwrap_or_default()
            })
            .y_label_formatter(&|y| format.format(*y))
            .draw()?;

        for (name, values, color) in series {
            let points: Vec<(f64, f64)> = values
                .iter()
                .enumerate()
                .map(|(i, v)| (i as f64, if v.is_finite() { *v } else { 0.0 }))
                .collect();
            chart
                .draw_series(LineSeries::new(points, color.stroke_width(2)))?
                .label(*name)
                .legend(|(x, y)| {
                    PathElement::new(vec![(x, y), (x + 18, y)], color.stroke_width(3))
                });
        }

        chart
            .configure_series_labels()
            .position(SeriesLabelPosition::UpperRight)
            .background_style(BG.mix(0.85))
            .border_style(GRID)
            .label_font(("sans-serif", 12).into_font().color(&TEXT))
            .draw()?;
    }
    encode_png(width, height, &buf)
}

fn network_chart(data: &ReportData, size: (u32, u32)) -> Result<Vec<u8>> {
    let (width, height) = size;
    let labels = &data.timeline.labels;
    if labels.is_empty() {
        return Ok(Vec::new());
    }
    let rx = &data.timeline.rx;
    let tx = &data.timeline.tx;
    let mut max = 0.0f64;
    for v in rx.iter().chain(tx.iter()) {
        if v.is_finite() {
            max = max.max(*v);
        }
    }
    let max = (max * 1.2).max(1024.0);
    let n = labels.len();
    let x_max = (n.saturating_sub(1)).max(1) as f64;

    let mut buf = vec![0u8; (width * height * 3) as usize];
    {
        let root = BitMapBackend::with_buffer(&mut buf, (width, height)).into_drawing_area();
        root.fill(&BG)?;
        let mut chart = ChartBuilder::on(&root)
            .margin_left(12)
            .margin_right(12)
            .margin_top(14)
            .margin_bottom(6)
            .x_label_area_size(34)
            .y_label_area_size(70)
            .build_cartesian_2d(0f64..x_max, 0f64..max)?;

        chart
            .configure_mesh()
            .x_labels(n.clamp(1, 12))
            .y_labels(5)
            .light_line_style(GRID)
            .axis_style(TEXT)
            .label_style(("sans-serif", 12).into_font().color(&MUTED))
            .x_label_formatter(&|x| {
                let idx = (x.round() as usize).min(n.saturating_sub(1));
                labels.get(idx).cloned().unwrap_or_default()
            })
            .y_label_formatter(&|y| format_bytes(*y))
            .draw()?;

        let bar_width = 0.34;
        chart
            .draw_series(rx.iter().enumerate().map(|(i, v)| {
                Rectangle::new(
                    [(i as f64 - bar_width, 0.0), (i as f64, v.max(0.0).min(max))],
                    SKY.filled(),
                )
            }))?
            .label(LEGEND_DOWNLOAD)
            .legend(|(x, y)| Rectangle::new([(x, y - 5), (x + 14, y + 5)], SKY.filled()));
        chart
            .draw_series(tx.iter().enumerate().map(|(i, v)| {
                Rectangle::new(
                    [(i as f64, 0.0), (i as f64 + bar_width, v.max(0.0).min(max))],
                    PURPLE.filled(),
                )
            }))?
            .label(LEGEND_UPLOAD)
            .legend(|(x, y)| Rectangle::new([(x, y - 5), (x + 14, y + 5)], PURPLE.filled()));

        chart
            .configure_series_labels()
            .position(SeriesLabelPosition::UpperRight)
            .background_style(BG.mix(0.85))
            .border_style(GRID)
            .label_font(("sans-serif", 12).into_font().color(&TEXT))
            .draw()?;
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
            let mut label = mount.mount.clone();
            if label.chars().count() > 30 {
                label = format!(
                    "…{}",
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
        }
    }

    #[test]
    fn renders_charts_as_png() {
        let charts = render_all(&data());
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
        let charts = render_all(&d);
        let keys: Vec<&str> = charts.iter().map(|chart| chart.key).collect();
        assert_eq!(keys, vec!["cpu", "memory", "network"]);
        for chart in &charts {
            let width = u32::from_be_bytes(chart.png[16..20].try_into().unwrap());
            let height = u32::from_be_bytes(chart.png[20..24].try_into().unwrap());
            assert_eq!((width, height), (COMPACT_WIDTH, COMPACT_HEIGHT));
        }
    }

    #[test]
    fn empty_data_renders_nothing() {
        let mut d = data();
        d.timeline = Timeline::default();
        d.mounts.clear();
        assert!(render_all(&d).is_empty());
    }
}
