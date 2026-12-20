use super::*;
use chrono::Timelike;

pub(super) fn scene<'a>(a: &'a Assets, v: &Value, name: &str, phase: f64) -> Canvas<'a> {
    scene_native(a, v, name, phase, 240)
}
pub(super) fn scene_native<'a>(
    a: &'a Assets,
    v: &Value,
    name: &str,
    phase: f64,
    pixel_size: u32,
) -> Canvas<'a> {
    match name {
        "clock" => clock(a, v, pixel_size),
        "system" => system_native(a, v, phase, false, pixel_size),
        "sky" => sky(a, v, phase, pixel_size),
        _ => card(a, v, pixel_size),
    }
}
fn base<'a>(a: &'a Assets, v: &Value, right: Option<String>, pixel_size: u32) -> Canvas<'a> {
    let mut c = Canvas::scaled(240, pixel_size, a);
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
fn seconds(v: &Value, phase: f64) -> f64 {
    num(&v["now"]) + phase * number(&v["_animation_seconds"], 60.)
}
fn clock<'a>(a: &'a Assets, v: &Value, pixel_size: u32) -> Canvas<'a> {
    let mut c = Canvas::scaled(240, pixel_size, a);
    let n = when(v);
    dots::text(
        &mut c,
        &n.format("%H").to_string(),
        12.,
        27.,
        10.,
        3.4,
        WHITE,
    );
    dots::text(
        &mut c,
        &n.format("%M").to_string(),
        12.,
        105.,
        10.,
        3.4,
        WHITE,
    );
    dots::seconds(&mut c, num(&v["now"]), (188., 126.), 27.);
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
    system_native(a, v, phase, small, 240)
}
fn system_native<'a>(
    a: &'a Assets,
    v: &Value,
    phase: f64,
    small: bool,
    pixel_size: u32,
) -> Canvas<'a> {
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
        base(a, v, None, pixel_size)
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
fn cloud(width: u32, dusk: bool, layer: usize, night: bool, scale: f64) -> Arc<RgbaImage> {
    type Key = (u32, bool, usize, bool, u32);
    static CACHE: OnceLock<Mutex<HashMap<Key, Arc<RgbaImage>>>> = OnceLock::new();
    let pixels = (width as f64 * scale).round().max(1.) as u32;
    let key = (width, dusk, layer, night, pixels);
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap();
    if let Some(sprite) = cache.get(&key) {
        return sprite.clone();
    }
    // Preserve the original 3× supersampling at scale one. Native output
    // rasterizes each ellipse directly at its requested physical resolution.
    let raster_scale = if scale == 1. { 3. } else { scale.max(1.) * 2. };
    let mut sprite = RgbaImage::new(
        (width as f64 * raster_scale).round() as u32,
        (24. * raster_scale).round() as u32,
    );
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
        let cx = ((x1 + x2) / 2. * raster_scale).round() as i32;
        let cy = ((y1 + y2) / 2. * raster_scale).round() as i32;
        let rx = ((x2 - x1) / 2. * raster_scale).round() as i32;
        let ry = ((y2 - y1) / 2. * raster_scale).round() as i32;
        imageproc::drawing::draw_filled_ellipse_mut(
            &mut sprite,
            (cx, cy),
            rx,
            ry,
            image::Rgba(color),
        );
    }
    let sprite = Arc::new(resize(
        &sprite,
        pixels,
        (24. * scale).round().max(1.) as u32,
        FilterType::Lanczos3,
    ));
    if cache.len() >= 96 {
        cache.clear();
    }
    cache.insert(key, sprite.clone());
    sprite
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
fn moon(fraction: f64, tilt: f64, night: bool, scale: f64) -> RgbaImage {
    let diameter = (26. * scale).round().max(1.) as u32;
    let raster = if scale == 1. { 78 } else { diameter * 2 };
    let mut disc = RgbaImage::new(raster, raster);
    let radius = raster as f64 / 2.;
    let z = 2. * fraction.clamp(0., 1.) - 1.;
    let plane = (1. - z * z).max(0.).sqrt();
    let angle = tilt.to_radians();
    let lx = -angle.sin() * plane;
    let ly = angle.cos() * plane;
    for (py, row) in disc.rows_mut().enumerate() {
        let v = 1. - (py as f64 + 0.5) / radius;
        for (px, p) in row.enumerate() {
            let u = (px as f64 + 0.5) / radius - 1.;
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
    resize(&disc, diameter, diameter, FilterType::Lanczos3)
}
fn sky_bodies(
    c: &mut Canvas<'_>,
    astro: &Value,
    night: bool,
    visibility: f64,
    mut star_cutouts: Option<&mut Vec<[i32; 2]>>,
) {
    if visibility < 0.02 {
        return;
    }
    if astro.as_object().is_none_or(|a| a.is_empty()) {
        if night {
            if let Some(mask) = star_cutouts {
                mask.push([185, 45]);
            }
            c.ellipse(174., 34., 196., 56., rgb("#E0E4D5"));
            c.ellipse(181., 30., 200., 49., rgb("#172036"));
        } else {
            c.ellipse(172., 33., 198., 59., rgb("#E9E7BC"));
        }
        return;
    }
    if let Some((x, y)) = sky_position(&astro["sun"]) {
        if let Some(mask) = &mut star_cutouts {
            mask.push([x as i32, y as i32]);
        }
        let diameter = (26. * c.scale).round().max(1.) as u32;
        let mut disc = RgbaImage::new(diameter, diameter);
        imageproc::drawing::draw_filled_ellipse_mut(
            &mut disc,
            (
                (13. * c.scale).round() as i32,
                (13. * c.scale).round() as i32,
            ),
            (12. * c.scale).round() as i32,
            (12. * c.scale).round() as i32,
            image::Rgba([233, 223, 172, (255. * visibility).round() as u8]),
        );
        c.rgba_pixels(
            &disc,
            ((x - 13.) * c.scale).round() as i32,
            ((y - 13.) * c.scale).round() as i32,
        );
    }
    let m = &astro["moon"];
    let fraction = num(&m["illuminated_fraction"]);
    if fraction > 0.005 {
        if let Some((x, y)) = sky_position(m) {
            if let Some(mask) = star_cutouts {
                mask.push([x as i32, y as i32]);
            }
            let mut disc = moon(
                (fraction * 1000.).round() / 1000.,
                (num(&m["bright_limb_tilt_deg"]) / 3.).round() * 3.,
                night,
                c.scale,
            );
            for p in disc.pixels_mut() {
                p[3] = (p[3] as f64 * visibility).round() as u8;
            }
            c.rgba_pixels(
                &disc,
                ((x - 13.) * c.scale).round() as i32,
                ((y - 13.) * c.scale).round() as i32,
            );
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
fn sky<'a>(a: &'a Assets, v: &Value, phase: f64, pixel_size: u32) -> Canvas<'a> {
    sky_layers(a, v, Some(phase), pixel_size).0
}

/// A negotiated Android slot gets a stable base and only the parameters needed
/// for moving weather. No location, timestamps or raw weather fields cross over.
pub(super) fn sky_local<'a>(a: &'a Assets, v: &Value, pixel_size: u32) -> (Canvas<'a>, Value) {
    sky_layers(a, v, None, pixel_size)
}

fn sky_layers<'a>(
    a: &'a Assets,
    v: &Value,
    phase: Option<f64>,
    pixel_size: u32,
) -> (Canvas<'a>, Value) {
    let weather = &v["weather"];
    let astro = &weather["astronomy"];
    let altitude = astro["sun"]["geometric_altitude_deg"].as_f64();
    let hour = when(v).hour();
    let night = altitude.map(|n| n < -6.).unwrap_or(hour < 6 || hour >= 20);
    let dusk = altitude
        .map(|n| (-6.0..6.0).contains(&n))
        .unwrap_or((6..8).contains(&hour) || (17..20).contains(&hour));
    let seconds = phase.map_or(0., |p| seconds(v, p));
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
    let mut c = Canvas::scaled(240, pixel_size, a);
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
    let show_stars = night && clear * stars > 0.08;
    if phase.is_some() && show_stars {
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
    let mut cutouts = Vec::new();
    sky_bodies(
        &mut c,
        astro,
        night,
        if has_current {
            (1. - (cover / 100.).powi(2)).max(0.)
        } else {
            1.
        },
        (phase.is_none() && show_stars).then_some(&mut cutouts),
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
    let rain_dx = wx * (wind / 10.).min(4.);
    let spec = if phase.is_none() {
        json!({
            "kind":kind,
            "palette":if night { "night" } else if dusk { "dusk" } else { "day" },
            "clouds":clouds, "velocity":velocity, "rain_dx":rain_dx,
            "stars":if show_stars { clear * stars } else { 0. },
            "meteor":show_stars && clear > 0.5,
            "header":weather["enabled"] == true,
            "cutouts":cutouts,
        })
    } else {
        sky_clouds(&mut c, seconds, velocity, clouds, dusk, night);
        precipitation(&mut c, kind, seconds, rain_dx);
        Value::Null
    };
    landscape(&mut c);
    sky_clock_weather(&mut c, v);
    (c, spec)
}

fn sky_clouds(
    c: &mut Canvas<'_>,
    seconds: f64,
    velocity: f64,
    clouds: usize,
    dusk: bool,
    night: bool,
) {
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
        let sprite = cloud(*width, dusk, i, night, c.scale);
        let px = if c.scale == 1. {
            x.round()
        } else {
            x * c.scale
        };
        c.rgba_pixels(
            &sprite,
            px.round() as i32,
            (*y as f64 * c.scale).round() as i32,
        );
    }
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

#[cfg(test)]
mod sky_tests {
    use super::*;

    fn fixture() -> Value {
        json!({"now":1800000000., "timezone":"UTC", "weather":{
            "enabled":true, "usable":true, "city":{"name":"Private City"},
            "current":{"weather_code":0, "cloud_cover":0, "temperature_c":14,
                "wind_speed_kmh":87, "wind_direction_deg":270},
            "astronomy":{"sun":{"geometric_altitude_deg":42},
                "moon":{"altitude_deg":45, "azimuth_deg":90, "above_horizon":true,
                        "illuminated_fraction":0.32}}
        }})
    }

    #[test]
    fn sky_local_keeps_the_base_static_and_describes_even_clear_skies() {
        let a = assets(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()).unwrap();
        let mut v = fixture();
        for size in [180, 240, 360, 720] {
            let (base, spec) = sky_local(&a, &v, size);
            assert_eq!(spec["clouds"], 0);
            assert_eq!(spec["stars"], 0.);
            assert_eq!(spec["meteor"], false);
            assert_eq!(spec["palette"], "day");
            assert_eq!(base.image, sky(&a, &v, 0.1, size).image);
        }
        v["weather"]["astronomy"]["sun"]["geometric_altitude_deg"] = json!(-18.);
        let (night, spec) = sky_local(&a, &v, 360);
        assert_eq!(spec["palette"], "night");
        assert_eq!(spec["cutouts"], json!([[34, 112]]));
        assert_eq!(spec["stars"], 1.);
        assert_eq!(spec["meteor"], true);
        assert_ne!(night.image, sky(&a, &v, 0., 360).image);
        v["now"] = json!(1800000043.);
        let (later, next) = sky_local(&a, &v, 360);
        assert_eq!(night.image, later.image);
        assert_eq!(spec, next);
    }

    #[test]
    fn sky_local_weather_is_bounded_and_omits_location_and_time() {
        let a = assets(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()).unwrap();
        let mut v = fixture();
        v["weather"]["astronomy"]["sun"]["geometric_altitude_deg"] = json!(3.);
        v["weather"]["current"]["cloud_cover"] = json!(100);
        for (code, kind) in [
            (3, "cloud"),
            (45, "fog"),
            (63, "rain"),
            (71, "snow"),
            (99, "storm"),
        ] {
            v["weather"]["current"]["weather_code"] = json!(code);
            let (base, spec) = sky_local(&a, &v, 240);
            assert_eq!(spec["kind"], kind);
            assert_eq!(spec["clouds"], 5);
            assert_eq!(spec["velocity"], -1.85);
            assert_eq!(spec["rain_dx"], -4.);
            assert_eq!(spec["palette"], "dusk");
            assert_eq!(spec.as_object().unwrap().len(), 9);
            let json = spec.to_string();
            assert!(json.len() < 280 && !json.contains("Private") && !json.contains("1800000"));
            assert_ne!(base.image, sky(&a, &v, 0.2, 240).image);
            let mut later = v.clone();
            later["now"] = json!(1800000024.);
            assert_eq!(base.image, sky_local(&a, &later, 240).0.image);
        }
    }
}

pub(super) fn pet<'a>(a: &'a Assets, v: &Value, frame: &RgbaImage, pixel_size: u32) -> Canvas<'a> {
    let mut c = Canvas::scaled(240, pixel_size, a);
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
    pet_labels(&mut c, v);
    c
}

pub(super) fn pet_foreground<'a>(a: &'a Assets, v: &Value, pixel_size: u32) -> Canvas<'a> {
    let mut c = Canvas::scaled(240, pixel_size, a);
    pet_labels(&mut c, v);
    c
}

fn pet_labels(c: &mut Canvas<'_>, v: &Value) {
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
}

fn card<'a>(a: &'a Assets, v: &Value, pixel_size: u32) -> Canvas<'a> {
    let mut c = base(a, v, None, pixel_size);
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
