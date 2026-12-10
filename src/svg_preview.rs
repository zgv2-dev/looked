//! Test-only: replays a [`Scene`] as SVG with the embedded fonts, so layout can be checked
//! (and screenshotted in a browser) on any platform. Run with
//! `cargo test svg_preview -- --ignored` and open `target/preview.svg`.

use std::fmt::Write;

use crate::model::{Entry, LocalTime};
use crate::scene::{Cmd, Color, Font, Measure, Scene};
use crate::ui::icons::Icon;
use crate::ui::{App, Drive, Listing, Mods, Place};

static INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
static INTER_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
static MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

struct Fonts(Vec<ttf_parser::Face<'static>>);

impl Fonts {
    fn new() -> Self {
        Self([INTER_REGULAR, INTER_MEDIUM, MONO_REGULAR].iter().map(|d| ttf_parser::Face::parse(d, 0).unwrap()).collect())
    }
    fn face(&self, f: Font) -> &ttf_parser::Face<'static> {
        &self.0[match f {
            Font::Ui => 0,
            Font::UiMedium => 1,
            Font::Mono => 2,
        }]
    }
    fn advance(&self, c: char, font: Font, size: f32) -> f32 {
        let face = self.face(font);
        let g = face.glyph_index(c).unwrap_or_default();
        face.glyph_hor_advance(g).unwrap_or(0) as f32 * size / face.units_per_em() as f32
    }
    fn fit(&self, text: &str, font: Font, size: f32, tracking: f32, max: Option<f32>) -> String {
        let w = self.width(text, font, size, tracking);
        let Some(max) = max.filter(|m| w > *m) else { return text.to_string() };
        let ell = self.advance('…', font, size) + tracking * size;
        let mut out = String::new();
        let mut acc = 0.0;
        for c in text.chars() {
            let a = self.advance(c, font, size) + tracking * size;
            if acc + a + ell > max {
                break;
            }
            acc += a;
            out.push(c);
        }
        out.trim_end().to_string() + "…"
    }
}

impl Measure for Fonts {
    fn width(&self, text: &str, font: Font, size: f32, tracking: f32) -> f32 {
        text.chars().map(|c| self.advance(c, font, size) + tracking * size).sum()
    }
    fn cap_height(&self, font: Font, size: f32) -> f32 {
        let face = self.face(font);
        face.capital_height().unwrap_or(0) as f32 * size / face.units_per_em() as f32
    }
}

fn rgba(c: Color) -> String {
    format!("rgba({},{},{},{:.3})", (c.r * 255.0) as u8, (c.g * 255.0) as u8, (c.b * 255.0) as u8, c.a)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn to_svg(scene: &Scene, fonts: &Fonts, w: f32, h: f32) -> String {
    let dir = env!("CARGO_MANIFEST_DIR");
    let mut s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><style>
@font-face {{ font-family: InterR; src: url('file://{dir}/assets/fonts/Inter-Regular.ttf'); }}
@font-face {{ font-family: InterM; src: url('file://{dir}/assets/fonts/Inter-Medium.ttf'); }}
@font-face {{ font-family: Mono; src: url('file://{dir}/assets/fonts/JetBrainsMono-Regular.ttf'); }}
</style>"#
    );
    let mut clip_id = 0;
    let mut defs_glow = 0;
    for cmd in &scene.cmds {
        match cmd {
            Cmd::Fill { rect: r, radius, color } => {
                let _ =
                    write!(s, r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{radius}" fill="{}"/>"#, r.x, r.y, r.w, r.h, rgba(*color));
            }
            Cmd::Stroke { rect: r, radius, width, color } => {
                let _ = write!(
                    s,
                    r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{radius}" fill="none" stroke="{}" stroke-width="{width}"/>"#,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    rgba(*color)
                );
            }
            Cmd::Line { x0, y0, x1, y1, width, color } => {
                let _ = write!(s, r#"<line x1="{x0}" y1="{y0}" x2="{x1}" y2="{y1}" stroke="{}" stroke-width="{width}"/>"#, rgba(*color));
            }
            Cmd::Path { points, closed, width, color } => {
                let pts: Vec<String> = points.iter().map(|(x, y)| format!("{x},{y}")).collect();
                let tag = if *closed { "polygon" } else { "polyline" };
                let _ = write!(
                    s,
                    r#"<{tag} points="{}" fill="none" stroke="{}" stroke-width="{width}" stroke-linejoin="round" stroke-linecap="round"/>"#,
                    pts.join(" "),
                    rgba(*color)
                );
            }
            Cmd::Ellipse { cx, cy, rx, ry, color, stroke } => match stroke {
                Some(w) => {
                    let _ = write!(
                        s,
                        r#"<ellipse cx="{cx}" cy="{cy}" rx="{rx}" ry="{ry}" fill="none" stroke="{}" stroke-width="{w}"/>"#,
                        rgba(*color)
                    );
                }
                None => {
                    let _ = write!(s, r#"<ellipse cx="{cx}" cy="{cy}" rx="{rx}" ry="{ry}" fill="{}"/>"#, rgba(*color));
                }
            },
            Cmd::Glow { cx, cy, rx, ry, color } => {
                defs_glow += 1;
                let _ = write!(
                    s,
                    r#"<defs><radialGradient id="g{defs_glow}"><stop offset="0" stop-color="{}"/><stop offset="0.45" stop-color="{}"/><stop offset="1" stop-color="{}"/></radialGradient></defs><ellipse cx="{cx}" cy="{cy}" rx="{rx}" ry="{ry}" fill="url(#g{defs_glow})"/>"#,
                    rgba(*color),
                    rgba(color.with_alpha(color.a * 0.45)),
                    rgba(color.with_alpha(0.0))
                );
            }
            Cmd::Text { x, y, text, font, size, color, tracking, max_width } => {
                let family = match font {
                    Font::Ui => "InterR",
                    Font::UiMedium => "InterM",
                    Font::Mono => "Mono",
                };
                let t = fonts.fit(text, *font, *size, *tracking, *max_width);
                let _ = write!(
                    s,
                    r#"<text x="{x}" y="{y}" font-family="{family}" font-size="{size}" letter-spacing="{}" fill="{}">{}</text>"#,
                    tracking * size,
                    rgba(*color),
                    esc(&t)
                );
            }
            Cmd::Image { rect: r, .. } => {
                let _ = write!(s, r#"<rect x="{}" y="{}" width="{}" height="{}" fill="url(#img)"/>"#, r.x, r.y, r.w, r.h);
            }
            Cmd::PushClip { rect: r, radius } => {
                clip_id += 1;
                let _ = write!(
                    s,
                    r#"<clipPath id="c{clip_id}"><rect x="{}" y="{}" width="{}" height="{}" rx="{radius}"/></clipPath><g clip-path="url(#c{clip_id})">"#,
                    r.x, r.y, r.w, r.h
                );
            }
            Cmd::PopClip => s.push_str("</g>"),
        }
    }
    s.push_str("</svg>");
    s
}

fn entry(name: &str, dir: bool, size: u64, day: u8, hour: u8, hidden: bool) -> Entry {
    let mut e = Entry::new(name.into(), dir);
    e.size = size;
    e.modified = LocalTime { year: 2026, month: 12, day, hour, minute: 21 };
    e.modified_ticks = u64::from(day) * 100 + u64::from(hour);
    e.created = e.modified;
    e.hidden = hidden;
    e
}

#[test]
#[ignore]
fn svg_preview() {
    let fonts = Fonts::new();
    let places = vec![
        Place { name: "Home".into(), path: r"C:\Users\Dev".into(), icon: Icon::Home },
        Place { name: "Desktop".into(), path: r"C:\Users\Dev\Desktop".into(), icon: Icon::Desktop },
        Place { name: "Downloads".into(), path: r"C:\Users\Dev\Downloads".into(), icon: Icon::Download },
        Place { name: "Documents".into(), path: r"C:\Users\Dev\Documents".into(), icon: Icon::Document },
        Place { name: "Фото 2026".into(), path: r"C:\Users\Dev\Pictures".into(), icon: Icon::Pictures },
    ];
    let mut app = App::new(places, LocalTime { year: 2026, month: 12, day: 10, hour: 14, minute: 0 });
    app.drives = vec![
        Drive { root: r"C:\".into(), label: "System (C:)".into(), total: 498_216_206_336, free: 270_582_939_648 },
        Drive { root: r"D:\".into(), label: "Data (D:)".into(), total: 1_979_120_929_996, free: 220_000_000_000 },
    ];
    app.navigate(r"C:\Users\Dev\Projects\looked".into());
    let entries = vec![
        entry(".git", true, 0, 10, 13, true),
        entry("assets", true, 0, 9, 18, false),
        entry("crates", true, 0, 10, 13, false),
        entry("docs", true, 0, 8, 9, false),
        entry("target", true, 0, 10, 13, false),
        entry("Cargo.toml", false, 2_458, 10, 12, false),
        entry("Cargo.lock", false, 63_283, 10, 12, false),
        entry("README.md", false, 9_932, 10, 11, false),
        entry("hero-mica.png", false, 1_929_379, 10, 13, false),
        entry("Звіт_2026.docx", false, 217_088, 5, 10, false),
        entry("fonts-inter.zip", false, 15_309_209, 2, 10, false),
        entry("LICENSE", false, 1_126, 1, 10, false),
        entry("splash-dark.png", false, 659_456, 1, 10, false),
        entry("build.rs", false, 3_072, 1, 10, false),
        entry("a-very-long-file-name-that-should-be-ellipsized-in-the-name-column.txt", false, 18_739, 1, 10, false),
        entry(".gitignore", false, 214, 1, 10, true),
    ];
    let l = Listing {
        generation: 1,
        path: r"C:\Users\Dev\Projects\looked".into(),
        result: Ok(entries),
        sort: crate::model::Sort { column: crate::model::Column::Size, ascending: false },
        elapsed_ms: 9.4,
    };
    app.listing_done(l);
    app.scale = 1.0;
    let (w, h) = (1280.0, 800.0);
    app.size = (w, h);
    let _ = app.build(&fonts);
    // Select hero-mica.png and hover a row, like the mockup.
    let scene = app.build(&fonts);
    let row = scene.hits.iter().find_map(|(_, hit)| match hit {
        crate::scene::Hit::Row(r) if *r == 8 => Some(*hit),
        _ => None,
    });
    app.mouse_down(row, Mods::default());
    app.hover(Some(crate::scene::Hit::Row(4)));
    let scene = app.build(&fonts);
    let svg = to_svg(&scene, &fonts, w, h);
    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/target/preview.svg");
    std::fs::write(out, svg).unwrap();
}
