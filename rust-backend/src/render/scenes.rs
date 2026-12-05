use super::*;
use chrono::Timelike;

pub(super) fn scene<'a>(a: &'a Assets, v: &Value, name: &str, phase: f64) -> Canvas<'a> {
    match name {
        "fireflies" => fireflies(a, v, phase),
        "weather" => weather(a, v, phase),
        "sand" => sand(a, v, phase),
        "pushbox" => pushbox(a, v, phase),
        "clock" => clock(a, v),
        "system" => system(a, v, phase, false),
        "sky" => sky(a, v, phase),
        "lava" => lava(a, v, phase),
        "matrix" => matrix(a, v, phase),
        "garden" => garden(a, v, phase),
        "aquarium" => aquarium(a, v, phase),
        _ => card(a, v),
    }
}
fn base<'a>(a: &'a Assets, v: &Value, right: Option<String>) -> Canvas<'a> {
    let mut c = Canvas::new(240, a);
    c.text(
        &when(v).format("%H:%M").to_string(),
        12.,
        12.,
        18,
        WHITE,
        false,
    );
    if let Some(right) = right {
        c.right(&right, 12., 14, MUTED, false, 12.);
    }
    c
}
fn agents(v: &Value) -> Vec<(String, String, Color, String)> {
    let mut out = vec![];
    for p in pages(v) {
        let state = string(&p["state"]);
        if state != "working" && !needs(state) {
            continue;
        }
        let key = canonical(string(&p["source"]));
        if !key.is_empty() && !out.iter().any(|(k, _, _, _)| k == &key) {
            let (label, color) = identity(&key);
            out.push((key, label, color, state.to_string()));
        }
        if out.len() == 6 {
            break;
        }
    }
    out
}
fn per_source(v: &Value) -> Vec<(String, f64)> {
    let mut out = vec![];
    if let Some(data) = v["stats"]["per_source"].as_object() {
        for (s, value) in data {
            let seconds = if value.is_object() {
                ["seconds", "today_seconds", "work_seconds"]
                    .iter()
                    .find_map(|k| value.get(k))
                    .map(num)
                    .unwrap_or(0.)
            } else {
                num(value)
            };
            if seconds > 0. {
                out.push((canonical(s), seconds));
            }
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.truncate(6);
    out
}
fn legend(c: &mut Canvas<'_>, agents: &[(String, String, Color, String)]) {
    for (i, (source, label, color, _)) in agents.iter().take(6).enumerate() {
        let x = 12 + (i % 3) as i32 * 76;
        let y = 196 + (i / 3) as i32 * 22;
        if !c.icon(source, 14, x, y) {
            c.rect(
                (x + 2) as f64,
                (y + 2) as f64,
                (x + 11) as f64,
                (y + 11) as f64,
                *color,
            );
        }
        c.elide(
            label,
            (x + 18) as f64,
            (y + 1) as f64,
            10,
            *color,
            false,
            55.,
        );
    }
}
fn seconds(v: &Value, phase: f64) -> f64 {
    num(&v["now"]) + phase * number(&v["_animation_seconds"], 60.)
}
fn idle_phase(v: &Value, phase: f64, period: f64) -> f64 {
    if v["_native_scene"].as_bool() == Some(false) {
        phase
    } else {
        (seconds(v, phase) / period).rem_euclid(1.)
    }
}

fn fireflies<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let agents = agents(v);
    let mut c = base(a, v, Some(format!("{} Agent", agents.len())));
    for i in 0..34 {
        let x = (9 + i * 7) as f64;
        let h = (4 + (i * 13) % 17) as f64;
        c.line(
            &[(x, 185.), (x + (i % 3) as f64 - 1., 185. - h)],
            rgb("#466440"),
            1.,
        );
    }
    for (x, y) in [(31, 58), (104, 48), (197, 57), (157, 88), (64, 108)] {
        c.pixel(x, y, rgb("#53594D"));
    }
    c.ellipse(199., 45., 211., 57., rgb("#D6DEC1"));
    c.ellipse(204., 42., 214., 53., BG);
    for (i, (_, _, color, state)) in agents.iter().enumerate() {
        let angle = phase * TAU + i as f64 * 2.2;
        let x = 40. + (i % 3) as f64 * 78. + angle.sin() * 11.;
        let y = if needs(state) {
            166.
        } else {
            80. + (i / 3) as f64 * 58. + (angle * 2. + i as f64).cos() * 9.
        };
        let p = (1. + angle.sin()) / 2.;
        c.circle(x, y, 13., mix(*color, 0.13 + p * 0.08, BG));
        c.circle(x, y, 6., mix(*color, 0.55 + p * 0.45, BG));
        c.ellipse(x - 7., y - 11., x - 1., y - 7., rgb("#9DA38B"));
        c.ellipse(x + 1., y - 11., x + 7., y - 7., rgb("#9DA38B"));
        c.rect(x - 1., y - 10., x + 1., y - 6., rgb("#D6DEC1"));
    }
    legend(&mut c, &agents);
    c
}
fn weather<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let pages = pages(v);
    let working = pages
        .iter()
        .filter(|p| string(&p["state"]) == "working")
        .count();
    let attention = pages.iter().filter(|p| needs(string(&p["state"]))).count();
    let agents = agents(v);
    let colors: Vec<_> = if agents.is_empty() {
        vec![rgb("#90B5EA")]
    } else {
        agents.iter().map(|a| a.2).collect()
    };
    let mut c = base(a, v, Some(format!("{working} 工作中")));
    c.grid((13, 46, 225, 180), 6);
    for i in 0..(working * 10).min(72) {
        let x = (18 + (i * 37) % 204) as f64;
        let y = 48. + (i as f64 * 23. + phase * 136.).rem_euclid(136.);
        c.rect(
            x,
            y,
            x + 1.,
            y + 3.,
            mix(colors[i % colors.len()], 0.5 + (i % 3) as f64 * 0.2, BG),
        );
    }
    if attention > 0 && phase < 0.18 {
        c.line(
            &[(150., 51.), (139., 76.), (151., 73.), (139., 100.)],
            rgb("#F4D774"),
            3.,
        );
    }
    if working == 0 {
        c.circle(120., 103., 20., rgb("#DBCE8D"));
        for i in 0..8 {
            let angle = i as f64 * TAU / 8.;
            c.line(
                &[
                    (120. + angle.cos() * 27., 103. + angle.sin() * 27.),
                    (120. + angle.cos() * 33., 103. + angle.sin() * 33.),
                ],
                rgb("#DBCE8D"),
                2.,
            );
        }
    }
    legend(&mut c, &agents);
    c
}
fn sand<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let mut c = base(a, v, Some(duration(num(&v["stats"]["today_seconds"]))));
    c.grid((12, 48, 228, 224), 6);
    let records = per_source(v);
    let total = records.iter().map(|r| r.1).sum::<f64>();
    if total > 0. {
        for y in (98..226).step_by(5) {
            let width = (y - 90) as f64 * 0.8;
            let fraction = 1. - ((y - 98) as f64 / 127.).powi(2);
            let mut cumulative = 0.;
            let mut color = identity(&records.last().unwrap().0).1;
            for (source, seconds) in &records {
                cumulative += seconds / total;
                if fraction <= cumulative {
                    color = identity(source).1;
                    break;
                }
            }
            for x in (12..230).step_by(5) {
                if ((x - 120) as f64).abs() < width {
                    c.ellipse(x as f64, y as f64, x as f64 + 2., y as f64 + 2., color);
                }
            }
        }
    }
    for (i, (source, secs)) in records.iter().enumerate() {
        let x = 117. + (i * 7 % 9) as f64;
        let y = 51. + (phase * 66. + i as f64 * 13.).rem_euclid(66.);
        c.rect(x, y, x + 2., y + 2., identity(source).1);
        let x = 12 + (i / 3) as i32 * 110;
        let y = 42 + (i % 3) as i32 * 18;
        let color = identity(source).1;
        if !c.icon(source, 12, x, y) {
            c.ellipse(
                (x + 2) as f64,
                (y + 2) as f64,
                (x + 9) as f64,
                (y + 9) as f64,
                color,
            );
        }
        c.elide(
            &identity(source).0,
            (x + 16) as f64,
            y as f64,
            10,
            color,
            false,
            47.,
        );
        c.elide(
            &duration(*secs),
            (x + 66) as f64,
            y as f64,
            10,
            color,
            false,
            40.,
        );
    }
    c
}
fn pushbox<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let agents = agents(v);
    let mut c = base(a, v, Some(format!("{} Agent", agents.len())));
    let mut attention = 0;
    for (i, (source, _, color, state)) in agents.iter().enumerate() {
        let y = 53. + i as f64 * 27.;
        c.line(&[(42., y + 16.), (226., y + 16.)], rgb("#3D433B"), 1.);
        c.icon(source, 17, 13, y as i32 - 1);
        let held = needs(state);
        let x = if held {
            attention += 1;
            65. + i as f64 * 9.
        } else {
            55. + (1. + (phase * TAU + i as f64 * 0.9).sin()) * 63.
        };
        c.ellipse(x - 7., y, x + 5., y + 12., *color);
        c.pixel((x + if held { 0. } else { 2. }) as i32, (y + 4.) as i32, BG);
        c.outline(x + 8., y - 1., x + 23., y + 14., *color, 2.);
        c.line(
            &[(x + 10., y + 12.), (x + 21., y + 1.)],
            mix(*color, 0.65, BG),
            1.,
        );
        c.ring(220., y + 9., 5., rgb("#5B7B48"));
    }
    if attention > 0 {
        c.text(
            &format!("{attention} 待你处理"),
            12.,
            219.,
            12,
            ORANGE,
            false,
        );
    }
    c
}
fn clock<'a>(a: &'a Assets, v: &Value) -> Canvas<'a> {
    let mut c = Canvas::new(240, a);
    let n = when(v);
    c.text(&n.format("%H").to_string(), 12., 27., 76, WHITE, true);
    c.text(&n.format("%M").to_string(), 12., 105., 76, WHITE, true);
    for i in 0..12 {
        let angle = i as f64 * TAU / 12. - PI / 2.;
        c.circle(
            188. + angle.cos() * 27.,
            126. + angle.sin() * 27.,
            1.,
            mix(GREEN, 0.3, BG),
        );
    }
    let second = num(&v["now"]).floor().rem_euclid(60.);
    let angle = second * TAU / 60. - PI / 2.;
    c.line(
        &[
            (188., 126.),
            (188. + angle.cos() * 23., 126. + angle.sin() * 23.),
        ],
        GREEN,
        2.,
    );
    c.circle(188., 126., 2., GREEN);
    c.text(&date(v), 13., 211., 17, GREEN, false);
    c
}

fn history(v: &Value, key: &str) -> Vec<(f64, f64)> {
    let now = num(&v["now"]);
    let raw = &v["metrics"]["history"];
    let sequence = if raw.is_object() {
        raw[key].as_array()
    } else {
        raw.as_array()
    };
    let Some(sequence) = sequence else {
        return vec![];
    };
    sequence
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let (at, value) = if e.is_object() {
                let at = ["at", "time", "timestamp"]
                    .iter()
                    .find_map(|k| e[*k].as_f64())?;
                let value = e[key].as_f64().or(e["value"].as_f64())?;
                (at, value)
            } else {
                (
                    now - 180. + i as f64 / (sequence.len().saturating_sub(1)).max(1) as f64 * 180.,
                    e.as_f64()?,
                )
            };
            if at.is_finite() && value.is_finite() && at >= now - 180. && at <= now {
                Some((at, value.clamp(0., 100.)))
            } else {
                None
            }
        })
        .collect()
}
pub(super) fn system<'a>(a: &'a Assets, v: &Value, phase: f64, small: bool) -> Canvas<'a> {
    let cpu = v["metrics"]["cpu"]
        .as_f64()
        .filter(|n| n.is_finite())
        .map(|n| format!("{:.0}", n.clamp(0., 100.)))
        .unwrap_or("—".into());
    let memory = v["metrics"]["memory"]
        .as_f64()
        .filter(|n| n.is_finite())
        .map(|n| format!("{:.0}", n.clamp(0., 100.)))
        .unwrap_or("—".into());
    let mut c = if small {
        Canvas::new(128, a)
    } else {
        base(a, v, None)
    };
    if small {
        c.text("CPU", 7., 6., 12, MUTED, false);
        c.right("内存", 6., 12, PURPLE, false, 7.);
        c.text(&cpu, 7., 27., 33, WHITE, true);
        c.right(&memory, 32., 26, PURPLE, true, 7.);
        c.text("%", 7., 63., 12, MUTED, false);
        c.right("%", 63., 12, MUTED, false, 7.);
        for y in [82., 101., 121.] {
            c.line(&[(7., y), (120., y)], GRID, 1.);
        }
    } else {
        c.text(&cpu, 12., 47., 49, WHITE, true);
        c.text(
            if cpu == "—" { "CPU" } else { "% CPU" },
            111.,
            67.,
            15,
            MUTED,
            false,
        );
        let memory_label = if memory == "—" {
            "内存 —".into()
        } else {
            format!("内存 {memory}%")
        };
        c.right(&memory_label, 98., 14, PURPLE, false, 12.);
        for y in [113., 142., 171., 200.] {
            c.line(&[(12., y), (228., y)], GRID, 1.);
        }
    }
    let now = num(&v["now"]);
    for (key, color) in [("memory", PURPLE), ("cpu", GREEN)] {
        let points: Vec<_> = history(v, key)
            .iter()
            .map(|(at, n)| {
                if small {
                    (7. + (at - now + 180.) / 180. * 113., 121. - n * 0.42)
                } else {
                    (12. + (at - now + 180.) / 180. * 216., 199. - n * 0.87)
                }
            })
            .collect();
        if points.len() > 1 {
            c.line(&points, color, if small { 1. } else { 2. });
        }
        if !small {
            if let Some((x, y)) = points.last() {
                c.circle(*x, *y, if phase < 0.5 { 2. } else { 3. }, color);
            }
        }
    }
    if !small {
        c.text("3分钟前", 12., 216., 11, MUTED, false);
        c.right("现在", 216., 11, MUTED, false, 12.);
    }
    c
}

const STARS: [(i32, i32); 18] = [
    (29, 34),
    (54, 65),
    (91, 52),
    (131, 28),
    (151, 70),
    (211, 94),
    (24, 119),
    (77, 103),
    (117, 87),
    (194, 128),
    (157, 117),
    (49, 145),
    (104, 143),
    (218, 48),
    (69, 22),
    (202, 155),
    (139, 151),
    (17, 81),
];
fn weather_kind(code: i64) -> &'static str {
    match code {
        45 | 48 => "fog",
        71 | 73 | 75 | 77 | 85 | 86 => "snow",
        95 | 96 | 99 => "storm",
        51 | 53 | 55 | 56 | 57 | 61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => "rain",
        2 | 3 => "cloud",
        _ => "clear",
    }
}
fn landscape(c: &mut Canvas<'_>) {
    c.polygon(
        &[
            (0., 186.),
            (48., 165.),
            (94., 180.),
            (145., 159.),
            (202., 174.),
            (240., 166.),
            (240., 240.),
            (0., 240.),
        ],
        BG,
    );
}
fn cloud(width: u32, dusk: bool, layer: usize, night: bool) -> RgbaImage {
    let scale = 3;
    let mut sprite = RgbaImage::new(width * scale, 24 * scale);
    let color = if night {
        [111, 128, 151, 150 + layer as u8 * 15]
    } else if dusk {
        [216, 190, 182, 155]
    } else {
        [216, 231, 230, 150 + layer as u8 * 15]
    };
    let w = width as f64;
    for (x1, y1, x2, y2) in [
        (2., 12f64, w - 2., 23f64),
        (w * 0.13, 6., w * 0.48, 23.),
        (w * 0.35, 1., w * 0.70, 23.),
        (w * 0.58, 8., w * 0.89, 23.),
    ] {
        let cx = ((x1 + x2) / 2. * 3.).round() as i32;
        let cy = ((y1 + y2) / 2. * 3.).round() as i32;
        let rx = ((x2 - x1) / 2. * 3.).round() as i32;
        let ry = ((y2 - y1) / 2. * 3.).round() as i32;
        imageproc::drawing::draw_filled_ellipse_mut(
            &mut sprite,
            (cx, cy),
            rx,
            ry,
            image::Rgba(color),
        );
    }
    resize(&sprite, width, 24, FilterType::Lanczos3)
}
fn sky_position(body: &Value) -> Option<(f64, f64)> {
    let alt = body["altitude_deg"].as_f64()?;
    let az = body["azimuth_deg"].as_f64()?;
    if body["above_horizon"].as_bool() != Some(true) {
        return None;
    }
    Some((
        (120. - 86. * az.to_radians().sin()).round(),
        (174. - alt.clamp(0., 90.) / 90. * 124.).round(),
    ))
}
fn moon(fraction: f64, tilt: f64, night: bool) -> RgbaImage {
    let mut disc = RgbaImage::new(78, 78);
    let z = 2. * fraction.clamp(0., 1.) - 1.;
    let plane = (1. - z * z).max(0.).sqrt();
    let angle = tilt.to_radians();
    let lx = -angle.sin() * plane;
    let ly = angle.cos() * plane;
    for (py, row) in disc.rows_mut().enumerate() {
        let v = 1. - (py as f64 + 0.5) / 39.;
        for (px, p) in row.enumerate() {
            let u = (px as f64 + 0.5) / 39. - 1.;
            let distance = u * u + v * v;
            if distance <= 1. {
                let lit = u * lx + v * ly + (1. - distance).sqrt() * z > 0.;
                *p = image::Rgba(if lit {
                    [224, 229, 216, if night { 255 } else { 210 }]
                } else {
                    [30, 41, 58, if night { 210 } else { 30 }]
                });
            }
        }
    }
    resize(&disc, 26, 26, FilterType::Lanczos3)
}
fn sky_bodies(c: &mut Canvas<'_>, astro: &Value, night: bool, visibility: f64) {
    if visibility < 0.02 {
        return;
    }
    if astro.as_object().is_none_or(|a| a.is_empty()) {
        if night {
            c.ellipse(174., 34., 196., 56., rgb("#E0E4D5"));
            c.ellipse(181., 30., 200., 49., rgb("#172036"));
        } else {
            c.ellipse(172., 33., 198., 59., rgb("#E9E7BC"));
        }
        return;
    }
    if let Some((x, y)) = sky_position(&astro["sun"]) {
        let mut disc = RgbaImage::new(26, 26);
        imageproc::drawing::draw_filled_ellipse_mut(
            &mut disc,
            (13, 13),
            12,
            12,
            image::Rgba([233, 223, 172, (255. * visibility).round() as u8]),
        );
        c.rgba(&disc, x as i32 - 13, y as i32 - 13);
    }
    let m = &astro["moon"];
    let fraction = num(&m["illuminated_fraction"]);
    if fraction > 0.005 {
        if let Some((x, y)) = sky_position(m) {
            let mut disc = moon(
                (fraction * 1000.).round() / 1000.,
                (num(&m["bright_limb_tilt_deg"]) / 3.).round() * 3.,
                night,
            );
            for p in disc.pixels_mut() {
                p[3] = (p[3] as f64 * visibility).round() as u8;
            }
            c.rgba(&disc, x as i32 - 13, y as i32 - 13);
        }
    }
}
fn precipitation(c: &mut Canvas<'_>, kind: &str, seconds: f64, wind: f64) {
    match kind {
        "rain" | "storm" => {
            for i in 0..if kind == "storm" { 7 } else { 5 } {
                let y = 47.
                    + (seconds * (20. + (i % 3) as f64 * 10.) + i as f64 * 23.).rem_euclid(119.);
                let x = 30. + i as f64 * 29. + wind * (seconds / 12. + i as f64).sin();
                c.line(&[(x, y), (x - wind, y - 5.)], rgb("#A7BBD2"), 1.);
            }
            if kind == "storm" && seconds.rem_euclid(45.) < 0.35 {
                c.line(
                    &[(158., 89.), (150., 104.), (160., 103.), (150., 121.)],
                    rgb("#D8D1A4"),
                    2.,
                );
            }
        }
        "snow" => {
            for i in 0..7 {
                let x = 25. + i as f64 * 30. + (seconds / 5. + i as f64).sin() * 4.;
                let y =
                    44. + (seconds * (6. + (i % 3) as f64 * 2.) + i as f64 * 19.).rem_euclid(120.);
                c.line(&[(x - 1., y), (x + 1., y)], rgb("#CCD9DF"), 1.);
                c.line(&[(x, y - 1.), (x, y + 1.)], rgb("#CCD9DF"), 1.);
            }
        }
        "fog" => {
            for i in 0..3 {
                let x = 10. + (seconds / 60. * TAU + i as f64).sin() * 10.;
                let y = 96. + i as f64 * 22.;
                c.rect(x, y, x + 204., y + 3., rgb("#657381"));
            }
        }
        _ => {}
    }
}
fn sky<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let weather = &v["weather"];
    let astro = &weather["astronomy"];
    let altitude = astro["sun"]["geometric_altitude_deg"].as_f64();
    let hour = when(v).hour();
    let night = altitude.map(|n| n < -6.).unwrap_or(hour < 6 || hour >= 20);
    let dusk = altitude
        .map(|n| (-6.0..6.0).contains(&n))
        .unwrap_or((6..8).contains(&hour) || (17..20).contains(&hour));
    let seconds = seconds(v, phase);
    let current = if weather["enabled"].as_bool() == Some(true)
        && weather["usable"].as_bool() == Some(true)
    {
        &weather["current"]
    } else {
        &Value::Null
    };
    let has_current = current.as_object().is_some_and(|c| !c.is_empty());
    let code = number(&current["weather_code"], -1.) as i64;
    let kind = weather_kind(code);
    let default_cover = match code {
        0 => 0.,
        1 => 20.,
        2 => 55.,
        3 => 95.,
        _ => {
            if has_current {
                85.
            } else {
                30.
            }
        }
    };
    let cover = number(&current["cloud_cover"], default_cover).clamp(0., 100.);
    let (mut top, mut bottom) = if night {
        (rgb("#111929"), rgb("#26344B"))
    } else if dusk {
        (rgb("#554569"), rgb("#B68E70"))
    } else {
        (rgb("#41638A"), rgb("#91B5BE"))
    };
    if has_current {
        let bucket = (cover / 10.).round();
        let shade = if night {
            rgb("#252D39")
        } else {
            rgb("#717B81")
        };
        top = mix(shade, bucket / 10. * 0.65, top);
        bottom = mix(shade, bucket / 10. * 0.8, bottom);
    }
    let mut c = Canvas::new(240, a);
    for y in (8..183).step_by(5) {
        let color = mix(bottom, (y - 8) as f64 / 175., top);
        for x in (8..232).step_by(5) {
            c.ellipse(x as f64, y as f64, x as f64 + 2., y as f64 + 2., color);
        }
    }
    let clear = if has_current {
        (1. - cover / 105.).max(0.05)
    } else {
        1.
    };
    let stars = altitude
        .map(|n| ((-n - 5.) / 9.).clamp(0., 1.))
        .unwrap_or(1.);
    if night && clear * stars > 0.08 {
        for (i, (x, y)) in STARS.iter().enumerate() {
            if weather["enabled"].as_bool() == Some(true) && *y < 35 {
                continue;
            }
            let shimmer =
                (0.5 + 0.5 * (seconds * TAU / (6 + i % 7) as f64 + i as f64 * 2.3).sin()).powi(3);
            let level = if i % 3 == 0 {
                0.5 + 0.5 * shimmer
            } else {
                0.33 + 0.18 * shimmer
            };
            let color = mix(rgb("#E1E6F6"), level * clear * stars, rgb("#172036"));
            c.pixel(*x, *y, color);
            if i % 3 == 0 {
                c.circle(*x as f64, *y as f64, 1., color);
                if shimmer > 0.75 {
                    let glow = mix(color, 0.3, rgb("#172036"));
                    for (px, py) in [(*x - 2, *y), (*x + 2, *y), (*x, *y - 2), (*x, *y + 2)] {
                        c.pixel(px, py, glow);
                    }
                }
            }
        }
        let flight = (seconds - 43.).rem_euclid(120.);
        if flight < 1.8 && clear > 0.5 {
            let progress = flight / 1.8;
            let strength = (progress * PI).sin();
            let hx = 190. - progress * 94.;
            let hy = 29. + progress * 58.;
            for tail in (0..14).rev() {
                let x = hx + tail as f64 * 1.5;
                let y = hy - tail as f64 * 0.92;
                c.pixel(
                    x.round() as i32,
                    y.round() as i32,
                    mix(
                        rgb("#D6E2FF"),
                        strength * (1. - tail as f64 / 15.),
                        rgb("#172036"),
                    ),
                );
            }
        }
    }
    sky_bodies(
        &mut c,
        astro,
        night,
        if has_current {
            (1. - (cover / 100.).powi(2)).max(0.)
        } else {
            1.
        },
    );
    let mut clouds = if night { 0 } else { 3 };
    if has_current {
        clouds = if cover < 12. {
            0
        } else if cover < 35. {
            1
        } else if cover < 65. {
            2
        } else if cover < 90. {
            4
        } else {
            5
        };
        if matches!(kind, "rain" | "snow" | "storm" | "fog") {
            clouds = clouds.max(3);
        }
    }
    let wind = number(&current["wind_speed_kmh"], 8.).clamp(0., 80.);
    let wx = number(&current["wind_direction_deg"], 90.)
        .to_radians()
        .sin();
    let velocity = (0.25 + wind / 50.) * if wx >= 0. { 1. } else { -1. } * wx.abs().max(0.35);
    for (i, (width, y, speed, offset)) in [
        (75, 76, 1.1, 33.),
        (54, 111, 0.65, 171.),
        (88, 139, 0.86, 95.),
        (82, 48, 0.7, 136.),
        (100, 91, 0.9, 221.),
    ]
    .iter()
    .take(clouds)
    .enumerate()
    {
        let x =
            (seconds * velocity * speed + offset).rem_euclid(240. + *width as f64) - *width as f64;
        let sprite = cloud(*width, dusk, i, night);
        c.rgba(&sprite, x.round() as i32, *y);
    }
    precipitation(&mut c, kind, seconds, wx * (wind / 10.).min(4.));
    landscape(&mut c);
    sky_clock_weather(&mut c, v);
    c
}

fn sky_clock_weather(c: &mut Canvas<'_>, v: &Value) {
    let weather = &v["weather"];
    let current = if weather["enabled"] == true && weather["usable"] == true {
        &weather["current"]
    } else {
        &Value::Null
    };
    let has_current = current.as_object().is_some_and(|c| !c.is_empty());
    if weather["enabled"].as_bool() == Some(true) {
        let mut label = string(&weather["city"]["name"]).to_string();
        if has_current {
            label.push_str(" · ");
            label.push_str(if weather["stale"].as_bool() == Some(true) {
                "上次"
            } else {
                string(&current["condition"])
            });
        }
        c.elide(&label, 12., 12., 14, WHITE, false, 146.);
        c.right(
            &current["temperature_c"]
                .as_f64()
                .map(|t| format!("{t:.0}°"))
                .unwrap_or("—".into()),
            10.,
            20,
            WHITE,
            false,
            12.,
        );
    }
    c.text(
        &when(v).format("%H:%M").to_string(),
        12.,
        184.,
        42,
        WHITE,
        true,
    );
    c.right(
        &when(v).format("%m.%d").to_string(),
        212.,
        16,
        MUTED,
        false,
        12.,
    );
}

pub(super) fn pet<'a>(a: &'a Assets, v: &Value, frame: &RgbaImage) -> Canvas<'a> {
    let mut c = Canvas::new(240, a);
    let (w, h) = frame.dimensions();
    let scale = (228. / w as f64).min(228. / h as f64);
    let scaled;
    let sprite = if w == 228 && h == 228 {
        frame
    } else {
        scaled = resize(
            frame,
            (w as f64 * scale).round() as u32,
            (h as f64 * scale).round() as u32,
            FilterType::Nearest,
        );
        &scaled
    };
    c.rgba(
        sprite,
        (240 - sprite.width()) as i32 / 2,
        (240 - sprite.height()) as i32 / 2,
    );
    // The character owns the canvas. Keep information in its natural empty
    // corners instead of reserving a header/footer that shrinks the artwork.
    c.text(
        &when(v).format("%H:%M").to_string(),
        8.,
        9.,
        26,
        WHITE,
        true,
    );
    let weather = &v["weather"];
    if weather["enabled"] == true && weather["usable"] == true {
        let current = &weather["current"];
        let temperature = current["temperature_c"]
            .as_f64()
            .map(|t| format!("{t:.0}°"))
            .unwrap_or_else(|| "—".into());
        let condition = if weather["stale"] == true {
            "上次"
        } else {
            string(&current["condition"])
        };
        c.elide(
            &format!("{temperature} {condition}"),
            8.,
            44.,
            12,
            MUTED,
            false,
            94.,
        );
    }
    c.right(
        &when(v).format("%m.%d").to_string(),
        220.,
        12,
        MUTED,
        false,
        8.,
    );
    c
}

fn lava<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let phase = idle_phase(v, phase, 24.);
    let cpu = v["metrics"]["cpu"]
        .as_f64()
        .filter(|v| v.is_finite())
        .map(|n| n.clamp(0., 100.));
    let mut c = base(
        a,
        v,
        Some(
            cpu.map(|n| format!("CPU {n:.0}%"))
                .unwrap_or("CPU —".into()),
        ),
    );
    let warm = mix(rgb("#F16C3B"), cpu.unwrap_or(0.) / 100., rgb("#D6B359"));
    let blobs: Vec<_> = (0..4)
        .map(|i| {
            let angle = phase * TAU * if i == 2 { 2. } else { 1. } + i as f64 * 1.7;
            (
                50. + i as f64 * 47. + angle.sin() * 15.,
                135. + (angle + i as f64).cos() * 57.,
                23. + (i % 2) as f64 * 10.,
            )
        })
        .collect();
    for y in (48..228).step_by(5) {
        for x in (12..230).step_by(5) {
            let field = blobs
                .iter()
                .map(|(bx, by, r)| {
                    r * r / (25. + (x as f64 - bx).powi(2) + (y as f64 - by).powi(2))
                })
                .sum::<f64>();
            let color = if field > 0.68 {
                mix(warm, 0.42 + 0.48 * (1. - (y - 48) as f64 / 180.), BG)
            } else {
                GRID
            };
            c.ellipse(x as f64, y as f64, x as f64 + 2., y as f64 + 2., color);
        }
    }
    c
}
fn matrix<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let phase = idle_phase(v, phase, 18.);
    let mut c = base(a, v, Some(date(v)));
    c.grid((12, 46, 228, 228), 6);
    for column in 0..18 {
        let x = 14 + column * 12;
        let head =
            (phase * 31. * if column % 5 == 0 { 2. } else { 1. } + column as f64 * 13.) as i32 % 31;
        let length = 3 + column % 5;
        for trail in 0..length {
            let y = 47 + (head - trail).rem_euclid(31) * 6;
            let color = if trail == 0 {
                rgb("#E7F4CB")
            } else {
                mix(GREEN, 0.8 * (1. - trail as f64 / length as f64), BG)
            };
            c.rect(x as f64, y as f64, x as f64 + 2., y as f64 + 2., color);
            if (column + trail) % 3 == 0 {
                c.pixel(x + 4, y + 1, color);
            }
        }
    }
    c
}
fn garden<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let phase = idle_phase(v, phase, 24.);
    let total = count(&v["stats"]["completed_today"]);
    let mut c = base(a, v, Some(date(v)));
    c.elide(&total.to_string(), 12., 43., 48, WHITE, true, 135.);
    c.text("朵", 164., 68., 17, MUTED, false);
    for x in (12..229).step_by(5) {
        c.ellipse(x as f64, 221., x as f64 + 2., 223., rgb("#596345"));
    }
    let records = per_source(v);
    let colors: Vec<_> = if records.is_empty() {
        vec![GREEN, PURPLE, ORANGE, rgb("#E2EBC8")]
    } else {
        records.iter().map(|r| identity(&r.0).1).collect()
    };
    let visible = total.min(24);
    for index in 0..visible {
        let x = 23. + (index % 12) as f64 * 17.;
        let top = 136. + (index * 29 % 58) as f64 - (index / 12) as f64 * 21.;
        let sway = (phase * TAU * if index % 3 == 0 { 3. } else { 2. } + index as f64).sin() * 1.6;
        c.line(&[(x, 219.), (x + sway, top)], rgb("#687B4E"), 1.);
        let color = colors[index % colors.len()];
        for petal in 0..5 {
            let angle = petal as f64 * TAU / 5.;
            c.circle(
                x + sway + 4. * angle.sin(),
                top + 4. * angle.cos(),
                3.,
                color,
            );
        }
        c.circle(x + sway, top, 2., rgb("#EBE7BD"));
    }
    if total > visible {
        c.right(
            &format!("+{}", total - visible),
            106.,
            12,
            MUTED,
            false,
            12.,
        );
    }
    c
}
fn aquarium<'a>(a: &'a Assets, v: &Value, phase: f64) -> Canvas<'a> {
    let phase = idle_phase(v, phase, 24.);
    let total = count(&v["stats"]["completed_today"]);
    let mut c = base(a, v, Some(format!("{total} 条鱼")));
    c.line(&[(12., 44.), (228., 44.)], rgb("#333F3A"), 1.);
    for x in (12..229).step_by(5) {
        c.rect(x as f64, 225., x as f64 + 2., 227., rgb("#5A614E"));
    }
    for i in 0..5 {
        let x = 22. + i as f64 * 45.;
        for j in 0..7 + i % 4 {
            let px = x + (j as f64 * 0.8 + phase * TAU * 4.).sin() * 2.;
            let y = 219. - j as f64 * 5.;
            c.ellipse(px, y, px + 2., y + 2., rgb("#526F42"));
        }
    }
    let colors = [
        rgb("#F3A44B"),
        rgb("#E6EBCF"),
        rgb("#A3ADEA"),
        rgb("#9BC9BF"),
    ];
    for index in 0..total.min(16) {
        let x = (index as f64 * 61. + phase * 264.).rem_euclid(264.) - 12.;
        let y = 68. + (index * 31 % 112) as f64 + (phase * TAU * 2. + index as f64).sin() * 2.;
        let color = colors[index % 4];
        c.ellipse(x - 7., y - 4., x + 7., y + 4., color);
        c.polygon(&[(x - 6., y), (x - 11., y - 4.), (x - 11., y + 4.)], color);
        c.pixel((x + 4.) as i32, (y - 1.) as i32, BG);
    }
    for i in 0..3 {
        let y = 205. - (phase * 292. + i as f64 * 47.).rem_euclid(146.);
        c.ring(209. + i as f64 * 4., y + 2., 2., rgb("#647572"));
    }
    if total > 16 {
        c.text(&format!("+{}", total - 16), 12., 49., 11, MUTED, false);
    }
    c
}
fn card<'a>(a: &'a Assets, v: &Value) -> Canvas<'a> {
    let mut c = base(a, v, None);
    match mode(v) {
        "away" | "recap" => {
            c.right(
                &duration(num(&v["summary"]["away_seconds"])),
                12.,
                14,
                MUTED,
                false,
                12.,
            );
            c.text("while", 12., 52., 58, WHITE, true);
            c.text("away.", 12., 111., 58, PURPLE, true);
            c.text(
                &format!("{} 待你处理", count(&v["summary"]["needs_you"])),
                12.,
                192.,
                17,
                ORANGE,
                false,
            );
            c.text(
                &format!("{} 已完成", count(&v["summary"]["done"])),
                12.,
                216.,
                14,
                GREEN,
                false,
            );
        }
        "offline" => {
            c.text("link", 12., 51., 64, WHITE, true);
            c.text("lost.", 12., 116., 64, ORANGE, true);
        }
        _ => {
            c.text("all", 12., 51., 64, WHITE, true);
            c.text("quiet.", 12., 116., 64, GREEN, true);
        }
    }
    c
}
