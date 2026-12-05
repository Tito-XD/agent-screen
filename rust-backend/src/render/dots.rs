//! Dots Engine scenes and 5×7 numerals adapted for native frame buffers.
//! These adapted parts use MIT + Commons Clause, not the project's plain MIT.
//! See visuals/dot-matrix.json and licenses/LICENSE-DotsEngine.txt.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Definition {
    font: DotFont,
    animation: Animation,
    breathe: Breathe,
    ripple: Ripple,
    wave: Wave,
    weave: Weave,
    orbit: Orbit,
}
#[derive(Deserialize)]
struct Animation {
    grid: usize,
    extent: f64,
    dot_radius: f64,
    base_light: f64,
    frames: usize,
    static_phase: f64,
}
#[derive(Deserialize)]
struct Breathe {
    min_radius: f64,
    radius_range: f64,
    min_light: f64,
    light_range: f64,
}
#[derive(Deserialize)]
struct Ripple {
    frequency: f64,
    cycles: f64,
    decay: f64,
    gain: f64,
}
#[derive(Deserialize)]
struct Wave {
    amplitude: f64,
    frequency: f64,
    half_width: f64,
}
#[derive(Deserialize)]
struct Weave {
    amplitude: f64,
    frequency: f64,
    half_width: f64,
    depth_base: f64,
    depth_range: f64,
}
#[derive(Deserialize)]
struct DotFont {
    width: usize,
    height: usize,
    glyphs: HashMap<char, Vec<String>>,
}
#[derive(Deserialize)]
struct Orbit {
    grid: usize,
    spots: usize,
    spot_radius: f64,
    orbit_radius: f64,
    trail_length: f64,
    trail_samples: usize,
    trail_decay: f64,
}
fn definition() -> &'static Definition {
    static DATA: OnceLock<Definition> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../../../visuals/dot-matrix.json"))
            .expect("bundled dot-matrix definition must be valid")
    })
}

/// A round pixel-aligned dot with a one-pixel antialias edge, no glow.
fn dot(c: &mut Canvas<'_>, x: f64, y: f64, radius: f64, color: Color) {
    for py in (y - radius - 1.).floor() as i32..=(y + radius + 1.).ceil() as i32 {
        for px in (x - radius - 1.).floor() as i32..=(x + radius + 1.).ceil() as i32 {
            let coverage = (radius + 0.5 - (px as f64 - x).hypot(py as f64 - y)).clamp(0., 1.);
            if coverage > 0. {
                c.blend(px, py, color, coverage);
            }
        }
    }
}

/// x/y are the top-left visible edge. Character cells have one blank column
/// between them, so neither a font rasterizer nor proportional advances move
/// clock digits when the minute changes.
pub(super) fn text(
    c: &mut Canvas<'_>,
    value: &str,
    x: f64,
    y: f64,
    pitch: f64,
    radius: f64,
    color: Color,
) {
    let font = &definition().font;
    for (index, ch) in value.chars().enumerate() {
        let Some(rows) = font.glyphs.get(&ch) else {
            continue;
        };
        for (row, bits) in rows.iter().take(font.height).enumerate() {
            for (column, bit) in bits.bytes().take(font.width).enumerate() {
                if bit == b'1' {
                    dot(
                        c,
                        x + radius + (index * (font.width + 1) + column) as f64 * pitch,
                        y + radius + row as f64 * pitch,
                        radius,
                        color,
                    );
                }
            }
        }
    }
}

pub(super) fn seconds(c: &mut Canvas<'_>, now: f64, center: (f64, f64), radius: f64) {
    for i in 0..60 {
        let angle = i as f64 * TAU / 60. - PI / 2.;
        dot(
            c,
            center.0 + angle.cos() * radius,
            center.1 + angle.sin() * radius,
            if i % 5 == 0 { 1.1 } else { 0.55 },
            mix(GREEN, 0.25, BG),
        );
    }
    let angle = now.floor().rem_euclid(60.) * TAU / 60. - PI / 2.;
    dot(
        c,
        center.0 + angle.cos() * radius,
        center.1 + angle.sin() * radius,
        2.8,
        GREEN,
    );
}

fn orbit_light(u: f64, v: f64, phase: f64) -> f64 {
    let orbit = &definition().orbit;
    let unit = 2. / (orbit.grid - 1) as f64;
    let mut light: f64 = 0.;
    for step in 0..=orbit.trail_samples {
        let t =
            (phase - orbit.trail_length * step as f64 / orbit.trail_samples as f64).rem_euclid(1.);
        let weight = (1. - step as f64 / (orbit.trail_samples + 1) as f64).powf(orbit.trail_decay);
        for spot in 0..orbit.spots {
            let angle = t * TAU + spot as f64 * TAU / orbit.spots as f64;
            let x = angle.sin() * orbit.orbit_radius;
            let y = -angle.cos() * orbit.orbit_radius;
            let sdf = (u - x).hypot(v - y) - orbit.spot_radius;
            // Dots Engine paint defaults: bold .25, no halo. The native
            // display uses the same lattice-normalized signed-distance fill.
            let fill = (0.75 - sdf / unit).clamp(0., 1.);
            light = light.max(fill * weight);
        }
    }
    light
}

fn coverage(distance: f64) -> f64 {
    let unit = 2. / (definition().animation.grid - 1) as f64;
    (0.75 - distance / unit).clamp(0., 1.)
}

fn light(pattern: &str, u: f64, v: f64, phase: f64) -> f64 {
    let phase = phase.rem_euclid(1.);
    let radius = u.hypot(v);
    match pattern {
        "breathe" => {
            let spec = &definition().breathe;
            let pulse = (1. - (TAU * phase).cos()) / 2.;
            coverage(radius - (spec.min_radius + spec.radius_range * pulse))
                * (spec.min_light + spec.light_range * pulse)
        }
        "ripple" => {
            let spec = &definition().ripple;
            ((radius * spec.frequency - TAU * phase * spec.cycles)
                .sin()
                .max(0.)
                .powi(2)
                * (-radius * spec.decay).exp()
                * spec.gain)
                .clamp(0., 1.)
        }
        "wave" => {
            let spec = &definition().wave;
            coverage(
                (v - spec.amplitude * (u * spec.frequency - TAU * phase).sin()).abs()
                    - spec.half_width,
            )
        }
        "weave" => {
            let spec = &definition().weave;
            let q = TAU * phase + v * spec.frequency;
            let x = spec.amplitude * q.sin();
            (coverage((u - x).abs() - spec.half_width)
                * (spec.depth_base + spec.depth_range * q.cos()))
            .max(
                coverage((u + x).abs() - spec.half_width)
                    * (spec.depth_base - spec.depth_range * q.cos()),
            )
        }
        "orbit" => orbit_light(u, v, phase),
        _ => light("breathe", u, v, phase),
    }
}

pub(super) fn representative_phase(_pattern: &str) -> f64 {
    definition().animation.static_phase
}

pub(super) fn frame_count() -> usize {
    definition().animation.frames
}

pub(super) fn pattern(
    a: &Assets,
    foreground: Color,
    pattern: &str,
    phase: f64,
    active: bool,
) -> RgbImage {
    let spec = &definition().animation;
    let unit = 2. / (spec.grid - 1) as f64;
    let mut c = Canvas::new(64, a);
    for row in 0..spec.grid {
        for column in 0..spec.grid {
            let u = column as f64 * unit - 1.;
            let v = row as f64 * unit - 1.;
            if u.hypot(v) > 1. + unit * 0.5 {
                continue;
            }
            let level = if active {
                light(pattern, u, v, phase)
            } else {
                0.
            };
            let color = mix(
                foreground,
                spec.base_light + level * (1. - spec.base_light),
                BG,
            );
            dot(
                &mut c,
                32. + u * spec.extent,
                32. + v * spec.extent,
                spec.dot_radius,
                color,
            );
        }
    }
    c.image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_font_has_fixed_complete_numeric_glyphs() {
        let font = &definition().font;
        assert_eq!((font.width, font.height), (5, 7));
        for ch in "0123456789:-".chars() {
            let glyph = &font.glyphs[&ch];
            assert_eq!(glyph.len(), 7);
            assert!(glyph
                .iter()
                .all(|row| row.len() == 5 && row.bytes().all(|b| b == b'0' || b == b'1')));
        }
    }
    #[test]
    fn orbit_wraps_and_tracks_two_opposite_heads_without_random_motion() {
        assert!((orbit_light(0., -0.62, 0.) - 1.).abs() < 1e-9);
        assert!((orbit_light(0., 0.62, 0.) - 1.).abs() < 1e-9);
        assert!(orbit_light(0., 0., 0.) < 0.1);
        assert!(orbit_light(0.62, 0., 0.25) > orbit_light(0.62, 0., 0.));
        for phase in [0., 0.1, 0.3, 0.7] {
            assert!(
                (orbit_light(0.5, -0.25, phase) - orbit_light(0.5, -0.25, phase + 1.)).abs() < 1e-9
            );
        }
    }
    #[test]
    fn all_patterns_are_bounded_seamless_and_move_on_the_same_fixed_lattice() {
        for pattern in crate::common::DOT_PATTERNS {
            let mut changed = false;
            for row in 0..9 {
                for column in 0..9 {
                    let (u, v) = (column as f64 * 0.25 - 1., row as f64 * 0.25 - 1.);
                    for phase in [0., 0.13, 0.25, 0.39, 0.7] {
                        let value = light(pattern, u, v, phase);
                        assert!((0. ..=1.).contains(&value), "{pattern}: {value}");
                        assert!((value - light(pattern, u, v, phase + 1.)).abs() < 1e-9);
                        assert!((value - light(pattern, u, v, phase - 1.)).abs() < 1e-9);
                        changed |= (value - light(pattern, u, v, 0.)).abs() > 0.2;
                    }
                }
            }
            assert!(changed, "{pattern} must animate");
        }
    }
}
