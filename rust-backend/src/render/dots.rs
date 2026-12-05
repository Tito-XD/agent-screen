//! Dots Engine's Orbit scene and 5×7 numerals adapted for native frame buffers.
//! These adapted parts use MIT + Commons Clause, not the project's plain MIT.
//! See visuals/dot-matrix.json and licenses/LICENSE-DotsEngine.txt.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Definition {
    font: DotFont,
    orbit: Orbit,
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

pub(super) fn orbit(a: &Assets, foreground: Color, phase: f64, active: bool) -> RgbImage {
    let spec = &definition().orbit;
    let unit = 2. / (spec.grid - 1) as f64;
    let mut c = Canvas::new(64, a);
    for row in 0..spec.grid {
        for column in 0..spec.grid {
            let u = column as f64 * unit - 1.;
            let v = row as f64 * unit - 1.;
            if u.hypot(v) > 1. + unit * 0.5 {
                continue;
            }
            let level = if active { orbit_light(u, v, phase) } else { 0. };
            let color = mix(foreground, 0.13 + level * 0.87, BG);
            dot(&mut c, 32. + u * 28., 32. + v * 28., 2.048, color);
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
}
