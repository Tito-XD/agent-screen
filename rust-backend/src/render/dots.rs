//! Dots Engine scenes and 5×7 numerals adapted for native frame buffers.
//! These adapted parts use MIT + Commons Clause, not the project's plain MIT.
//! See visuals/dot-matrix.json and licenses/LICENSE-DotsEngine.txt.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Definition {
    font: DotFont,
    animation: Animation,
    agent_status: AgentStatus,
    thinking: Thinking,
    metaballs: Metaballs,
    waiting: Waiting,
    results: Results,
}
#[derive(Deserialize)]
struct Animation {
    dot_fill: f64,
    base_light: f64,
    period_seconds: f64,
    frames: usize,
    static_phase: f64,
}
#[derive(Deserialize)]
struct AgentStatus {
    grid: usize,
    states: HashMap<String, String>,
}
#[derive(Deserialize)]
struct Thinking {
    grid: usize,
    pattern: String,
}
#[derive(Deserialize)]
struct Metaballs {
    blend: f64,
    glow: f64,
    bold: f64,
    balls: Vec<Ball>,
}
#[derive(Deserialize)]
struct Ball {
    radius: f64,
    x_amplitude: f64,
    x_frequency: f64,
    x_cos: bool,
    y_amplitude: f64,
    y_frequency: f64,
    y_cos: bool,
}
#[derive(Deserialize)]
struct Waiting {
    min_radius: f64,
    radius_range: f64,
    min_light: f64,
    light_range: f64,
    glow: f64,
    bold: f64,
}
#[derive(Deserialize)]
struct Results {
    width: f64,
    glow: f64,
    bold: f64,
    check_light: f64,
    check: Vec<[f64; 2]>,
    cross: Vec<[[f64; 2]; 2]>,
}
#[derive(Deserialize)]
struct DotFont {
    width: usize,
    height: usize,
    glyphs: HashMap<char, Vec<String>>,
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
    let x = x * c.scale;
    let y = y * c.scale;
    let radius = radius * c.scale;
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

/// Resolve only observed application states. The homepage's timed demo
/// sequence is deliberately not an input to the production renderer.
pub(super) fn scene(pattern: &str, state: &str) -> &'static str {
    let name = if pattern == "thinking" {
        if state != "working" {
            return "inactive";
        }
        definition().thinking.pattern.as_str()
    } else {
        definition()
            .agent_status
            .states
            .get(state)
            .map(String::as_str)
            .unwrap_or("inactive")
    };
    match name {
        "metaballs" => "metaballs",
        "breathe" => "breathe",
        "check" => "check",
        "cross" => "cross",
        _ => "inactive",
    }
}
fn grid(pattern: &str) -> usize {
    if pattern == "thinking" {
        definition().thinking.grid
    } else {
        definition().agent_status.grid
    }
}
fn paint(sdf: f64, unit: f64, glow: f64, bold: f64, level: f64) -> f64 {
    let distance = sdf / unit - bold;
    let fill = (0.5 - distance).clamp(0., 1.);
    let halo = if glow > 0. && distance > 0. {
        (-distance / glow).exp() * 0.45
    } else {
        0.
    };
    fill.max(halo) * level
}
fn smooth_min(a: f64, b: f64, soft: f64) -> f64 {
    let h = (0.5 + 0.5 * (b - a) / soft.max(1e-6)).clamp(0., 1.);
    b + (a - b) * h - soft * h * (1. - h)
}
fn segment_distance(u: f64, v: f64, a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let t = (((u - a[0]) * dx + (v - a[1]) * dy) / (dx * dx + dy * dy).max(1e-12)).clamp(0., 1.);
    (u - a[0] - dx * t).hypot(v - a[1] - dy * t)
}
fn light(scene: &str, unit: f64, u: f64, v: f64, phase: f64) -> f64 {
    let phase = if phase.is_finite() {
        phase.rem_euclid(1.)
    } else {
        0.
    };
    let angle = phase * TAU;
    match scene {
        "metaballs" => {
            let spec = &definition().metaballs;
            let mut sdf = f64::INFINITY;
            for ball in &spec.balls {
                let x = angle * ball.x_frequency;
                let y = angle * ball.y_frequency;
                let x = ball.x_amplitude * if ball.x_cos { x.cos() } else { x.sin() };
                let y = ball.y_amplitude * if ball.y_cos { y.cos() } else { y.sin() };
                let distance = (u - x).hypot(v - y) - ball.radius;
                sdf = if sdf.is_finite() {
                    smooth_min(sdf, distance, spec.blend)
                } else {
                    distance
                };
            }
            paint(sdf, unit, spec.glow, spec.bold, 1.)
        }
        "breathe" => {
            let spec = &definition().waiting;
            let pulse = (1. - angle.cos()) / 2.;
            let radius = spec.min_radius + spec.radius_range * pulse;
            paint(
                u.hypot(v) - radius,
                unit,
                spec.glow,
                spec.bold,
                spec.min_light + spec.light_range * pulse,
            )
        }
        "check" | "cross" => {
            // Real completion/error holds the completed one-shot mark; it never
            // loops a fabricated result or replays on each status refresh.
            let spec = &definition().results;
            let distance = if scene == "check" {
                spec.check
                    .windows(2)
                    .map(|line| segment_distance(u, v, line[0], line[1]))
                    .fold(f64::INFINITY, f64::min)
            } else {
                spec.cross
                    .iter()
                    .map(|line| segment_distance(u, v, line[0], line[1]))
                    .fold(f64::INFINITY, f64::min)
            };
            paint(
                distance - spec.width / 2.,
                unit,
                spec.glow,
                spec.bold,
                if scene == "check" {
                    spec.check_light
                } else {
                    1.
                },
            )
        }
        _ => 0.,
    }
}

pub(super) fn representative_phase(_pattern: &str) -> f64 {
    definition().animation.static_phase
}
pub(super) fn frame_count() -> usize {
    definition().animation.frames
}
pub(super) fn period_seconds() -> f64 {
    definition().animation.period_seconds
}
pub(super) fn animated(scene: &str) -> bool {
    matches!(scene, "metaballs" | "breathe")
}

pub(super) fn pattern(
    a: &Assets,
    foreground: Color,
    pattern: &str,
    scene: &str,
    phase: f64,
) -> RgbImage {
    pattern_native(a, foreground, pattern, scene, phase, 64)
}

pub(super) fn pattern_native(
    a: &Assets,
    foreground: Color,
    pattern: &str,
    scene: &str,
    phase: f64,
    pixel_size: u32,
) -> RgbImage {
    let spec = &definition().animation;
    let count = grid(pattern);
    let unit = 2. / (count - 1) as f64;
    let pitch = 64. / count as f64;
    let mut c = Canvas::scaled(64, pixel_size, a);
    for row in 0..count {
        for column in 0..count {
            let u = column as f64 * unit - 1.;
            let v = row as f64 * unit - 1.;
            if u.hypot(v) > 1. + unit * 0.5 {
                continue;
            }
            let level = light(scene, unit, u, v, phase).clamp(0., 1.);
            let color = mix(
                foreground,
                spec.base_light + level * (1. - spec.base_light),
                BG,
            );
            dot(
                &mut c,
                (column as f64 + 0.5) * pitch,
                (row as f64 + 0.5) * pitch,
                spec.dot_fill * pitch / 2.,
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
    fn examples_share_the_requested_dense_lattice() {
        for (pattern, expected_grid, expected_count) in
            [("agent_status", 13, 137), ("thinking", 13, 137)]
        {
            let count = grid(pattern);
            assert_eq!(count, expected_grid);
            let unit = 2. / (count - 1) as f64;
            let cells = (0..count)
                .flat_map(|y| (0..count).map(move |x| (x, y)))
                .filter(|(x, y)| {
                    (*x as f64 * unit - 1.).hypot(*y as f64 * unit - 1.) <= 1. + unit / 2.
                })
                .count();
            assert_eq!(cells, expected_count);
        }
        assert_eq!(period_seconds(), 3.2);
        assert_eq!(frame_count(), 40);
    }
    #[test]
    fn only_observed_states_select_results_and_they_hold_the_final_mark() {
        assert_eq!(scene("agent_status", "working"), "metaballs");
        for state in ["approval", "question", "waiting"] {
            assert_eq!(scene("agent_status", state), "breathe");
        }
        assert_eq!(scene("agent_status", "done"), "check");
        assert_eq!(scene("agent_status", "error"), "cross");
        for state in ["done", "error", "approval", "idle", "offline"] {
            assert_eq!(scene("thinking", state), "inactive");
        }
        for result in ["check", "cross", "inactive"] {
            for phase in [0., 0.25, 0.5, 0.9, 10.] {
                assert_eq!(
                    light(result, 0.5, 0.25, -0.5, phase),
                    light(result, 0.5, 0.25, -0.5, 0.)
                );
            }
        }
    }
    #[test]
    fn looping_fields_are_bounded_seamless_and_change_without_fake_outcomes() {
        for pattern in crate::common::DOT_PATTERNS {
            let unit = 2. / (grid(pattern) - 1) as f64;
            let state = scene(pattern, "working");
            let mut changed = false;
            for y in 0..grid(pattern) {
                for x in 0..grid(pattern) {
                    let u = x as f64 * unit - 1.;
                    let v = y as f64 * unit - 1.;
                    for phase in [0., 0.1, 0.25, 0.7] {
                        let current = light(state, unit, u, v, phase);
                        assert!((0. ..=1.).contains(&current));
                        assert!((current - light(state, unit, u, v, phase + 1.)).abs() < 1e-9);
                        changed |= (current - light(state, unit, u, v, 0.)).abs() > 0.1;
                    }
                }
            }
            assert!(changed, "{pattern} must visibly move");
            assert_eq!(state, "metaballs");
        }
    }
}
