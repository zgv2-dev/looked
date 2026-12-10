//! Text: our own single-line layout over embedded fonts, drawn as DirectWrite glyph runs.
//!
//! Inter and JetBrains Mono are embedded, so Latin and Ukrainian Cyrillic always render the
//! same. Characters they lack fall back to system faces (CJK, symbols, emoji) chosen per
//! character with `IDWriteFont::HasCharacter`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use windows::Win32::Graphics::Direct2D::{ID2D1Brush, ID2D1DeviceContext};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FACE_TYPE_TRUETYPE, DWRITE_FONT_METRICS, DWRITE_FONT_SIMULATIONS_NONE,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_GLYPH_METRICS, DWRITE_GLYPH_RUN,
    DWRITE_MEASURING_MODE_NATURAL, DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFont, IDWriteFontCollection,
    IDWriteFontFace,
};
use windows::core::{BOOL, HSTRING, Result};
use windows_numerics::Vector2;

use crate::scene::{Font, Measure};

static INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
static INTER_MEDIUM: &[u8] = include_bytes!("../../assets/fonts/Inter-Medium.ttf");
static MONO_REGULAR: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf");

/// System families tried, in order, for characters the embedded fonts don't cover.
const FALLBACK_FAMILIES: &[&str] = &[
    "Segoe UI",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Yu Gothic UI",
    "Microsoft YaHei UI",
    "Malgun Gothic",
    "Nirmala UI",
    "Leelawadee UI",
    "Ebrima",
    "Segoe UI Historic",
];

struct Face {
    face: IDWriteFontFace,
    units_per_em: f32,
    ascent: f32,
    cap_height: f32,
    /// char → (glyph index, advance in design units)
    glyphs: RefCell<HashMap<char, (u16, f32)>>,
}

impl Face {
    fn new(face: IDWriteFontFace) -> Self {
        let mut m = DWRITE_FONT_METRICS::default();
        unsafe { face.GetMetrics(&mut m) };
        Self {
            face,
            units_per_em: f32::from(m.designUnitsPerEm.max(1)),
            ascent: f32::from(m.ascent),
            cap_height: f32::from(m.capHeight),
            glyphs: RefCell::new(HashMap::new()),
        }
    }

    /// Glyph and design advance, or `None` if the face lacks the character.
    fn glyph(&self, c: char) -> Option<(u16, f32)> {
        if let Some(g) = self.glyphs.borrow().get(&c) {
            return (g.0 != 0).then_some(*g);
        }
        let cp = c as u32;
        let mut index = 0u16;
        let mut advance = 0.0;
        unsafe {
            if self.face.GetGlyphIndices(&cp, 1, &mut index).is_ok() && index != 0 {
                let mut gm = DWRITE_GLYPH_METRICS::default();
                if self.face.GetDesignGlyphMetrics(&index, 1, &mut gm, false).is_ok() {
                    advance = gm.advanceWidth as f32;
                }
            }
        }
        self.glyphs.borrow_mut().insert(c, (index, advance));
        (index != 0).then_some((index, advance))
    }
}

/// A run of glyphs from one face.
struct Run {
    face: usize,
    glyphs: Vec<u16>,
    advances: Vec<f32>,
}

struct Layout {
    runs: Vec<Run>,
    width: f32,
}

#[derive(Hash, PartialEq, Eq)]
struct Key {
    text: Rc<str>,
    font: Font,
    size: u32,
    tracking: u32,
    max_width: u32,
}

pub struct TextSystem {
    /// Embedded faces first (indexed by `Font`), then lazily-loaded system fallbacks.
    faces: RefCell<Vec<Rc<Face>>>,
    fallbacks: RefCell<Vec<(IDWriteFont, Option<usize>)>>,
    cache: RefCell<HashMap<Key, Rc<Layout>>>,
}

fn primary(font: Font) -> usize {
    match font {
        Font::Ui => 0,
        Font::UiMedium => 1,
        Font::Mono => 2,
    }
}

impl TextSystem {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let loader = factory.CreateInMemoryFontFileLoader()?;
            factory.RegisterFontFileLoader(&loader)?;
            let mut faces = Vec::new();
            for data in [INTER_REGULAR, INTER_MEDIUM, MONO_REGULAR] {
                // A null owner makes the loader keep its own copy of the bytes.
                let file = loader.CreateInMemoryFontFileReference(&factory, data.as_ptr().cast(), data.len() as u32, None)?;
                let face = factory.CreateFontFace(DWRITE_FONT_FACE_TYPE_TRUETYPE, &[Some(file)], 0, DWRITE_FONT_SIMULATIONS_NONE)?;
                faces.push(Rc::new(Face::new(face)));
            }

            let mut collection: Option<IDWriteFontCollection> = None;
            let base: &IDWriteFactory = &factory;
            base.GetSystemFontCollection(&mut collection, false)?;
            let mut fallbacks = Vec::new();
            if let Some(collection) = collection {
                for name in FALLBACK_FAMILIES {
                    let mut index = 0u32;
                    let mut exists = BOOL(0);
                    if collection.FindFamilyName(&HSTRING::from(*name), &mut index, &mut exists).is_ok()
                        && exists.as_bool()
                        && let Ok(font) = collection.GetFontFamily(index).and_then(|f| {
                            f.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                        })
                    {
                        fallbacks.push((font, None));
                    }
                }
            }
            Ok(Self { faces: RefCell::new(faces), fallbacks: RefCell::new(fallbacks), cache: RefCell::new(HashMap::new()) })
        }
    }

    fn face(&self, i: usize) -> Rc<Face> {
        self.faces.borrow()[i].clone()
    }

    /// Finds a face for `c`: the requested embedded font, the other embedded fonts, then
    /// system fallbacks. Returns the face index and glyph.
    fn resolve(&self, c: char, font: Font) -> Option<(usize, u16, f32)> {
        let p = primary(font);
        for i in std::iter::once(p).chain((0..3).filter(|&i| i != p)) {
            if let Some((g, a)) = self.face(i).glyph(c) {
                return Some((i, g, a));
            }
        }
        let count = self.fallbacks.borrow().len();
        for k in 0..count {
            let (font_obj, loaded) = {
                let fb = self.fallbacks.borrow();
                (fb[k].0.clone(), fb[k].1)
            };
            if !unsafe { font_obj.HasCharacter(c as u32) }.map(|b| b.as_bool()).unwrap_or(false) {
                continue;
            }
            let index = match loaded {
                Some(i) => i,
                None => {
                    let face = unsafe { font_obj.CreateFontFace() }.ok()?;
                    let mut faces = self.faces.borrow_mut();
                    faces.push(Rc::new(Face::new(face)));
                    let i = faces.len() - 1;
                    self.fallbacks.borrow_mut()[k].1 = Some(i);
                    i
                }
            };
            if let Some((g, a)) = self.face(index).glyph(c) {
                return Some((index, g, a));
            }
        }
        None
    }

    fn layout(&self, text: &Rc<str>, font: Font, size: f32, tracking: f32, max_width: Option<f32>) -> Rc<Layout> {
        let key = Key {
            text: text.clone(),
            font,
            size: size.to_bits(),
            tracking: tracking.to_bits(),
            max_width: max_width.unwrap_or(f32::INFINITY).to_bits(),
        };
        if let Some(l) = self.cache.borrow().get(&key) {
            return l.clone();
        }
        let layout = Rc::new(self.shape(text, font, size, tracking, max_width));
        let mut cache = self.cache.borrow_mut();
        if cache.len() > 8192 {
            cache.clear();
        }
        cache.insert(key, layout.clone());
        layout
    }

    fn shape(&self, text: &str, font: Font, size: f32, tracking: f32, max_width: Option<f32>) -> Layout {
        let extra = tracking * size;
        let mut glyphs: Vec<(usize, u16, f32)> = Vec::with_capacity(text.len());
        for c in text.chars() {
            let c = if c.is_control() { ' ' } else { c };
            let (face, g, a) = self.resolve(c, font).or_else(|| self.resolve('\u{FFFD}', font)).unwrap_or((primary(font), 0, 0.0));
            let em = self.face(face).units_per_em;
            glyphs.push((face, g, a * size / em + extra));
        }
        let mut width: f32 = glyphs.iter().map(|g| g.2).sum();
        if let Some(max) = max_width.filter(|&m| width > m) {
            let (ef, eg, ea) = self.resolve('…', font).unwrap_or((primary(font), 0, 0.0));
            let ell = ea * size / self.face(ef).units_per_em + extra;
            while width + ell > max && !glyphs.is_empty() {
                width -= glyphs.pop().map_or(0.0, |g| g.2);
            }
            // Don't leave a dangling space before the ellipsis.
            while glyphs.last().is_some_and(|g| self.face(g.0).glyph(' ').is_some_and(|s| s.0 == g.1)) {
                width -= glyphs.pop().map_or(0.0, |g| g.2);
            }
            glyphs.push((ef, eg, ell));
            width += ell;
        }
        let mut runs: Vec<Run> = Vec::new();
        for (face, g, a) in glyphs {
            match runs.last_mut() {
                Some(r) if r.face == face => {
                    r.glyphs.push(g);
                    r.advances.push(a);
                }
                _ => runs.push(Run { face, glyphs: vec![g], advances: vec![a] }),
            }
        }
        Layout { runs, width }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        ctx: &ID2D1DeviceContext,
        brush: &ID2D1Brush,
        x: f32,
        baseline: f32,
        text: &Rc<str>,
        font: Font,
        size: f32,
        tracking: f32,
        max_width: Option<f32>,
    ) {
        let layout = self.layout(text, font, size, tracking, max_width);
        let mut pen = x;
        for run in &layout.runs {
            let face = self.face(run.face);
            let glyph_run = DWRITE_GLYPH_RUN {
                fontFace: ManuallyDrop::new(Some(face.face.clone())),
                fontEmSize: size,
                glyphCount: run.glyphs.len() as u32,
                glyphIndices: run.glyphs.as_ptr(),
                glyphAdvances: run.advances.as_ptr(),
                glyphOffsets: std::ptr::null(),
                isSideways: BOOL(0),
                bidiLevel: 0,
            };
            unsafe {
                ctx.DrawGlyphRun(Vector2 { x: pen, y: baseline }, &glyph_run, None, brush, DWRITE_MEASURING_MODE_NATURAL);
            }
            // Release the face reference held by the run.
            drop(ManuallyDrop::into_inner(glyph_run.fontFace));
            pen += run.advances.iter().sum::<f32>();
        }
    }

    #[allow(dead_code)]
    pub fn ascent(&self, font: Font, size: f32) -> f32 {
        let f = self.face(primary(font));
        f.ascent * size / f.units_per_em
    }
}

impl Measure for TextSystem {
    fn width(&self, text: &str, font: Font, size: f32, tracking: f32) -> f32 {
        self.layout(&Rc::from(text), font, size, tracking, None).width
    }

    fn cap_height(&self, font: Font, size: f32) -> f32 {
        let f = self.face(primary(font));
        f.cap_height * size / f.units_per_em
    }
}
