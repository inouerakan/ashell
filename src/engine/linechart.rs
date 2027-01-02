use std::cell::RefCell;
use std::f64::consts::TAU;
use std::rc::Rc;

use gtk4::cairo;
use gtk4::gdk;
use gtk4::prelude::*;

use super::compiler::{CompileCtx, bind_attr_string, scope_from_locals_and_state};
use super::expr::Expr;
use super::template::{AttrValue, ElementNode};
use super::value::Value;

const DEFAULT_STROKE_WIDTH: f64 = 2.0;
const MIN_STROKE_WIDTH: f64 = 0.5;
const MAX_STROKE_WIDTH: f64 = 12.0;
const DEFAULT_HEIGHT: i32 = 64;
const DEFAULT_WIDTH: i32 = 120;
const AUTO_PAD_RATIO: f64 = 0.10;

#[derive(Debug, Clone)]
pub(crate) struct LineChartData {
    pub series: Vec<f64>,
    pub series2: Vec<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub ref_lines: Vec<f64>,
    pub color: Option<String>,
    pub color2: Option<String>,
    pub smooth: bool,
    pub fill: bool,
    pub dots: bool,
    pub stroke_width: f64,
}

impl Default for LineChartData {
    fn default() -> Self {
        Self {
            series: Vec::new(),
            series2: Vec::new(),
            min: None,
            max: None,
            ref_lines: Vec::new(),
            color: None,
            color2: None,
            smooth: true,
            fill: false,
            dots: false,
            stroke_width: DEFAULT_STROKE_WIDTH,
        }
    }
}

/// Sanitizes `stroke-width` into `[0.5, 12.0]`, falling back to `2.0` on invalid/non-finite input.
pub(crate) fn sanitize_stroke_width(raw: Option<&str>) -> f64 {
    raw.and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map_or(DEFAULT_STROKE_WIDTH, |v| {
            v.clamp(MIN_STROKE_WIDTH, MAX_STROKE_WIDTH)
        })
}

/// Parses a boolean XML attribute with a caller-supplied default.
pub(crate) fn parse_bool_default(raw: Option<&str>, default: bool) -> bool {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("true" | "1" | "yes") => true,
        Some("false" | "0" | "no") => false,
        _ => default,
    }
}

/// Extracts finite `f64` samples from a `StateBus` [`Value`] (`List`, numeric scalar, or CSV string).
pub(crate) fn extract_f64_series(val: &Value) -> Vec<f64> {
    match val {
        Value::List(items) => items
            .iter()
            .filter_map(Value::as_f64)
            .filter(|v| v.is_finite())
            .collect(),
        Value::String(s) => s
            .split(',')
            .filter_map(|tok| tok.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .collect(),
        other => other
            .as_f64()
            .filter(|v| v.is_finite())
            .into_iter()
            .collect(),
    }
}

/// Parses optional reference line thresholds (`"17,31"`, `Value::List`, or single number).
pub(crate) fn parse_ref_lines_value(val: &Value) -> Vec<f64> {
    extract_f64_series(val)
}

pub(crate) fn parse_ref_lines_str(raw: &str) -> Vec<f64> {
    raw.split(',')
        .filter_map(|tok| tok.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .collect()
}

/// Computes the vertical `(min, max)` plotting range across `series` and `series2`.
/// Returns `None` when both series are empty (so draw simply exits with zero NaNs).
/// Applies 10% padding only to auto-scaled bounds and expands constant series by `±1.0`.
pub(crate) fn compute_y_bounds(
    series: &[f64],
    series2: &[f64],
    explicit_min: Option<f64>,
    explicit_max: Option<f64>,
) -> Option<(f64, f64)> {
    let mut iter = series
        .iter()
        .chain(series2.iter())
        .copied()
        .filter(|v| v.is_finite());
    let first = iter.next()?;
    let (mut data_min, mut data_max) = (first, first);
    for v in iter {
        if v < data_min {
            data_min = v;
        }
        if v > data_max {
            data_max = v;
        }
    }

    let exp_min = explicit_min.filter(|v| v.is_finite());
    let exp_max = explicit_max.filter(|v| v.is_finite());

    if let (Some(lo), Some(hi)) = (exp_min, exp_max)
        && hi > lo
    {
        return Some((lo, hi));
    }

    let mut lo = exp_min.unwrap_or(data_min);
    let mut hi = exp_max.unwrap_or(data_max);

    if hi <= lo {
        let center = if exp_min.is_some() && exp_max.is_none() {
            data_min.max(lo)
        } else if exp_max.is_some() && exp_min.is_none() {
            data_max.min(hi)
        } else {
            data_min
        };
        lo = center - 1.0;
        hi = center + 1.0;
        return Some((lo, hi));
    }

    let span = hi - lo;
    let pad = span * AUTO_PAD_RATIO;
    if exp_min.is_none() {
        lo -= pad;
    }
    if exp_max.is_none() {
        hi += pad;
    }

    if hi > lo && lo.is_finite() && hi.is_finite() {
        Some((lo, hi))
    } else {
        Some((data_min - 1.0, data_max + 1.0))
    }
}

/// Maps sample values into widget pixel coordinates `(x, y)` strictly inside the plot rect.
pub(crate) fn map_points(
    values: &[f64],
    y_min: f64,
    y_max: f64,
    left: f64,
    top: f64,
    plot_w: f64,
    plot_h: f64,
) -> Vec<(f64, f64)> {
    let span = (y_max - y_min).max(1e-9);
    let valid: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if valid.is_empty() {
        return Vec::new();
    }
    if valid.len() == 1 {
        let norm = ((valid[0] - y_min) / span).clamp(0.0, 1.0);
        return vec![(left + plot_w * 0.5, top + plot_h * (1.0 - norm))];
    }
    let denom = (valid.len() - 1) as f64;
    valid
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let x = left + (i as f64 / denom) * plot_w;
            let norm = ((v - y_min) / span).clamp(0.0, 1.0);
            let y = top + plot_h * (1.0 - norm);
            (x, y)
        })
        .collect()
}

/// Formats a reference line threshold concisely (`17` instead of `17.0`, `24.5` when fractional).
pub(crate) fn format_ref_label(v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    if (v.fract()).abs() < 1e-6 && v.abs() < 1e9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

fn resolve_color(widget: &gtk4::DrawingArea, raw: Option<&str>, fallback: gdk::RGBA) -> gdk::RGBA {
    let Some(spec) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback;
    };
    if let Some(token) = spec.strip_prefix('@') {
        #[allow(deprecated)]
        if let Some(rgba) = widget.style_context().lookup_color(token) {
            return rgba;
        }
    }
    gdk::RGBA::parse(spec).unwrap_or(fallback)
}

fn trace_curve(
    cr: &cairo::Context,
    pts: &[(f64, f64)],
    smooth: bool,
    top: f64,
    bottom: f64,
) {
    let Some(&(x0, y0)) = pts.first() else {
        return;
    };
    cr.move_to(x0, y0);
    if pts.len() == 1 {
        return;
    }
    if !smooth || pts.len() == 2 {
        for &(x, y) in &pts[1..] {
            cr.line_to(x, y);
        }
        return;
    }

    // Catmull-Rom spline converted to cubic Bezier segments; control-point Y is clamped
    // inside `[top, bottom]` so sharp spikes never overshoot outside the chart bounds.
    let n = pts.len();
    for i in 0..(n - 1) {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < n { pts[i + 2] } else { pts[n - 1] };

        let c1x = p1.0 + (p2.0 - p0.0) / 6.0;
        let c1y = (p1.1 + (p2.1 - p0.1) / 6.0).clamp(top, bottom);
        let c2x = p2.0 - (p3.0 - p1.0) / 6.0;
        let c2y = (p2.1 - (p3.1 - p1.1) / 6.0).clamp(top, bottom);
        cr.curve_to(c1x, c1y, c2x, c2y, p2.0, p2.1);
    }
}

fn draw_chart(area: &gtk4::DrawingArea, cr: &cairo::Context, width: i32, height: i32, data: &LineChartData) {
    if width <= 4 || height <= 4 {
        return;
    }
    let Some((y_min, y_max)) = compute_y_bounds(&data.series, &data.series2, data.min, data.max)
    else {
        return;
    };

    let base_color = area.color();
    let col1 = resolve_color(area, data.color.as_deref(), base_color);
    let col2_default = gdk::RGBA::new(
        base_color.red(),
        base_color.green(),
        base_color.blue(),
        (base_color.alpha() * 0.55).clamp(0.1, 1.0),
    );
    let col2 = resolve_color(area, data.color2.as_deref(), col2_default);

    let pad_x = (data.stroke_width * 1.5).max(if data.dots { 4.5 } else { 3.0 });
    let pad_y = (data.stroke_width * 1.5).max(if data.dots { 4.5 } else { 3.0 });
    let right_label_pad = if data.ref_lines.is_empty() { 0.0 } else { 26.0 };

    let left = pad_x;
    let top = pad_y;
    let plot_w = (f64::from(width) - pad_x * 2.0 - right_label_pad).max(1.0);
    let plot_h = (f64::from(height) - pad_y * 2.0).max(1.0);
    let bottom = top + plot_h;
    let span = (y_max - y_min).max(1e-9);

    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_line_cap(cairo::LineCap::Round);

    // 1. Optional dashed horizontal reference lines + tiny edge label.
    if !data.ref_lines.is_empty() {
        cr.set_font_size(9.5);
        cr.set_line_width(1.0);
        cr.set_dash(&[4.0, 4.0], 0.0);
        let ref_alpha = (base_color.alpha() * 0.36).clamp(0.08, 0.7);
        cr.set_source_rgba(
            f64::from(base_color.red()),
            f64::from(base_color.green()),
            f64::from(base_color.blue()),
            f64::from(ref_alpha),
        );

        for &rv in &data.ref_lines {
            if !rv.is_finite() {
                continue;
            }
            let norm = (rv - y_min) / span;
            if !(-0.05..=1.05).contains(&norm) {
                continue;
            }
            let y = (top + plot_h * (1.0 - norm)).clamp(top, bottom);
            cr.move_to(left, y);
            cr.line_to(left + plot_w, y);
            let _ = cr.stroke();

            let label = format_ref_label(rv);
            if !label.is_empty() {
                cr.set_dash(&[], 0.0);
                let text_alpha = (base_color.alpha() * 0.62).clamp(0.15, 0.9);
                cr.set_source_rgba(
                    f64::from(base_color.red()),
                    f64::from(base_color.green()),
                    f64::from(base_color.blue()),
                    f64::from(text_alpha),
                );
                let ty = (y + 3.0).clamp(top + 8.0, bottom);
                cr.move_to(left + plot_w + 4.0, ty);
                let _ = cr.show_text(&label);
                cr.set_dash(&[4.0, 4.0], 0.0);
                cr.set_source_rgba(
                    f64::from(base_color.red()),
                    f64::from(base_color.green()),
                    f64::from(base_color.blue()),
                    f64::from(ref_alpha),
                );
            }
        }
        cr.set_dash(&[], 0.0);
    }

    // 2. Primary series fill (soft vertical gradient under the curve).
    let pts1 = map_points(&data.series, y_min, y_max, left, top, plot_w, plot_h);
    if data.fill && pts1.len() >= 2 {
        let first_x = pts1[0].0;
        let last_x = pts1[pts1.len() - 1].0;
        trace_curve(cr, &pts1, data.smooth, top, bottom);
        cr.line_to(last_x, bottom);
        cr.line_to(first_x, bottom);
        cr.close_path();

        let grad = cairo::LinearGradient::new(0.0, top, 0.0, bottom);
        grad.add_color_stop_rgba(
            0.0,
            f64::from(col1.red()),
            f64::from(col1.green()),
            f64::from(col1.blue()),
            f64::from(col1.alpha() * 0.30),
        );
        grad.add_color_stop_rgba(
            1.0,
            f64::from(col1.red()),
            f64::from(col1.green()),
            f64::from(col1.blue()),
            0.0,
        );
        if cr.set_source(&grad).is_ok() {
            let _ = cr.fill();
        }
    }

    // 3. Secondary series curve (drawn behind primary curve for clean layering).
    let pts2 = map_points(&data.series2, y_min, y_max, left, top, plot_w, plot_h);
    if pts2.len() >= 2 {
        cr.set_source_rgba(
            f64::from(col2.red()),
            f64::from(col2.green()),
            f64::from(col2.blue()),
            f64::from(col2.alpha()),
        );
        cr.set_line_width((data.stroke_width * 0.88).max(MIN_STROKE_WIDTH));
        trace_curve(cr, &pts2, data.smooth, top, bottom);
        let _ = cr.stroke();
    }

    // 4. Primary series curve.
    if pts1.len() >= 2 {
        cr.set_source_rgba(
            f64::from(col1.red()),
            f64::from(col1.green()),
            f64::from(col1.blue()),
            f64::from(col1.alpha()),
        );
        cr.set_line_width(data.stroke_width);
        trace_curve(cr, &pts1, data.smooth, top, bottom);
        let _ = cr.stroke();
    }

    // 5. Optional dots (and always show single-point marker so 1-element series stays visible).
    let dot_r = (data.stroke_width * 1.45).clamp(2.5, 6.0);
    if (data.dots || pts2.len() == 1) && !pts2.is_empty() {
        cr.set_source_rgba(
            f64::from(col2.red()),
            f64::from(col2.green()),
            f64::from(col2.blue()),
            f64::from(col2.alpha()),
        );
        for &(x, y) in &pts2 {
            cr.arc(x, y, dot_r * 0.9, 0.0, TAU);
            let _ = cr.fill();
        }
    }
    if (data.dots || pts1.len() == 1) && !pts1.is_empty() {
        cr.set_source_rgba(
            f64::from(col1.red()),
            f64::from(col1.green()),
            f64::from(col1.blue()),
            f64::from(col1.alpha()),
        );
        for &(x, y) in &pts1 {
            cr.arc(x, y, dot_r, 0.0, TAU);
            let _ = cr.fill();
        }
    }
}

fn bind_series_attr(
    attr: &AttrValue,
    ctx: &CompileCtx,
    area: &gtk4::DrawingArea,
    state: &Rc<RefCell<LineChartData>>,
    is_secondary: bool,
) {
    let raw = match attr {
        AttrValue::Static(s) => s.trim(),
        AttrValue::Template(_) => {
            let area_cb = area.clone();
            let st_cb = Rc::clone(state);
            bind_attr_string(attr, ctx, move |rendered| {
                let vals = parse_ref_lines_str(&rendered);
                let changed = {
                    let mut g = st_cb.borrow_mut();
                    let slot = if is_secondary {
                        &mut g.series2
                    } else {
                        &mut g.series
                    };
                    if *slot != vals {
                        *slot = vals;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    area_cb.queue_draw();
                }
            });
            return;
        }
    };

    let Ok(expr) = Expr::parse(raw) else {
        eprintln!("shellie: <linechart> ekspresi series tidak valid: '{raw}'");
        return;
    };
    let keys = expr.referenced_keys();
    let bus = ctx.bus.clone();
    let locals = ctx.snapshot_locals();
    let ls = ctx.snapshot_local_state();
    let area_cb = area.clone();
    let st_cb = Rc::clone(state);
    ctx.bind_keys(keys, move || {
        let scope = scope_from_locals_and_state(&locals, ls.as_ref());
        let vals = expr
            .eval(&bus, &scope)
            .map(|v| extract_f64_series(&v))
            .unwrap_or_default();
        let changed = {
            let mut g = st_cb.borrow_mut();
            let slot = if is_secondary {
                &mut g.series2
            } else {
                &mut g.series
            };
            if *slot != vals {
                *slot = vals;
                true
            } else {
                false
            }
        };
        if changed {
            area_cb.queue_draw();
        }
    });
}

fn bind_opt_number_attr(
    attr: &AttrValue,
    ctx: &CompileCtx,
    area: &gtk4::DrawingArea,
    state: &Rc<RefCell<LineChartData>>,
    is_max: bool,
) {
    match attr {
        AttrValue::Static(s) => {
            if let Ok(num) = s.trim().parse::<f64>() {
                let val = num.is_finite().then_some(num);
                let mut g = state.borrow_mut();
                if is_max {
                    g.max = val;
                } else {
                    g.min = val;
                }
                return;
            }
            if let Ok(expr) = Expr::parse(s.trim()) {
                let keys = expr.referenced_keys();
                let bus = ctx.bus.clone();
                let locals = ctx.snapshot_locals();
                let ls = ctx.snapshot_local_state();
                let area_cb = area.clone();
                let st_cb = Rc::clone(state);
                ctx.bind_keys(keys, move || {
                    let scope = scope_from_locals_and_state(&locals, ls.as_ref());
                    let val = expr
                        .eval(&bus, &scope)
                        .ok()
                        .and_then(|v| v.as_f64())
                        .filter(|n| n.is_finite());
                    let changed = {
                        let mut g = st_cb.borrow_mut();
                        let slot = if is_max { &mut g.max } else { &mut g.min };
                        if *slot != val {
                            *slot = val;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        area_cb.queue_draw();
                    }
                });
            }
        }
        AttrValue::Template(_) => {
            let area_cb = area.clone();
            let st_cb = Rc::clone(state);
            bind_attr_string(attr, ctx, move |rendered| {
                let val = rendered
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite());
                let changed = {
                    let mut g = st_cb.borrow_mut();
                    let slot = if is_max { &mut g.max } else { &mut g.min };
                    if *slot != val {
                        *slot = val;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    area_cb.queue_draw();
                }
            });
        }
    }
}

fn bind_ref_lines_attr(
    attr: &AttrValue,
    ctx: &CompileCtx,
    area: &gtk4::DrawingArea,
    state: &Rc<RefCell<LineChartData>>,
) {
    match attr {
        AttrValue::Static(s) => {
            let parsed = parse_ref_lines_str(s);
            // If static CSV parsed at least one value or string is empty, apply directly.
            if !parsed.is_empty() || s.trim().is_empty() {
                state.borrow_mut().ref_lines = parsed;
                return;
            }
            if let Ok(expr) = Expr::parse(s.trim()) {
                let keys = expr.referenced_keys();
                let bus = ctx.bus.clone();
                let locals = ctx.snapshot_locals();
                let ls = ctx.snapshot_local_state();
                let area_cb = area.clone();
                let st_cb = Rc::clone(state);
                ctx.bind_keys(keys, move || {
                    let scope = scope_from_locals_and_state(&locals, ls.as_ref());
                    let vals = expr
                        .eval(&bus, &scope)
                        .map(|v| parse_ref_lines_value(&v))
                        .unwrap_or_default();
                    let changed = {
                        let mut g = st_cb.borrow_mut();
                        if g.ref_lines != vals {
                            g.ref_lines = vals;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        area_cb.queue_draw();
                    }
                });
            }
        }
        AttrValue::Template(_) => {
            let area_cb = area.clone();
            let st_cb = Rc::clone(state);
            bind_attr_string(attr, ctx, move |rendered| {
                let vals = parse_ref_lines_str(&rendered);
                let changed = {
                    let mut g = st_cb.borrow_mut();
                    if g.ref_lines != vals {
                        g.ref_lines = vals;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    area_cb.queue_draw();
                }
            });
        }
    }
}

/// Compiles a native `<linechart>` widget powered by `gtk4::DrawingArea` + Cairo.
/// Redraws strictly on data change or resize (0.0% idle CPU).
pub(crate) fn compile_linechart(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let area = gtk4::DrawingArea::new();
    if el.static_attr("width").is_none() {
        area.set_content_width(DEFAULT_WIDTH);
    }
    if el.static_attr("height").is_none() {
        area.set_content_height(DEFAULT_HEIGHT);
    }

    let state = Rc::new(RefCell::new(LineChartData {
        smooth: parse_bool_default(el.static_attr("smooth"), true),
        fill: parse_bool_default(el.static_attr("fill"), false),
        dots: parse_bool_default(el.static_attr("dots"), false),
        stroke_width: sanitize_stroke_width(el.static_attr("stroke-width")),
        ..LineChartData::default()
    }));

    if let Some(attr) = el.attr("series") {
        bind_series_attr(attr, ctx, &area, &state, false);
    }
    if let Some(attr) = el.attr("series2") {
        bind_series_attr(attr, ctx, &area, &state, true);
    }
    if let Some(attr) = el.attr("min") {
        bind_opt_number_attr(attr, ctx, &area, &state, false);
    }
    if let Some(attr) = el.attr("max") {
        bind_opt_number_attr(attr, ctx, &area, &state, true);
    }
    if let Some(attr) = el.attr("ref-lines") {
        bind_ref_lines_attr(attr, ctx, &area, &state);
    }
    if let Some(attr) = el.attr("color") {
        let area_cb = area.clone();
        let st_cb = Rc::clone(&state);
        bind_attr_string(attr, ctx, move |c| {
            let next = (!c.trim().is_empty()).then(|| c.trim().to_owned());
            let changed = {
                let mut g = st_cb.borrow_mut();
                if g.color != next {
                    g.color = next;
                    true
                } else {
                    false
                }
            };
            if changed {
                area_cb.queue_draw();
            }
        });
    }
    if let Some(attr) = el.attr("color2") {
        let area_cb = area.clone();
        let st_cb = Rc::clone(&state);
        bind_attr_string(attr, ctx, move |c| {
            let next = (!c.trim().is_empty()).then(|| c.trim().to_owned());
            let changed = {
                let mut g = st_cb.borrow_mut();
                if g.color2 != next {
                    g.color2 = next;
                    true
                } else {
                    false
                }
            };
            if changed {
                area_cb.queue_draw();
            }
        });
    }

    let st_draw = Rc::clone(&state);
    area.set_draw_func(move |widget, cr, w, h| {
        let data = st_draw.borrow();
        draw_chart(widget, cr, w, h, &data);
    });

    area.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_linechart_attrs_and_extracts_numeric_series() {
        assert_eq!(sanitize_stroke_width(None), 2.0);
        assert_eq!(sanitize_stroke_width(Some("0.1")), 0.5);
        assert_eq!(sanitize_stroke_width(Some("99")), 12.0);
        assert_eq!(sanitize_stroke_width(Some("NaN")), 2.0);
        assert_eq!(sanitize_stroke_width(Some("bad")), 2.0);
        assert_eq!(sanitize_stroke_width(Some("3.25")), 3.25);

        assert!(parse_bool_default(None, true));
        assert!(!parse_bool_default(Some("false"), true));
        assert!(parse_bool_default(Some("yes"), false));

        let list = Value::List(vec![
            Value::Int(17),
            Value::Float(24.5),
            Value::from("31"),
            Value::Float(f64::NAN),
            Value::from("oops"),
            Value::Float(f64::INFINITY),
        ]);
        assert_eq!(extract_f64_series(&list), vec![17.0, 24.5, 31.0]);
        assert_eq!(parse_ref_lines_str("17, 31, bad"), vec![17.0, 31.0]);
        assert_eq!(format_ref_label(17.0), "17");
        assert_eq!(format_ref_label(24.5), "24.5");
    }

    #[test]
    fn computes_safe_bounds_and_points_for_empty_single_and_constant_series() {
        // Empty series -> None (no NaN / no panic).
        assert_eq!(compute_y_bounds(&[], &[], None, None), None);
        assert_eq!(compute_y_bounds(&[f64::NAN], &[], None, None), None);
        assert!(map_points(&[], 0.0, 10.0, 0.0, 0.0, 100.0, 50.0).is_empty());

        // Single element -> padded around value, centered horizontally.
        let (lo, hi) = compute_y_bounds(&[25.0], &[], None, None).unwrap();
        assert_eq!((lo, hi), (24.0, 26.0));
        let single_pt = map_points(&[25.0], lo, hi, 10.0, 5.0, 100.0, 50.0);
        assert_eq!(single_pt, vec![(60.0, 30.0)]);

        // Constant series -> expanded ±1.0 so curve stays centered without division by zero.
        let (clo, chi) = compute_y_bounds(&[42.0, 42.0, 42.0], &[42.0], None, None).unwrap();
        assert_eq!((clo, chi), (41.0, 43.0));
        let cpts = map_points(&[42.0, 42.0, 42.0], clo, chi, 0.0, 0.0, 100.0, 40.0);
        assert!(cpts.iter().all(|(_, y)| (*y - 20.0).abs() < 1e-6));

        // Auto-scale combines series & series2 with 10% padding only on auto ends.
        let (alo, ahi) = compute_y_bounds(&[10.0, 20.0], &[30.0], None, None).unwrap();
        assert!((alo - 8.0).abs() < 1e-6);
        assert!((ahi - 32.0).abs() < 1e-6);

        // Explicit min stays pinned without downward padding.
        let (plo, phi) = compute_y_bounds(&[10.0, 20.0], &[], Some(0.0), None).unwrap();
        assert_eq!(plo, 0.0);
        assert!((phi - 22.0).abs() < 1e-6);

        // Invalid explicit range (min >= max) falls back safely.
        let (flo, fhi) = compute_y_bounds(&[10.0, 20.0], &[], Some(50.0), Some(10.0)).unwrap();
        assert!(fhi > flo);
    }

    #[test]
    fn parses_linechart_xml_element_and_attributes() {
        let xml = r##"<window name="chart-test">
  <linechart series="source.weather.high"
             series2="source.weather.low"
             min="0"
             max="40"
             smooth="true"
             fill="true"
             dots="true"
             ref-lines="17,31"
             color="@accent_sky"
             color2="#989ea8"
             stroke-width="2.5"
             height="80" />
</window>"##;
        let parsed = super::super::template::parse_file("chart-test.xml", xml).unwrap();
        let super::super::template::TemplateNode::Element(win) = &parsed.nodes[0] else {
            panic!("expected window");
        };
        let super::super::template::TemplateNode::Element(lc) = &win.children[0] else {
            panic!("expected linechart");
        };
        assert_eq!(lc.tag, "linechart");
        assert_eq!(lc.static_attr("series"), Some("source.weather.high"));
        assert_eq!(lc.static_attr("series2"), Some("source.weather.low"));
        assert_eq!(lc.static_attr("ref-lines"), Some("17,31"));
        assert_eq!(lc.static_attr("stroke-width"), Some("2.5"));
    }
}
