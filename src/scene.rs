//! Platform-neutral immediate-mode scene: each frame the UI emits draw commands back to front
//! (in DIPs) plus hit regions; the Direct2D backend replays them.

use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
}

/// Straight (non-premultiplied) RGBA, 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn hex(rgb: u32) -> Self {
        Self::hexa(rgb, 1.0)
    }
    pub const fn hexa(rgb: u32, a: f32) -> Self {
        Self { r: ((rgb >> 16) & 0xff) as f32 / 255.0, g: ((rgb >> 8) & 0xff) as f32 / 255.0, b: (rgb & 0xff) as f32 / 255.0, a }
    }
    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    /// Inter Regular
    Ui,
    /// Inter Medium
    UiMedium,
    /// JetBrains Mono Regular
    Mono,
}

/// Decoded BGRA pixels (premultiplied) shared between the UI and the renderer's bitmap cache.
pub struct Pixels {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Clone)]
pub enum Cmd {
    Fill {
        rect: Rect,
        radius: f32,
        color: Color,
    },
    Stroke {
        rect: Rect,
        radius: f32,
        width: f32,
        color: Color,
    },
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        color: Color,
    },
    /// Open or closed polyline, stroked with round joins. Used for the icon set.
    Path {
        points: Vec<(f32, f32)>,
        closed: bool,
        width: f32,
        color: Color,
    },
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        color: Color,
        stroke: Option<f32>,
    },
    /// Soft radial glow filling `rect`, fading from `color` at the centre to transparent.
    Glow {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        color: Color,
    },
    /// A single line of text. `y` is the baseline. Ellipsized with "…" past `max_width`.
    Text {
        x: f32,
        y: f32,
        text: Rc<str>,
        font: Font,
        size: f32,
        color: Color,
        tracking: f32,
        max_width: Option<f32>,
    },
    Image {
        rect: Rect,
        pixels: Rc<Pixels>,
    },
    PushClip {
        rect: Rect,
        radius: f32,
    },
    PopClip,
}

/// What a point on screen means to the app. The window procedure also uses it for
/// WM_NCHITTEST (caption dragging).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Caption,
    Minimize,
    Maximize,
    Close,
    Back,
    Forward,
    Up,
    Refresh,
    TogglePreview,
    Crumb(usize),
    Place(usize),
    Drive(usize),
    Header(crate::model::Column),
    Row(usize),
    ListBlank,
}

#[derive(Default)]
pub struct Scene {
    pub cmds: Vec<Cmd>,
    pub hits: Vec<(Rect, Hit)>,
}

impl Scene {
    pub fn push(&mut self, cmd: Cmd) {
        self.cmds.push(cmd);
    }
    pub fn fill(&mut self, rect: Rect, radius: f32, color: Color) {
        self.cmds.push(Cmd::Fill { rect, radius, color });
    }
    pub fn stroke(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        self.cmds.push(Cmd::Stroke { rect, radius, width, color });
    }
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: Color) {
        self.cmds.push(Cmd::Line { x0, y0, x1, y1, width, color });
    }
    pub fn path(&mut self, points: Vec<(f32, f32)>, closed: bool, width: f32, color: Color) {
        self.cmds.push(Cmd::Path { points, closed, width, color });
    }
    pub fn hit(&mut self, rect: Rect, hit: Hit) {
        self.hits.push((rect, hit));
    }
    /// Front-most region under the point (later regions are on top).
    pub fn hit_test(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
    }
}

/// Text measurement, provided by the platform text system so layout and drawing agree.
pub trait Measure {
    fn width(&self, text: &str, font: Font, size: f32, tracking: f32) -> f32;
    /// Height of capital letters, for vertically centring a line on a row.
    fn cap_height(&self, font: Font, size: f32) -> f32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_prefers_front() {
        let mut s = Scene::default();
        s.hit(Rect::new(0.0, 0.0, 100.0, 100.0), Hit::Caption);
        s.hit(Rect::new(10.0, 10.0, 10.0, 10.0), Hit::Close);
        assert_eq!(s.hit_test(15.0, 15.0), Some(Hit::Close));
        assert_eq!(s.hit_test(50.0, 50.0), Some(Hit::Caption));
        assert_eq!(s.hit_test(150.0, 50.0), None);
    }
}
