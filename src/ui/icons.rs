//! Small vector icon set, drawn as stroked polylines on a 16-unit grid.

use crate::model::Kind;
use crate::scene::{Cmd, Color, Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Folder,
    File,
    Image,
    Video,
    Audio,
    Code,
    Document,
    Archive,
    App,
    Home,
    Desktop,
    Download,
    Pictures,
    Music,
    Drive,
    Back,
    Forward,
    Up,
    Refresh,
    Close,
    Maximize,
    Restore,
    Minimize,
    PanelRight,
    Eye,
}

impl Icon {
    pub fn for_kind(kind: Kind) -> Self {
        match kind {
            Kind::Folder => Self::Folder,
            Kind::Image => Self::Image,
            Kind::Video => Self::Video,
            Kind::Audio => Self::Audio,
            Kind::Code => Self::Code,
            Kind::Document => Self::Document,
            Kind::Archive => Self::Archive,
            Kind::Executable => Self::App,
            Kind::Other => Self::File,
        }
    }
}

fn arc(cx: f32, cy: f32, r: f32, from_deg: f32, to_deg: f32, steps: usize) -> Vec<(f32, f32)> {
    (0..=steps)
        .map(|i| {
            let t = (from_deg + (to_deg - from_deg) * i as f32 / steps as f32).to_radians();
            (cx + r * t.cos(), cy + r * t.sin())
        })
        .collect()
}

/// Draws `icon` with its 16×16 box at (`x`, `y`), scaled to `size`.
pub fn draw(scene: &mut Scene, icon: Icon, x: f32, y: f32, size: f32, color: Color) {
    let k = size / 16.0;
    let w = 1.35 * k.max(0.85);
    let p = |pts: &[(f32, f32)]| -> Vec<(f32, f32)> { pts.iter().map(|(px, py)| (x + px * k, y + py * k)).collect() };
    let poly = |scene: &mut Scene, pts: &[(f32, f32)], closed: bool| scene.path(p(pts), closed, w, color);
    let file_outline: &[(f32, f32)] = &[(3.5, 1.5), (9.5, 1.5), (12.5, 4.5), (12.5, 14.5), (3.5, 14.5)];
    let file_fold: &[(f32, f32)] = &[(9.5, 1.5), (9.5, 4.5), (12.5, 4.5)];
    match icon {
        Icon::Folder => poly(scene, &[(1.5, 3.5), (6.0, 3.5), (7.5, 5.0), (14.5, 5.0), (14.5, 13.0), (1.5, 13.0)], true),
        Icon::File => {
            poly(scene, file_outline, true);
            poly(scene, file_fold, false);
        }
        Icon::Document => {
            poly(scene, file_outline, true);
            poly(scene, file_fold, false);
            poly(scene, &[(5.5, 8.0), (10.5, 8.0)], false);
            poly(scene, &[(5.5, 10.5), (10.5, 10.5)], false);
        }
        Icon::Code => {
            poly(scene, file_outline, true);
            poly(scene, file_fold, false);
            poly(scene, &[(7.0, 7.5), (5.5, 9.5), (7.0, 11.5)], false);
            poly(scene, &[(9.0, 7.5), (10.5, 9.5), (9.0, 11.5)], false);
        }
        Icon::Archive => {
            poly(scene, file_outline, true);
            poly(scene, &[(7.5, 1.5), (7.5, 3.0)], false);
            poly(scene, &[(8.5, 4.0), (8.5, 5.5)], false);
            poly(scene, &[(7.5, 6.5), (7.5, 8.0)], false);
            poly(scene, &[(7.0, 9.5), (9.0, 9.5), (9.0, 12.0), (7.0, 12.0)], true);
        }
        Icon::Image | Icon::Pictures => {
            poly(scene, &[(1.5, 2.5), (14.5, 2.5), (14.5, 13.5), (1.5, 13.5)], true);
            poly(scene, &[(2.5, 12.0), (6.0, 8.0), (8.5, 10.5), (10.0, 9.0), (13.5, 12.5)], false);
            scene.push(Cmd::Ellipse { cx: x + 10.5 * k, cy: y + 5.8 * k, rx: 1.3 * k, ry: 1.3 * k, color, stroke: None });
        }
        Icon::Video => {
            poly(scene, &[(1.5, 3.5), (14.5, 3.5), (14.5, 12.5), (1.5, 12.5)], true);
            poly(scene, &[(6.5, 6.0), (10.5, 8.0), (6.5, 10.0)], true);
        }
        Icon::Audio | Icon::Music => {
            poly(scene, &[(6.0, 12.0), (6.0, 2.5), (13.0, 1.5), (13.0, 10.5)], false);
            scene.push(Cmd::Ellipse { cx: x + 4.3 * k, cy: y + 12.2 * k, rx: 1.9 * k, ry: 1.6 * k, color, stroke: Some(w) });
            scene.push(Cmd::Ellipse { cx: x + 11.3 * k, cy: y + 10.7 * k, rx: 1.9 * k, ry: 1.6 * k, color, stroke: Some(w) });
        }
        Icon::App => {
            poly(scene, &[(1.5, 2.5), (14.5, 2.5), (14.5, 13.5), (1.5, 13.5)], true);
            poly(scene, &[(1.5, 5.5), (14.5, 5.5)], false);
        }
        Icon::Home => {
            poly(scene, &[(1.5, 7.5), (8.0, 2.0), (14.5, 7.5)], false);
            poly(scene, &[(3.5, 6.0), (3.5, 14.0), (12.5, 14.0), (12.5, 6.0)], false);
            poly(scene, &[(6.5, 14.0), (6.5, 10.0), (9.5, 10.0), (9.5, 14.0)], false);
        }
        Icon::Desktop => {
            poly(scene, &[(1.5, 2.5), (14.5, 2.5), (14.5, 11.0), (1.5, 11.0)], true);
            poly(scene, &[(8.0, 11.0), (8.0, 14.0)], false);
            poly(scene, &[(5.0, 14.0), (11.0, 14.0)], false);
        }
        Icon::Download => {
            poly(scene, &[(8.0, 1.5), (8.0, 10.5)], false);
            poly(scene, &[(4.0, 6.5), (8.0, 10.5), (12.0, 6.5)], false);
            poly(scene, &[(2.0, 14.0), (14.0, 14.0)], false);
        }
        Icon::Drive => {
            poly(scene, &[(1.5, 4.5), (14.5, 4.5), (14.5, 11.5), (1.5, 11.5)], true);
            poly(scene, &[(4.0, 9.0), (8.0, 9.0)], false);
            scene.push(Cmd::Ellipse { cx: x + 12.0 * k, cy: y + 9.0 * k, rx: 0.9 * k, ry: 0.9 * k, color, stroke: None });
        }
        Icon::Back => poly(scene, &[(10.0, 3.0), (5.0, 8.0), (10.0, 13.0)], false),
        Icon::Forward => poly(scene, &[(6.0, 3.0), (11.0, 8.0), (6.0, 13.0)], false),
        Icon::Up => {
            poly(scene, &[(8.0, 14.0), (8.0, 2.5)], false);
            poly(scene, &[(3.5, 7.0), (8.0, 2.5), (12.5, 7.0)], false);
        }
        Icon::Refresh => {
            let pts: Vec<_> = arc(8.0, 8.0, 5.5, -60.0, 250.0, 18);
            poly(scene, &pts, false);
            let (ex, ey) = pts[0];
            poly(scene, &[(ex - 3.6, ey - 0.4), (ex, ey), (ex + 0.4, ey - 3.6)], false);
        }
        Icon::Close => {
            poly(scene, &[(3.5, 3.5), (12.5, 12.5)], false);
            poly(scene, &[(12.5, 3.5), (3.5, 12.5)], false);
        }
        Icon::Maximize => poly(scene, &[(3.5, 3.5), (12.5, 3.5), (12.5, 12.5), (3.5, 12.5)], true),
        Icon::Restore => {
            poly(scene, &[(3.5, 5.5), (10.5, 5.5), (10.5, 12.5), (3.5, 12.5)], true);
            poly(scene, &[(5.5, 5.5), (5.5, 3.5), (12.5, 3.5), (12.5, 10.5), (10.5, 10.5)], false);
        }
        Icon::Minimize => poly(scene, &[(3.5, 8.0), (12.5, 8.0)], false),
        Icon::PanelRight => {
            poly(scene, &[(1.5, 2.5), (14.5, 2.5), (14.5, 13.5), (1.5, 13.5)], true);
            poly(scene, &[(10.0, 2.5), (10.0, 13.5)], false);
        }
        Icon::Eye => {
            let mut top = arc(8.0, 12.0, 8.0, 210.0, 330.0, 10);
            let bottom = arc(8.0, 4.0, 8.0, 30.0, 150.0, 10);
            top.extend(bottom);
            poly(scene, &top, true);
            scene.push(Cmd::Ellipse { cx: x + 8.0 * k, cy: y + 8.0 * k, rx: 2.2 * k, ry: 2.2 * k, color, stroke: None });
        }
    }
}
