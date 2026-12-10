//! Pure logic: entries, sorting, formatting, selection and paths. No Win32 here, so it is
//! unit-testable on any platform.

use std::cmp::Ordering;

/// A local wall-clock time, already converted from FILETIME by the platform layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

impl LocalTime {
    /// Days since 1970-01-01 (proleptic Gregorian), used for "Today"/"Yesterday".
    pub fn day_number(&self) -> i64 {
        let (y, m, d) = (i64::from(self.year), i64::from(self.month), i64::from(self.day));
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Raw FILETIME ticks, for exact sorting.
    pub modified_ticks: u64,
    pub modified: LocalTime,
    pub created: LocalTime,
    pub hidden: bool,
    pub system: bool,
    pub readonly: bool,
    pub kind: Kind,
    pub type_label: String,
}

impl Entry {
    pub fn new(name: String, is_dir: bool) -> Self {
        let kind = Kind::of(&name, is_dir);
        let type_label = type_label(&name, is_dir);
        Self {
            name,
            is_dir,
            size: 0,
            modified_ticks: 0,
            modified: LocalTime::default(),
            created: LocalTime::default(),
            hidden: false,
            system: false,
            readonly: false,
            kind,
            type_label,
        }
    }
}

/// Coarse category, used for icons and the folder summary chips.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Code,
    Document,
    Archive,
    Executable,
    Other,
}

impl Kind {
    pub fn of(name: &str, is_dir: bool) -> Self {
        if is_dir {
            return Self::Folder;
        }
        let Some(ext) = extension(name) else { return Self::Other };
        match ext.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "heic" | "avif" | "svg" => Self::Image,
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" => Self::Video,
            "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" => Self::Audio,
            "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "c" | "h" | "cpp" | "hpp" | "cs" | "py" | "go" | "java" | "kt" | "swift"
            | "toml" | "json" | "yaml" | "yml" | "xml" | "html" | "css" | "sh" | "ps1" | "lock" => Self::Code,
            "md" | "txt" | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "rtf" | "csv" => Self::Document,
            "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "zst" | "cab" | "iso" => Self::Archive,
            "exe" | "msi" | "bat" | "cmd" | "com" | "dll" => Self::Executable,
            _ => Self::Other,
        }
    }
}

/// Extension without the dot. Dotfiles such as `.gitignore` count as their own extension,
/// which matches how Explorer labels them ("GITIGNORE file").
pub fn extension(name: &str) -> Option<&str> {
    let dot = name.rfind('.')?;
    let ext = &name[dot + 1..];
    (!ext.is_empty()).then_some(ext)
}

pub fn type_label(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "Folder".into();
    }
    let Some(ext) = extension(name) else { return "File".into() };
    let known = match ext.to_ascii_lowercase().as_str() {
        "png" => "PNG image",
        "jpg" | "jpeg" => "JPEG image",
        "gif" => "GIF image",
        "webp" => "WebP image",
        "svg" => "SVG image",
        "bmp" => "Bitmap image",
        "ico" => "Icon",
        "rs" => "Rust source",
        "ts" | "tsx" => "TypeScript source",
        "js" | "mjs" | "jsx" => "JavaScript source",
        "md" => "Markdown",
        "txt" => "Text document",
        "pdf" => "PDF document",
        "doc" | "docx" => "Word document",
        "xls" | "xlsx" => "Excel workbook",
        "ppt" | "pptx" => "PowerPoint deck",
        "zip" => "ZIP archive",
        "7z" => "7-Zip archive",
        "rar" => "RAR archive",
        "exe" => "Application",
        "msi" => "Windows installer",
        "dll" => "Library",
        "lnk" => "Shortcut",
        "mp4" => "MP4 video",
        "mkv" => "MKV video",
        "mp3" => "MP3 audio",
        "flac" => "FLAC audio",
        "json" => "JSON file",
        _ => return format!("{} file", ext.to_uppercase()),
    };
    known.into()
}

/// Sizes the way the mockups show them: `214 B`, `2.4 KB`, `86.4 MB`, `4.21 GB`.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let decimals = match value {
        v if v >= 100.0 => 0,
        v if v < 10.0 && unit >= 1 => 2,
        _ => 1,
    };
    let text = format!("{value:.decimals$}");
    format!("{text} {}", UNITS[unit])
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "Today, 13:10", "Yesterday, 18:42" or "8 Dec 2026".
pub fn format_date(t: LocalTime, today: LocalTime) -> String {
    if t.year == 0 {
        return String::new();
    }
    let delta = today.day_number() - t.day_number();
    match delta {
        0 => format!("Today, {:02}:{:02}", t.hour, t.minute),
        1 => format!("Yesterday, {:02}:{:02}", t.hour, t.minute),
        _ => format!("{} {} {}", t.day, MONTHS[usize::from(t.month.clamp(1, 12)) - 1], t.year),
    }
}

/// Full timestamp for the preview pane.
pub fn format_date_long(t: LocalTime, today: LocalTime) -> String {
    if t.year == 0 {
        return "—".into();
    }
    let delta = today.day_number() - t.day_number();
    match delta {
        0 | 1 => format_date(t, today),
        _ => format!("{} {} {}, {:02}:{:02}", t.day, MONTHS[usize::from(t.month.clamp(1, 12)) - 1], t.year, t.hour, t.minute),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Modified,
    Type,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: Column,
    pub ascending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self { column: Column::Name, ascending: true }
    }
}

/// Natural, case-insensitive compare: `file2` sorts before `file10`, like Explorer.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Folders always come first; the chosen column decides within each group.
pub fn sort_entries(entries: &mut [Entry], sort: Sort) {
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let ord = match sort.column {
                Column::Name => natural_cmp(&a.name, &b.name),
                Column::Modified => a.modified_ticks.cmp(&b.modified_ticks),
                Column::Type => natural_cmp(&a.type_label, &b.type_label),
                Column::Size => a.size.cmp(&b.size),
            }
            .then_with(|| natural_cmp(&a.name, &b.name));
            if sort.ascending { ord } else { ord.reverse() }
        })
    });
}

/// Multi-selection over a list of `len` rows, with an anchor for Shift ranges and a focus row
/// for the keyboard.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    selected: Vec<bool>,
    pub anchor: Option<usize>,
    pub focus: Option<usize>,
}

impl Selection {
    pub fn reset(&mut self, len: usize) {
        self.selected = vec![false; len];
        self.anchor = None;
        self.focus = None;
    }

    pub fn is_selected(&self, i: usize) -> bool {
        self.selected.get(i).copied().unwrap_or(false)
    }

    pub fn count(&self) -> usize {
        self.selected.iter().filter(|s| **s).count()
    }

    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.selected.iter().enumerate().filter_map(|(i, s)| s.then_some(i))
    }

    pub fn single(&self) -> Option<usize> {
        let mut it = self.indices();
        let first = it.next()?;
        it.next().is_none().then_some(first)
    }

    pub fn clear(&mut self) {
        self.selected.iter_mut().for_each(|s| *s = false);
    }

    pub fn select_all(&mut self) {
        self.selected.iter_mut().for_each(|s| *s = true);
    }

    /// A click (or arrow key) on row `i`, with Ctrl / Shift modifiers.
    pub fn click(&mut self, i: usize, ctrl: bool, shift: bool) {
        if i >= self.selected.len() {
            return;
        }
        match (ctrl, shift) {
            (_, true) => {
                let anchor = self.anchor.unwrap_or(i);
                if !ctrl {
                    self.clear();
                }
                let (lo, hi) = if anchor <= i { (anchor, i) } else { (i, anchor) };
                self.selected[lo..=hi].iter_mut().for_each(|s| *s = true);
                self.anchor = Some(anchor);
            }
            (true, false) => {
                self.selected[i] = !self.selected[i];
                self.anchor = Some(i);
            }
            (false, false) => {
                self.clear();
                self.selected[i] = true;
                self.anchor = Some(i);
            }
        }
        self.focus = Some(i);
    }
}

/// Splits a Windows path into breadcrumb segments with the full path of each:
/// `C:\Users\Dev` → `[("C:", "C:\"), ("Users", "C:\Users"), ("Dev", "C:\Users\Dev")]`.
pub fn breadcrumbs(path: &str) -> Vec<(String, String)> {
    let path = path.trim_end_matches('\\');
    let mut out = Vec::new();
    let (root, rest) = if let Some(unc) = path.strip_prefix(r"\\") {
        // \\server\share\rest
        let mut parts = unc.splitn(3, '\\');
        let server = parts.next().unwrap_or_default();
        let share = parts.next().unwrap_or_default();
        let root = format!(r"\\{server}\{share}");
        (root, parts.next().unwrap_or_default().to_string())
    } else {
        match path.split_once('\\') {
            Some((drive, rest)) => (drive.to_string(), rest.to_string()),
            None => (path.to_string(), String::new()),
        }
    };
    if root.is_empty() {
        return out;
    }
    let root_full = if root.starts_with(r"\\") { root.clone() } else { format!("{root}\\") };
    out.push((root.clone(), root_full));
    let mut acc = root;
    for part in rest.split('\\').filter(|p| !p.is_empty()) {
        acc = format!("{acc}\\{part}");
        out.push((part.to_string(), acc.clone()));
    }
    out
}

/// Parent folder, or `None` at a drive root.
pub fn parent(path: &str) -> Option<String> {
    let crumbs = breadcrumbs(path);
    (crumbs.len() >= 2).then(|| crumbs[crumbs.len() - 2].1.clone())
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('\\') { format!("{dir}{name}") } else { format!("{dir}\\{name}") }
}

/// Last path segment for titles ("looked", or "C:" for a drive root).
pub fn display_name(path: &str) -> String {
    breadcrumbs(path).last().map(|(n, _)| n.clone()).unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(year: u16, month: u8, day: u8, hour: u8, minute: u8) -> LocalTime {
        LocalTime { year, month, day, hour, minute }
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(214), "214 B");
        assert_eq!(format_size(2458), "2.4 KB");
        assert_eq!(format_size(90_596_966), "86.4 MB");
        assert_eq!(format_size(1_929_379), "1.84 MB");
        assert_eq!(format_size(4_520_000_000), "4.21 GB");
        assert_eq!(format_size(659_456), "644 KB");
        assert_eq!(format_size(327_155_712), "312 MB");
    }

    #[test]
    fn dates() {
        let today = t(2026, 12, 10, 14, 0);
        assert_eq!(format_date(t(2026, 12, 10, 13, 10), today), "Today, 13:10");
        assert_eq!(format_date(t(2026, 12, 9, 18, 42), today), "Yesterday, 18:42");
        assert_eq!(format_date(t(2026, 12, 8, 1, 0), today), "8 Dec 2026");
        // Across a year boundary.
        assert_eq!(format_date(t(2026, 12, 31, 9, 5), t(2027, 1, 1, 0, 0)), "Yesterday, 09:05");
        assert_eq!(format_date(LocalTime::default(), today), "");
    }

    #[test]
    fn labels() {
        assert_eq!(type_label("Cargo.toml", false), "TOML file");
        assert_eq!(type_label(".gitignore", false), "GITIGNORE file");
        assert_eq!(type_label("LICENSE", false), "File");
        assert_eq!(type_label("Звіт_2026.docx", false), "Word document");
        assert_eq!(type_label("src", true), "Folder");
        assert_eq!(Kind::of("hero.PNG", false), Kind::Image);
    }

    #[test]
    fn natural_order() {
        let mut names = vec!["file10", "File2", "file1", "Фото", "apple"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["apple", "file1", "File2", "file10", "Фото"]);
    }

    #[test]
    fn folders_first_then_column() {
        let mut a = Entry::new("b.txt".into(), false);
        a.size = 10;
        let mut b = Entry::new("a.txt".into(), false);
        b.size = 20;
        let c = Entry::new("zdir".into(), true);
        let mut v = vec![a, b, c];
        sort_entries(&mut v, Sort { column: Column::Size, ascending: false });
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["zdir", "a.txt", "b.txt"]);
    }

    #[test]
    fn selection() {
        let mut s = Selection::default();
        s.reset(10);
        s.click(2, false, false);
        s.click(5, false, true);
        assert_eq!(s.indices().collect::<Vec<_>>(), [2, 3, 4, 5]);
        s.click(8, true, false);
        assert_eq!(s.count(), 5);
        s.click(3, false, false);
        assert_eq!(s.single(), Some(3));
        s.click(1, false, true);
        assert_eq!(s.indices().collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn paths() {
        let c = breadcrumbs(r"C:\Users\Dev\Projects\looked");
        assert_eq!(c.len(), 5);
        assert_eq!(c[0], ("C:".into(), r"C:\".into()));
        assert_eq!(c[4].1, r"C:\Users\Dev\Projects\looked");
        assert_eq!(breadcrumbs(r"C:\").len(), 1);
        assert_eq!(parent(r"C:\Users"), Some(r"C:\".into()));
        assert_eq!(parent(r"C:\"), None);
        assert_eq!(join(r"C:\", "Users"), r"C:\Users");
        assert_eq!(join(r"C:\Users", "Dev"), r"C:\Users\Dev");
        let unc = breadcrumbs(r"\\nas\media\Фото 2026");
        assert_eq!(unc[0].0, r"\\nas\media");
        assert_eq!(unc[1].1, r"\\nas\media\Фото 2026");
        assert_eq!(display_name(r"C:\Users\Dev\"), "Dev");
    }
}
