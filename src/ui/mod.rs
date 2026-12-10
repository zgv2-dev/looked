//! The explorer UI: state, immediate-mode layout into a [`Scene`], and input handling.
//! Platform work is requested through [`Effect`]s, so this module stays free of Win32.

pub mod icons;
pub mod style;

use std::collections::HashSet;
use std::rc::Rc;

use crate::model::{self, Column, Entry, Kind, LocalTime, Selection, Sort};
use crate::scene::{Cmd, Color, Font, Hit, Measure, Pixels, Rect, Scene};
use icons::Icon;
use style::*;

/// Requests from the UI to the platform layer.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// List a folder off the UI thread, already sorted by `sort`.
    List {
        generation: u64,
        path: String,
        sort: Sort,
    },
    Open(String),
    Preview {
        id: u64,
        path: String,
        kind: Kind,
    },
    Minimize,
    ToggleMaximize,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Backspace,
    Escape,
    Left,
    Right,
    F5,
    A,
    H,
    P,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

pub struct Place {
    pub name: String,
    pub path: String,
    pub icon: Icon,
}

#[derive(Clone, Debug)]
pub struct Drive {
    pub root: String,
    pub label: String,
    pub total: u64,
    pub free: u64,
}

pub struct Listing {
    pub generation: u64,
    pub path: String,
    pub result: Result<Vec<Entry>, String>,
    /// The order the worker already sorted the entries in.
    pub sort: Sort,
    pub elapsed_ms: f32,
}

pub struct PreviewResult {
    pub id: u64,
    pub pixels: Option<Rc<Pixels>>,
    pub dimensions: Option<(u32, u32)>,
}

struct Preview {
    id: u64,
    path: String,
    pixels: Option<Rc<Pixels>>,
    dimensions: Option<(u32, u32)>,
}

/// Rows of the list after filtering hidden files, as indices into `entries`.
pub struct App {
    pub path: String,
    entries: Vec<Entry>,
    rows: Vec<usize>,
    selection: Selection,
    sort: Sort,
    scroll: f32,
    loading: bool,
    error: Option<String>,
    listed_ms: f32,
    generation: u64,
    back: Vec<String>,
    forward: Vec<String>,
    /// Name to select once the next listing arrives (the folder we came up from).
    reselect: Option<String>,
    pub places: Vec<Place>,
    pub drives: Vec<Drive>,
    pub today: LocalTime,
    show_hidden: bool,
    show_preview: bool,
    preview: Option<Preview>,
    next_preview_id: u64,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    pub size: (f32, f32),
    pub scale: f32,
    pub maximized: bool,
    /// True when DWM draws a live acrylic backdrop behind the (transparent) window.
    pub backdrop: bool,
    rows_view: Rect,
    type_buffer: String,
    type_time: u64,
    summary: Summary,
}

/// Folder totals, computed once per listing instead of every frame.
#[derive(Default)]
struct Summary {
    folders: usize,
    files: usize,
    images: usize,
    bytes: u64,
}

impl App {
    pub fn new(places: Vec<Place>, today: LocalTime) -> Self {
        Self {
            path: String::new(),
            entries: Vec::new(),
            rows: Vec::new(),
            selection: Selection::default(),
            sort: Sort::default(),
            scroll: 0.0,
            loading: false,
            error: None,
            listed_ms: 0.0,
            generation: 0,
            back: Vec::new(),
            forward: Vec::new(),
            reselect: None,
            places,
            drives: Vec::new(),
            today,
            show_hidden: true,
            show_preview: true,
            preview: None,
            next_preview_id: 1,
            hover: None,
            pressed: None,
            size: (1280.0, 800.0),
            scale: 1.0,
            maximized: false,
            backdrop: false,
            rows_view: Rect::default(),
            type_buffer: String::new(),
            type_time: 0,
            summary: Summary::default(),
        }
    }

    // ----- navigation -------------------------------------------------------------------------

    pub fn navigate(&mut self, path: String) -> Vec<Effect> {
        if !self.path.is_empty() && self.path != path {
            self.back.push(std::mem::take(&mut self.path));
            self.forward.clear();
        }
        self.reselect = None;
        self.load(path)
    }

    fn load(&mut self, path: String) -> Vec<Effect> {
        self.generation += 1;
        self.path = path.clone();
        self.loading = true;
        vec![Effect::List { generation: self.generation, path, sort: self.sort }]
    }

    fn go_back(&mut self) -> Vec<Effect> {
        let Some(prev) = self.back.pop() else { return vec![] };
        self.forward.push(std::mem::take(&mut self.path));
        self.reselect = None;
        self.load(prev)
    }

    fn go_forward(&mut self) -> Vec<Effect> {
        let Some(next) = self.forward.pop() else { return vec![] };
        self.back.push(std::mem::take(&mut self.path));
        self.reselect = None;
        self.load(next)
    }

    fn go_up(&mut self) -> Vec<Effect> {
        let Some(parent) = model::parent(&self.path) else { return vec![] };
        let child = model::display_name(&self.path);
        let fx = self.navigate(parent);
        self.reselect = Some(child);
        fx
    }

    fn refresh(&mut self) -> Vec<Effect> {
        self.reselect = self.focused_entry().map(|e| e.name.clone());
        let path = self.path.clone();
        self.load(path)
    }

    pub fn listing_done(&mut self, listing: Listing) -> Vec<Effect> {
        if listing.generation != self.generation {
            return vec![];
        }
        self.loading = false;
        self.listed_ms = listing.elapsed_ms;
        self.path = listing.path;
        match listing.result {
            Ok(mut entries) => {
                // Normally sorted on the worker; re-sort only if the order changed meanwhile.
                if listing.sort != self.sort {
                    model::sort_entries(&mut entries, self.sort);
                }
                self.entries = entries;
                self.error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.error = Some(e);
            }
        }
        let reselect = self.reselect.take();
        self.rebuild_rows(reselect);
        self.scroll = 0.0;
        if let Some(f) = self.selection.focus {
            self.ensure_visible(f);
        }
        self.preview_effects()
    }

    /// Recomputes visible rows, keeping (or restoring) the selection by name.
    fn rebuild_rows(&mut self, select_name: Option<String>) {
        let keep: HashSet<String> = match select_name {
            Some(n) => HashSet::from([n]),
            None => self.selection.indices().filter_map(|i| self.rows.get(i)).map(|&e| self.entries[e].name.clone()).collect(),
        };
        self.rows = (0..self.entries.len()).filter(|&i| self.show_hidden || !self.entries[i].hidden).collect();
        self.selection.reset(self.rows.len());
        if !keep.is_empty() {
            for (row, &e) in self.rows.iter().enumerate() {
                if keep.contains(&self.entries[e].name) {
                    self.selection.click(row, true, false);
                }
            }
        }
        let mut sum = Summary::default();
        for &i in &self.rows {
            let e = &self.entries[i];
            if e.is_dir {
                sum.folders += 1;
            } else {
                sum.files += 1;
                sum.bytes += e.size;
            }
            if e.kind == Kind::Image {
                sum.images += 1;
            }
        }
        self.summary = sum;
    }

    fn entry_at(&self, row: usize) -> Option<&Entry> {
        self.rows.get(row).map(|&i| &self.entries[i])
    }

    fn focused_entry(&self) -> Option<&Entry> {
        self.selection.focus.and_then(|r| self.entry_at(r))
    }

    fn open_row(&mut self, row: usize) -> Vec<Effect> {
        let Some(entry) = self.entry_at(row) else { return vec![] };
        let full = model::join(&self.path, &entry.name);
        if entry.is_dir { self.navigate(full) } else { vec![Effect::Open(full)] }
    }

    fn set_sort(&mut self, column: Column) {
        self.sort = if self.sort.column == column {
            Sort { column, ascending: !self.sort.ascending }
        } else {
            // Dates and sizes are most useful newest/largest first.
            Sort { column, ascending: matches!(column, Column::Name | Column::Type) }
        };
        model::sort_entries(&mut self.entries, self.sort);
        self.rebuild_rows(None);
    }

    // ----- preview ----------------------------------------------------------------------------

    fn preview_effects(&mut self) -> Vec<Effect> {
        let target = self.selection.single().and_then(|r| self.entry_at(r)).map(|e| (model::join(&self.path, &e.name), e.kind));
        match target {
            Some((path, kind)) if self.preview.as_ref().is_none_or(|p| p.path != path) => {
                let id = self.next_preview_id;
                self.next_preview_id += 1;
                self.preview = Some(Preview { id, path: path.clone(), pixels: None, dimensions: None });
                vec![Effect::Preview { id, path, kind }]
            }
            Some(_) => vec![],
            None => {
                self.preview = None;
                vec![]
            }
        }
    }

    pub fn preview_done(&mut self, result: PreviewResult) {
        if let Some(p) = self.preview.as_mut().filter(|p| p.id == result.id) {
            p.pixels = result.pixels;
            p.dimensions = result.dimensions;
        }
    }

    // ----- input ------------------------------------------------------------------------------

    /// Returns true when the hover state changed and a redraw is needed.
    pub fn hover(&mut self, hit: Option<Hit>) -> bool {
        let changed = self.hover != hit;
        self.hover = hit;
        changed
    }

    pub fn mouse_down(&mut self, hit: Option<Hit>, mods: Mods) -> Vec<Effect> {
        self.pressed = hit;
        match hit {
            Some(Hit::Row(r)) => {
                if !(self.selection.is_selected(r) && !mods.ctrl && !mods.shift && self.selection.count() > 1) {
                    self.selection.click(r, mods.ctrl, mods.shift);
                }
                self.preview_effects()
            }
            Some(Hit::ListBlank) if !mods.ctrl && !mods.shift => {
                self.selection.clear();
                self.preview_effects()
            }
            _ => vec![],
        }
    }

    pub fn mouse_up(&mut self, hit: Option<Hit>, mods: Mods) -> Vec<Effect> {
        let pressed = self.pressed.take();
        if pressed != hit {
            return vec![];
        }
        match hit {
            Some(Hit::Minimize) => vec![Effect::Minimize],
            Some(Hit::Maximize) => vec![Effect::ToggleMaximize],
            Some(Hit::Close) => vec![Effect::Close],
            Some(Hit::Back) => self.go_back(),
            Some(Hit::Forward) => self.go_forward(),
            Some(Hit::Up) => self.go_up(),
            Some(Hit::Refresh) => self.refresh(),
            Some(Hit::TogglePreview) => {
                self.show_preview = !self.show_preview;
                vec![]
            }
            Some(Hit::Crumb(i)) => match model::breadcrumbs(&self.path).get(i) {
                Some((_, full)) if *full != self.path => self.navigate(full.clone()),
                _ => vec![],
            },
            Some(Hit::Place(i)) => match self.places.get(i) {
                Some(p) => self.navigate(p.path.clone()),
                None => vec![],
            },
            Some(Hit::Drive(i)) => match self.drives.get(i) {
                Some(d) => self.navigate(d.root.clone()),
                None => vec![],
            },
            Some(Hit::Header(c)) => {
                self.set_sort(c);
                vec![]
            }
            Some(Hit::Row(r)) if !mods.ctrl && !mods.shift && self.selection.count() > 1 && self.selection.is_selected(r) => {
                // Plain click inside a multi-selection collapses it on release.
                self.selection.click(r, false, false);
                self.preview_effects()
            }
            _ => vec![],
        }
    }

    pub fn double_click(&mut self, hit: Option<Hit>) -> Vec<Effect> {
        match hit {
            Some(Hit::Row(r)) => self.open_row(r),
            Some(Hit::Caption) => vec![Effect::ToggleMaximize],
            _ => vec![],
        }
    }

    pub fn x_button(&mut self, forward: bool) -> Vec<Effect> {
        if forward { self.go_forward() } else { self.go_back() }
    }

    /// `lines` is positive when scrolling down.
    pub fn wheel(&mut self, lines: f32) {
        self.scroll += lines * ROW_H;
        self.clamp_scroll();
    }

    fn page_rows(&self) -> usize {
        ((self.rows_view.h / ROW_H).floor() as usize).max(1)
    }

    fn clamp_scroll(&mut self) {
        let content = self.rows.len() as f32 * ROW_H + LIST_PAD_BOTTOM;
        let max = (content - self.rows_view.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
    }

    fn ensure_visible(&mut self, row: usize) {
        let top = row as f32 * ROW_H;
        if top < self.scroll {
            self.scroll = top;
        } else if top + ROW_H > self.scroll + self.rows_view.h {
            self.scroll = top + ROW_H - self.rows_view.h;
        }
        self.clamp_scroll();
    }

    fn move_focus(&mut self, to: usize, mods: Mods) -> Vec<Effect> {
        if self.rows.is_empty() {
            return vec![];
        }
        let to = to.min(self.rows.len() - 1);
        if mods.ctrl && !mods.shift {
            self.selection.focus = Some(to);
        } else {
            self.selection.click(to, false, mods.shift);
        }
        self.ensure_visible(to);
        self.preview_effects()
    }

    pub fn key(&mut self, key: Key, mods: Mods) -> Vec<Effect> {
        let focus = self.selection.focus;
        let last = self.rows.len().saturating_sub(1);
        let page = self.page_rows();
        match key {
            Key::Left if mods.alt => self.go_back(),
            Key::Right if mods.alt => self.go_forward(),
            Key::Up if mods.alt => self.go_up(),
            Key::Backspace => self.go_back(),
            Key::Up => self.move_focus(focus.map_or(0, |f| f.saturating_sub(1)), mods),
            Key::Down => self.move_focus(focus.map_or(0, |f| f + 1), mods),
            Key::PageUp => self.move_focus(focus.map_or(0, |f| f.saturating_sub(page)), mods),
            Key::PageDown => self.move_focus(focus.map_or(0, |f| f + page), mods),
            Key::Home => self.move_focus(0, mods),
            Key::End => self.move_focus(last, mods),
            Key::Enter => match self.selection.single().or(focus) {
                Some(r) => self.open_row(r),
                None => vec![],
            },
            Key::Escape => {
                self.selection.clear();
                self.preview_effects()
            }
            Key::F5 => self.refresh(),
            Key::A if mods.ctrl => {
                self.selection.select_all();
                self.preview_effects()
            }
            Key::H if mods.ctrl => {
                self.show_hidden = !self.show_hidden;
                self.rebuild_rows(None);
                self.clamp_scroll();
                self.preview_effects()
            }
            Key::P if mods.ctrl => {
                self.show_preview = !self.show_preview;
                vec![]
            }
            _ => vec![],
        }
    }

    /// Type-to-select: jumps to the first row whose name starts with the typed prefix.
    pub fn char_input(&mut self, c: char, now_ms: u64) -> Vec<Effect> {
        if c.is_control() {
            return vec![];
        }
        if now_ms.saturating_sub(self.type_time) > 900 {
            self.type_buffer.clear();
        }
        self.type_time = now_ms;
        self.type_buffer.extend(c.to_lowercase());
        let prefix = self.type_buffer.clone();
        let start = self.selection.focus.unwrap_or(0);
        let n = self.rows.len();
        // A repeated single letter cycles through matches, like Explorer.
        let offset = usize::from(prefix.chars().count() == 1);
        let found = (0..n)
            .map(|k| (start + offset + k) % n.max(1))
            .find(|&r| self.entry_at(r).is_some_and(|e| e.name.to_lowercase().starts_with(&prefix)));
        match found {
            Some(r) => self.move_focus(r, Mods::default()),
            None => vec![],
        }
    }

    // ----- layout -----------------------------------------------------------------------------

    fn layout(&self) -> Layout {
        let (w, h) = self.size;
        let top = TITLE_H + TOOL_H;
        let preview_w = if self.show_preview && w > 900.0 { PREVIEW_W } else { 0.0 };
        let sidebar = Rect::new(0.0, top, SIDEBAR_W, h - top);
        let preview = Rect::new(w - preview_w, top, preview_w, h - top);
        let list = Rect::new(SIDEBAR_W, top, w - SIDEBAR_W - preview_w, h - top);
        let header = Rect::new(list.x, list.y, list.w, LIST_HEAD_H);
        let columns = Rect::new(list.x, header.bottom(), list.w, COL_HEAD_H);
        let status = Rect::new(list.x, h - STATUS_H, list.w, STATUS_H);
        let rows = Rect::new(list.x, columns.bottom(), list.w, (status.y - columns.bottom()).max(0.0));
        Layout { sidebar, preview, list, header, columns, rows, status }
    }

    pub fn build(&mut self, m: &dyn Measure) -> Scene {
        let l = self.layout();
        self.rows_view = l.rows;
        self.clamp_scroll();
        let mut s = Scene::default();
        self.draw_background(&mut s, &l);
        self.draw_title_bar(&mut s, m);
        self.draw_toolbar(&mut s, m);
        self.draw_sidebar(&mut s, m, &l);
        self.draw_list(&mut s, m, &l);
        self.draw_status(&mut s, m, &l);
        if l.preview.w > 0.0 {
            self.draw_preview(&mut s, m, &l);
        }
        s
    }

    fn hovered(&self, hit: Hit) -> bool {
        self.hover == Some(hit)
    }

    fn draw_background(&self, s: &mut Scene, l: &Layout) {
        let (w, h) = self.size;
        let all = Rect::new(0.0, 0.0, w, h);
        // With a live backdrop the window is see-through glass: tint it instead of covering it.
        let t = if self.backdrop { Tints::GLASS } else { Tints::OPAQUE };
        s.fill(all, 0.0, BG.with_alpha(t.base));
        let glow = |c: Color| c.with_alpha(c.a * t.glow);
        s.push(Cmd::Glow { cx: w * 0.05, cy: -h * 0.05, rx: w * 0.45, ry: h * 0.55, color: glow(GLOW_TEAL) });
        s.push(Cmd::Glow { cx: w * 0.55, cy: h * 1.08, rx: w * 0.55, ry: h * 0.5, color: glow(GLOW_PURPLE) });
        s.push(Cmd::Glow { cx: w * 1.02, cy: h * 0.8, rx: w * 0.25, ry: h * 0.45, color: glow(GLOW_WARM) });
        // Glass panels over the glows.
        s.fill(Rect::new(0.0, 0.0, w, TITLE_H + TOOL_H), 0.0, GLASS_CHROME.with_alpha(t.chrome));
        s.fill(l.sidebar, 0.0, GLASS_SIDE.with_alpha(t.side));
        s.fill(l.list, 0.0, GLASS_LIST.with_alpha(t.list));
        if l.preview.w > 0.0 {
            s.fill(l.preview, 0.0, GLASS_SIDE.with_alpha(t.side));
            s.line(l.preview.x, l.preview.y, l.preview.x, l.preview.bottom(), 1.0, EDGE);
        }
        s.line(0.0, TITLE_H + TOOL_H, w, TITLE_H + TOOL_H, 1.0, EDGE);
        s.line(l.sidebar.right(), l.sidebar.y, l.sidebar.right(), l.sidebar.bottom(), 1.0, EDGE);
        // Faint top highlight on the window edge.
        s.line(0.0, 0.5, w, 0.5, 1.0, HIGHLIGHT);
    }

    fn draw_title_bar(&self, s: &mut Scene, m: &dyn Measure) {
        let w = self.size.0;
        s.hit(Rect::new(0.0, 0.0, w, TITLE_H), Hit::Caption);
        icons::draw(s, Icon::Eye, 16.0, (TITLE_H - 16.0) / 2.0, 16.0, ACCENT);

        // Current location as a tab pill.
        let name = if self.path.is_empty() { "looked".to_string() } else { model::display_name(&self.path) };
        let text_w = m.width(&name, Font::Ui, 13.5, 0.0).min(220.0);
        let tab = Rect::new(46.0, 7.0, text_w + 56.0, TITLE_H - 12.0);
        s.fill(tab, 9.0, Color::hexa(0xffffff, 0.06));
        s.stroke(tab, 9.0, 1.0, Color::hexa(0xffffff, 0.07));
        icons::draw(s, Icon::Folder, tab.x + 12.0, tab.cy() - 7.0, 14.0, TEXT_DIM);
        text(s, m, tab.x + 34.0, tab.cy(), &name, Font::Ui, 13.5, TEXT, 0.0, Some(220.0));

        // Window buttons.
        let buttons = [
            (Hit::Minimize, Icon::Minimize),
            (Hit::Maximize, if self.maximized { Icon::Restore } else { Icon::Maximize }),
            (Hit::Close, Icon::Close),
        ];
        for (i, (hit, icon)) in buttons.into_iter().enumerate() {
            let r = Rect::new(w - (3 - i) as f32 * CAPTION_BTN_W, 0.0, CAPTION_BTN_W, TITLE_H);
            if self.hovered(hit) {
                let c = if hit == Hit::Close { Color::hex(0xc42b1c) } else { Color::hexa(0xffffff, 0.08) };
                s.fill(r, 0.0, c);
            }
            let fg = if hit == Hit::Close && self.hovered(hit) { TEXT } else { TEXT_DIM };
            icons::draw(s, icon, r.x + (r.w - 14.0) / 2.0, r.cy() - 7.0, 14.0, fg);
            s.hit(r, hit);
        }
    }

    fn tool_button(&self, s: &mut Scene, r: Rect, hit: Hit, icon: Icon, enabled: bool) {
        if enabled && self.hovered(hit) {
            s.fill(r, 8.0, Color::hexa(0xffffff, 0.07));
        }
        let fg = if enabled { TEXT_DIM } else { TEXT_FAINT.with_alpha(0.5) };
        icons::draw(s, icon, r.x + (r.w - 16.0) / 2.0, r.cy() - 8.0, 16.0, fg);
        if enabled {
            s.hit(r, hit);
        }
    }

    fn draw_toolbar(&self, s: &mut Scene, m: &dyn Measure) {
        let w = self.size.0;
        let y = TITLE_H;
        let b = |i: f32| Rect::new(12.0 + i * 36.0, y + (TOOL_H - 32.0) / 2.0, 32.0, 32.0);
        self.tool_button(s, b(0.0), Hit::Back, Icon::Back, !self.back.is_empty());
        self.tool_button(s, b(1.0), Hit::Forward, Icon::Forward, !self.forward.is_empty());
        self.tool_button(s, b(2.0), Hit::Up, Icon::Up, model::parent(&self.path).is_some());
        self.tool_button(s, b(3.0), Hit::Refresh, Icon::Refresh, !self.path.is_empty());

        let toggle = Rect::new(w - 44.0, b(0.0).y, 32.0, 32.0);
        self.tool_button(s, toggle, Hit::TogglePreview, Icon::PanelRight, true);
        if self.show_preview {
            s.fill(Rect::new(toggle.x + 9.0, toggle.bottom() - 4.0, 14.0, 2.0), 1.0, ACCENT.with_alpha(0.8));
        }

        // Breadcrumb: drop leading segments behind "…" when it doesn't fit.
        let crumbs = model::breadcrumbs(&self.path);
        let x0 = b(4.0).x + 14.0;
        let avail = toggle.x - 16.0 - x0;
        let size = 15.5;
        let sep_w = 26.0;
        let widths: Vec<f32> = crumbs
            .iter()
            .enumerate()
            .map(|(i, (n, _))| m.width(n, if i + 1 == crumbs.len() { Font::UiMedium } else { Font::Ui }, size, 0.0) + 12.0)
            .collect();
        let mut first = 0;
        let ellipsis_w = m.width("…", Font::Ui, size, 0.0) + 12.0 + sep_w;
        while first + 1 < crumbs.len() {
            let total: f32 = widths[first..].iter().sum::<f32>() + sep_w * (crumbs.len() - first - 1) as f32;
            let extra = if first > 0 { ellipsis_w } else { 0.0 };
            if total + extra <= avail {
                break;
            }
            first += 1;
        }
        let cy = y + TOOL_H / 2.0;
        let mut x = x0;
        if first > 0 {
            let r = Rect::new(x, cy - 15.0, ellipsis_w - sep_w, 30.0);
            if self.hovered(Hit::Crumb(first - 1)) {
                s.fill(r, 7.0, Color::hexa(0xffffff, 0.07));
            }
            text(s, m, x + 6.0, cy, "…", Font::Ui, size, TEXT_DIM, 0.0, None);
            s.hit(r, Hit::Crumb(first - 1));
            x += r.w;
            chevron(s, x + sep_w / 2.0, cy);
            x += sep_w;
        }
        for (i, (name, _)) in crumbs.iter().enumerate().skip(first) {
            let last = i + 1 == crumbs.len();
            let r = Rect::new(x, cy - 15.0, widths[i].min(avail.max(40.0)), 30.0);
            if !last && self.hovered(Hit::Crumb(i)) {
                s.fill(r, 7.0, Color::hexa(0xffffff, 0.07));
            }
            let (font, color) = if last { (Font::UiMedium, TEXT) } else { (Font::Ui, TEXT_DIM) };
            text(s, m, x + 6.0, cy, name, font, size, color, 0.0, Some(r.w - 12.0));
            s.hit(r, Hit::Crumb(i));
            x += r.w;
            if !last {
                chevron(s, x + sep_w / 2.0, cy);
                x += sep_w;
            }
        }
    }

    fn draw_sidebar(&self, s: &mut Scene, m: &dyn Measure, l: &Layout) {
        let sb = l.sidebar;
        s.push(Cmd::PushClip { rect: sb, radius: 0.0 });
        let mut y = sb.y + 14.0;
        let item_h = 34.0;
        for (i, place) in self.places.iter().enumerate() {
            let r = Rect::new(sb.x + 10.0, y, sb.w - 20.0, item_h);
            let active = self.path.eq_ignore_ascii_case(&place.path);
            if active {
                s.fill(r, 9.0, Color::hexa(0xffffff, 0.07));
            } else if self.hovered(Hit::Place(i)) {
                s.fill(r, 9.0, Color::hexa(0xffffff, 0.04));
            }
            icons::draw(s, place.icon, r.x + 12.0, r.cy() - 8.0, 16.0, if active { ACCENT } else { TEXT_DIM });
            text(s, m, r.x + 40.0, r.cy(), &place.name, Font::Ui, 14.0, TEXT, 0.0, Some(r.w - 50.0));
            s.hit(r, Hit::Place(i));
            y += item_h + 2.0;
        }

        y += 16.0;
        text(s, m, sb.x + 22.0, y + 6.0, "DRIVES", Font::Mono, 11.0, TEXT_FAINT, LABEL_TRACKING, None);
        y += 18.0;
        for (i, d) in self.drives.iter().enumerate() {
            let r = Rect::new(sb.x + 10.0, y, sb.w - 20.0, 46.0);
            let active = self.path.eq_ignore_ascii_case(&d.root);
            if active {
                s.fill(r, 9.0, Color::hexa(0xffffff, 0.07));
            } else if self.hovered(Hit::Drive(i)) {
                s.fill(r, 9.0, Color::hexa(0xffffff, 0.04));
            }
            let row_cy = r.y + 16.0;
            icons::draw(s, Icon::Drive, r.x + 12.0, row_cy - 8.0, 16.0, TEXT_DIM);
            text(s, m, r.x + 40.0, row_cy, &d.label, Font::Ui, 14.0, TEXT, 0.0, Some(r.w - 48.0));
            if d.total > 0 {
                let used = d.total.saturating_sub(d.free);
                let usage = format!("{} / {}", short_size(used), short_size(d.total));
                let usage_w = m.width(&usage, Font::Mono, 10.5, 0.02);
                let frac = used as f32 / d.total as f32;
                let bar = Rect::new(r.x + 40.0, r.y + 32.0, (r.w - 56.0 - usage_w).max(20.0), 3.0);
                s.fill(bar, 1.5, Color::hexa(0xffffff, 0.08));
                let color = if frac > 0.85 { AMBER } else { ACCENT };
                s.fill(Rect::new(bar.x, bar.y, bar.w * frac, bar.h), 1.5, color);
                text(s, m, r.right() - 8.0 - usage_w, bar.cy(), &usage, Font::Mono, 10.5, TEXT_FAINT, 0.02, None);
            }
            s.hit(r, Hit::Drive(i));
            y += r.h + 4.0;
        }
        s.push(Cmd::PopClip);
    }

    fn draw_list(&self, s: &mut Scene, m: &dyn Measure, l: &Layout) {
        // Header: folder title and summary chips.
        let h = l.header;
        let title = if self.path.is_empty() { "looked".to_string() } else { model::display_name(&self.path) };
        let Summary { folders, files, images, bytes: total } = self.summary;
        let mut chips: Vec<(String, Option<Color>)> =
            vec![(format!("{folders} FOLDERS"), Some(AMBER)), (format!("{files} FILES"), Some(ACCENT))];
        if images > 0 {
            chips.push((format!("{images} IMAGES"), Some(PURPLE)));
        }
        if total > 0 {
            chips.push((model::format_size(total).to_uppercase(), None));
        }
        let mut x = h.right() - 20.0;
        let chip_cy = h.y + 28.0;
        let mut chips_left = x;
        for (label, dot) in chips.iter().rev() {
            let tw = m.width(label, Font::Mono, 11.0, LABEL_TRACKING);
            let cw = tw + 24.0 + if dot.is_some() { 12.0 } else { 0.0 };
            let r = Rect::new(x - cw, chip_cy - 12.0, cw, 24.0);
            if r.x < h.x + 160.0 {
                break;
            }
            s.fill(r, 12.0, Color::hexa(0xffffff, 0.05));
            s.stroke(r, 12.0, 1.0, Color::hexa(0xffffff, 0.06));
            let mut tx = r.x + 12.0;
            if let Some(c) = dot {
                s.push(Cmd::Ellipse { cx: tx + 3.0, cy: chip_cy, rx: 3.0, ry: 3.0, color: *c, stroke: None });
                tx += 12.0;
            }
            text(s, m, tx, chip_cy, label, Font::Mono, 11.0, TEXT_DIM, LABEL_TRACKING, None);
            x = r.x - 8.0;
            chips_left = r.x;
        }
        text(s, m, h.x + 24.0, chip_cy, &title, Font::UiMedium, 20.0, TEXT, 0.0, Some((chips_left - h.x - 40.0).max(40.0)));

        // Column headers.
        let cols = self.columns(l.columns);
        let c = l.columns;
        s.line(c.x + 12.0, c.bottom() - 0.5, c.right() - 12.0, c.bottom() - 0.5, 1.0, EDGE);
        for (column, label, x, w, right) in cols.headers() {
            let r = Rect::new(x - 6.0, c.y, w + 12.0, c.h);
            if self.hovered(Hit::Header(column)) {
                s.fill(r.inset(0.0, 3.0), 6.0, Color::hexa(0xffffff, 0.04));
            }
            let mut label = label.to_string();
            if self.sort.column == column {
                label = format!("{} {label}", if self.sort.ascending { "↑" } else { "↓" });
            }
            let tw = m.width(&label, Font::Mono, 11.0, LABEL_TRACKING);
            let tx = if right { x + w - tw } else { x };
            let color = if self.sort.column == column { TEXT_DIM } else { TEXT_FAINT };
            text(s, m, tx, c.cy(), &label, Font::Mono, 11.0, color, LABEL_TRACKING, None);
            s.hit(r, Hit::Header(column));
        }

        // Rows (virtualized).
        let rv = l.rows;
        s.hit(rv, Hit::ListBlank);
        s.push(Cmd::PushClip { rect: rv, radius: 0.0 });
        if let Some(err) = &self.error {
            text(s, m, rv.x + 24.0, rv.y + 40.0, err, Font::Ui, 14.0, Color::hex(0xf87171), 0.0, Some(rv.w - 48.0));
        } else if self.rows.is_empty() && !self.loading {
            text(s, m, rv.x + 24.0, rv.y + 40.0, "This folder is empty.", Font::Ui, 14.0, TEXT_FAINT, 0.0, None);
        }
        let first = (self.scroll / ROW_H).floor().max(0.0) as usize;
        let count = (rv.h / ROW_H).ceil() as usize + 1;
        for row in first..(first + count).min(self.rows.len()) {
            let e = &self.entries[self.rows[row]];
            let y = rv.y + row as f32 * ROW_H - self.scroll;
            let r = Rect::new(rv.x + 12.0, y + 1.0, rv.w - 24.0, ROW_H - 2.0);
            let selected = self.selection.is_selected(row);
            if selected {
                s.fill(r, 9.0, ACCENT.with_alpha(0.13));
                s.stroke(r.inset(0.5, 0.5), 9.0, 1.0, ACCENT.with_alpha(0.45));
            } else if self.hovered(Hit::Row(row)) {
                s.fill(r, 9.0, Color::hexa(0xffffff, 0.045));
            }
            if self.selection.focus == Some(row) && !selected {
                s.stroke(r.inset(0.5, 0.5), 9.0, 1.0, Color::hexa(0xffffff, 0.12));
            }
            let dim = if e.hidden { 0.55 } else { 1.0 };
            let icon_color = if selected { ACCENT } else { TEXT_DIM };
            icons::draw(s, Icon::for_kind(e.kind), cols.name_x, r.cy() - 8.0, 16.0, icon_color.with_alpha(dim));
            text(s, m, cols.name_x + 28.0, r.cy(), &e.name, Font::Ui, 14.0, TEXT.with_alpha(dim), 0.0, Some(cols.name_w - 36.0));
            if let Some(x) = cols.modified_x {
                let d = model::format_date(e.modified, self.today);
                text(s, m, x, r.cy(), &d, Font::Ui, 13.5, TEXT_DIM.with_alpha(dim), 0.0, Some(cols.modified_w - 8.0));
            }
            if let Some(x) = cols.type_x {
                text(s, m, x, r.cy(), &e.type_label, Font::Ui, 13.5, TEXT_DIM.with_alpha(dim), 0.0, Some(cols.type_w - 8.0));
            }
            if !e.is_dir {
                let size = model::format_size(e.size);
                let tw = m.width(&size, Font::Mono, 12.5, 0.03);
                let color = if selected { ACCENT } else { TEXT.with_alpha(0.85 * dim) };
                text(s, m, cols.size_x + cols.size_w - tw, r.cy(), &size, Font::Mono, 12.5, color, 0.03, None);
            }
            s.hit(r, Hit::Row(row));
        }
        s.push(Cmd::PopClip);

        // Scroll indicator.
        let content = self.rows.len() as f32 * ROW_H + LIST_PAD_BOTTOM;
        if content > rv.h && rv.h > 0.0 {
            let thumb_h = (rv.h * rv.h / content).max(28.0);
            let t = self.scroll / (content - rv.h);
            let thumb = Rect::new(rv.right() - 7.0, rv.y + 2.0 + t * (rv.h - thumb_h - 4.0), 4.0, thumb_h);
            s.fill(thumb, 2.0, Color::hexa(0xffffff, 0.16));
        }
    }

    fn columns(&self, c: Rect) -> Columns {
        let inner_x = c.x + 24.0;
        let inner_r = c.right() - 28.0;
        let size_w = 84.0;
        let size_x = inner_r - size_w;
        let width = inner_r - inner_x;
        let (type_w, modified_w) = (if width > 620.0 { 150.0 } else { 0.0 }, if width > 470.0 { 170.0 } else { 0.0 });
        let type_x = size_x - 16.0 - type_w;
        let modified_x = type_x - modified_w;
        let name_w = modified_x - inner_x;
        Columns {
            name_x: inner_x,
            name_w,
            modified_x: (modified_w > 0.0).then_some(modified_x),
            modified_w,
            type_x: (type_w > 0.0).then_some(type_x),
            type_w,
            size_x,
            size_w,
        }
    }

    fn draw_status(&self, s: &mut Scene, m: &dyn Measure, l: &Layout) {
        let st = l.status;
        s.fill(st, 0.0, Color::hexa(0x000000, 0.18));
        s.line(st.x, st.y, st.right(), st.y, 1.0, EDGE);
        let n = self.rows.len();
        let sel = self.selection.count();
        let mut left = format!("{n} ITEMS");
        if sel > 0 {
            let bytes: u64 = self.selection.indices().filter_map(|r| self.entry_at(r)).map(|e| e.size).sum();
            left += &format!(" · {sel} SELECTED");
            if bytes > 0 {
                left += &format!(" ({})", model::format_size(bytes).to_uppercase());
            }
        }
        let x = st.x + 24.0;
        text(s, m, x, st.cy(), &left, Font::Mono, 11.0, TEXT_FAINT, LABEL_TRACKING, None);
        let x = x + m.width(&left, Font::Mono, 11.0, LABEL_TRACKING) + 28.0;
        let (msg, color) =
            if self.loading { ("LISTING…".to_string(), TEXT_DIM) } else { (format!("LISTED IN {:.1} MS", self.listed_ms), ACCENT) };
        if x + 160.0 < st.right() - 120.0 {
            s.push(Cmd::Ellipse { cx: x + 3.0, cy: st.cy(), rx: 3.0, ry: 3.0, color, stroke: None });
            text(s, m, x + 14.0, st.cy(), &msg, Font::Mono, 11.0, color, LABEL_TRACKING, None);
        }
        let right = format!("{}DETAILS  {:.0}%", if self.show_hidden { "" } else { "HIDDEN OFF  " }, self.scale * 100.0);
        let rw = m.width(&right, Font::Mono, 11.0, LABEL_TRACKING);
        text(s, m, st.right() - 24.0 - rw, st.cy(), &right, Font::Mono, 11.0, TEXT_FAINT, LABEL_TRACKING, None);
    }

    fn draw_preview(&self, s: &mut Scene, m: &dyn Measure, l: &Layout) {
        let p = l.preview;
        s.push(Cmd::PushClip { rect: p, radius: 0.0 });
        let pad = 20.0;
        let x = p.x + pad;
        let w = p.w - 2.0 * pad;
        let mut y = p.y + pad;
        let frame = Rect::new(x, y, w, (w * 0.72).round());
        s.fill(frame, 14.0, Color::hexa(0xffffff, 0.03));
        y = frame.bottom() + 26.0;

        let selected: Vec<&Entry> = self.selection.indices().filter_map(|r| self.entry_at(r)).collect();
        let kv_x = x + 112.0;
        let kv = |s: &mut Scene, y: &mut f32, k: &str, v: &str| {
            text(s, m, x, *y, k, Font::Mono, 11.0, TEXT_FAINT, LABEL_TRACKING, None);
            text(s, m, kv_x, *y, v, Font::Ui, 13.5, TEXT, 0.0, Some(p.right() - pad - kv_x));
            *y += 26.0;
        };

        if let [e] = selected.as_slice() {
            let preview = self.preview.as_ref().filter(|pv| pv.path.ends_with(&e.name));
            match preview.and_then(|pv| pv.pixels.clone()) {
                Some(px) => {
                    let (iw, ih) = (px.width as f32, px.height as f32);
                    let k = (frame.w / iw).min(frame.h / ih);
                    let k = if e.kind == Kind::Image || e.kind == Kind::Video { k } else { k.min(1.0 / self.scale.max(0.5)) };
                    let (dw, dh) = (iw * k, ih * k);
                    let img = Rect::new(frame.x + (frame.w - dw) / 2.0, frame.y + (frame.h - dh) / 2.0, dw, dh);
                    s.push(Cmd::PushClip { rect: frame, radius: 14.0 });
                    s.push(Cmd::Image { rect: img, pixels: px });
                    s.push(Cmd::PopClip);
                }
                None => {
                    icons::draw(s, Icon::for_kind(e.kind), frame.x + frame.w / 2.0 - 24.0, frame.cy() - 24.0, 48.0, TEXT_FAINT);
                }
            }
            s.stroke(frame, 14.0, 1.0, Color::hexa(0xffffff, 0.07));
            text(s, m, x, y, &e.name, Font::UiMedium, 17.0, TEXT, 0.0, Some(w));
            y += 22.0;
            let mut sub = e.type_label.to_uppercase();
            if !e.is_dir {
                sub += &format!(" · {}", model::format_size(e.size).to_uppercase());
            }
            text(s, m, x, y, &sub, Font::Mono, 11.0, TEXT_DIM, LABEL_TRACKING, Some(w));
            y += 34.0;
            if let Some((dw, dh)) = preview.and_then(|pv| pv.dimensions) {
                kv(s, &mut y, "DIMENSIONS", &format!("{dw} × {dh}"));
            }
            kv(s, &mut y, "MODIFIED", &model::format_date_long(e.modified, self.today));
            kv(s, &mut y, "CREATED", &model::format_date_long(e.created, self.today));
            kv(s, &mut y, "LOCATION", &model::display_name(&self.path));
            let mut attrs = Vec::new();
            if e.hidden {
                attrs.push("Hidden");
            }
            if e.system {
                attrs.push("System");
            }
            if e.readonly {
                attrs.push("Read-only");
            }
            if !attrs.is_empty() {
                kv(s, &mut y, "ATTRIBUTES", &attrs.join(", "));
            }
        } else {
            s.stroke(frame, 14.0, 1.0, Color::hexa(0xffffff, 0.07));
            let (icon, title, sub) = if selected.is_empty() {
                let name = if self.path.is_empty() { "looked".into() } else { model::display_name(&self.path) };
                (Icon::Folder, name, format!("FOLDER · {} ITEMS", self.rows.len()))
            } else {
                let bytes: u64 = selected.iter().map(|e| e.size).sum();
                (Icon::File, format!("{} items selected", selected.len()), model::format_size(bytes).to_uppercase())
            };
            icons::draw(s, icon, frame.x + frame.w / 2.0 - 24.0, frame.cy() - 24.0, 48.0, TEXT_FAINT);
            text(s, m, x, y, &title, Font::UiMedium, 17.0, TEXT, 0.0, Some(w));
            y += 22.0;
            text(s, m, x, y, &sub, Font::Mono, 11.0, TEXT_DIM, LABEL_TRACKING, Some(w));
            y += 34.0;
            if selected.is_empty() {
                kv(s, &mut y, "PATH", &self.path);
            }
        }
        s.push(Cmd::PopClip);
    }
}

struct Layout {
    sidebar: Rect,
    preview: Rect,
    list: Rect,
    header: Rect,
    columns: Rect,
    rows: Rect,
    status: Rect,
}

struct Columns {
    name_x: f32,
    name_w: f32,
    modified_x: Option<f32>,
    modified_w: f32,
    type_x: Option<f32>,
    type_w: f32,
    size_x: f32,
    size_w: f32,
}

impl Columns {
    fn headers(&self) -> Vec<(Column, &'static str, f32, f32, bool)> {
        let mut v = vec![(Column::Name, "NAME", self.name_x, self.name_w - 16.0, false)];
        if let Some(x) = self.modified_x {
            v.push((Column::Modified, "DATE MODIFIED", x, self.modified_w - 8.0, false));
        }
        if let Some(x) = self.type_x {
            v.push((Column::Type, "TYPE", x, self.type_w - 8.0, false));
        }
        v.push((Column::Size, "SIZE", self.size_x, self.size_w, true));
        v
    }
}

/// One line of text vertically centred on `cy`.
#[allow(clippy::too_many_arguments)]
fn text(
    s: &mut Scene,
    m: &dyn Measure,
    x: f32,
    cy: f32,
    t: &str,
    font: Font,
    size: f32,
    color: Color,
    tracking: f32,
    max_width: Option<f32>,
) {
    if t.is_empty() {
        return;
    }
    let baseline = (cy + m.cap_height(font, size) / 2.0).round();
    s.push(Cmd::Text { x, y: baseline, text: Rc::from(t), font, size, color, tracking, max_width });
}

fn chevron(s: &mut Scene, cx: f32, cy: f32) {
    s.path(vec![(cx - 2.0, cy - 4.0), (cx + 2.0, cy), (cx - 2.0, cy + 4.0)], false, 1.2, TEXT_FAINT);
}

/// Compact drive sizes for the sidebar: "212 GB", "1.8 TB".
fn short_size(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let gb = bytes as f64 / GB;
    if gb >= 1000.0 { format!("{:.1} TB", gb / 1024.0) } else { format!("{gb:.0} GB") }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedMeasure;
    impl Measure for FixedMeasure {
        fn width(&self, text: &str, _: Font, size: f32, tracking: f32) -> f32 {
            text.chars().count() as f32 * (size * 0.55 + tracking * size)
        }
        fn cap_height(&self, _: Font, size: f32) -> f32 {
            size * 0.7
        }
    }

    fn listing(app: &App, names: &[(&str, bool)]) -> Listing {
        Listing {
            generation: app.generation,
            path: app.path.clone(),
            result: Ok(names.iter().map(|(n, d)| Entry::new((*n).into(), *d)).collect()),
            sort: Sort { column: Column::Size, ascending: false },
            elapsed_ms: 1.0,
        }
    }

    #[test]
    fn navigate_up_reselects_child() {
        let mut app = App::new(vec![], LocalTime::default());
        let fx = app.navigate(r"C:\Users\Dev".into());
        assert_eq!(fx, vec![Effect::List { generation: 1, path: r"C:\Users\Dev".into(), sort: Sort::default() }]);
        let l = listing(&app, &[("a.txt", false)]);
        app.listing_done(l);
        app.go_up();
        let l = listing(&app, &[("Dev", true), ("Public", true)]);
        app.listing_done(l);
        assert_eq!(app.selection.single(), Some(0));
        assert_eq!(app.back, vec![r"C:\Users\Dev".to_string()]);
        // Back returns to the child folder.
        let fx = app.go_back();
        assert!(matches!(&fx[..], [Effect::List { path, .. }] if path == r"C:\Users\Dev"));
    }

    #[test]
    fn stale_listing_ignored() {
        let mut app = App::new(vec![], LocalTime::default());
        app.navigate(r"C:\A".into());
        let stale = listing(&app, &[("x", false)]);
        app.navigate(r"C:\B".into());
        app.listing_done(stale);
        assert!(app.loading);
        assert!(app.rows.is_empty());
    }

    #[test]
    fn builds_scene_and_hits_rows() {
        let mut app = App::new(vec![], LocalTime::default());
        app.navigate(r"C:\Data".into());
        let names: Vec<(String, bool)> = (0..200).map(|i| (format!("file{i}.txt"), false)).collect();
        let refs: Vec<(&str, bool)> = names.iter().map(|(n, d)| (n.as_str(), *d)).collect();
        let l = listing(&app, &refs);
        app.listing_done(l);
        let scene = app.build(&FixedMeasure);
        // Only visible rows are emitted.
        let rows = scene.hits.iter().filter(|(_, h)| matches!(h, Hit::Row(_))).count();
        assert!(rows > 5 && rows < 60, "{rows}");
        let (r, _) = scene.hits.iter().find(|(_, h)| *h == Hit::Row(0)).unwrap();
        assert_eq!(scene.hit_test(r.x + 5.0, r.cy()), Some(Hit::Row(0)));
        // Keyboard paging scrolls the selection into view.
        app.key(Key::End, Mods::default());
        assert_eq!(app.selection.focus, Some(199));
        assert!(app.scroll > 0.0);
    }

    #[test]
    fn type_to_select() {
        let mut app = App::new(vec![], LocalTime::default());
        app.navigate(r"C:\D".into());
        let l = listing(&app, &[("alpha", false), ("beta", false), ("bravo", false)]);
        app.listing_done(l);
        app.char_input('b', 0);
        assert_eq!(app.selection.single(), Some(1));
        app.char_input('r', 100);
        assert_eq!(app.selection.single(), Some(2));
        app.char_input('b', 5000);
        assert_eq!(app.selection.single(), Some(1));
    }
}
