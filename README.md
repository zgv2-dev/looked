# looked

A fast, custom-drawn file explorer for Windows, written in Rust on top of `windows-rs`.
No web tech, no Tauri, no native controls: the app draws every pixel itself.

## Status

Initial MVP. It has:

- a borderless window with its own caption buttons and resize borders
- a sidebar with places (Home, Desktop, Downloads, Documents, Pictures, Music) and drives with usage bars
- a breadcrumb bar with back, forward, up and refresh
- a virtualized file list with sortable columns (name, date modified, type, size), folders first and natural ordering
- selection with click, Ctrl+click, Shift+click, the keyboard and type-to-select
- a preview pane with shell thumbnails, image dimensions and file details
- a status bar showing item and selection counts and how long the folder listing took

### Keys

| Key | Action |
| --- | --- |
| Enter / double-click | Open the file or folder |
| Backspace, Alt+Left, mouse back | Back |
| Alt+Right, mouse forward | Forward |
| Alt+Up | Up one folder |
| F5 | Refresh |
| Ctrl+A | Select all |
| Ctrl+H | Show or hide hidden files |
| Ctrl+P | Show or hide the preview pane |
| Typing | Jump to the first matching name |

## How it works

- **Window**: `WS_POPUP | WS_THICKFRAME` with `WS_EX_NOREDIRECTIONBITMAP`; `WM_NCCALCSIZE` makes the whole
  window client area, and `WM_NCHITTEST` answers from the last frame's hit regions.
- **Rendering**: D3D11 (WARP fallback) → Direct2D device context → premultiplied composition swap chain,
  placed on the window by DirectComposition. Device loss rebuilds the pipeline on a 250 ms retry timer.
- **Scene**: each frame the UI emits an immediate-mode scene in DIPs (`src/scene.rs`): rectangles, paths, glows,
  glyph-run text, images and clips, plus hit regions. `src/win/render.rs` replays it with Direct2D.
- **Glass**: on Windows 11 22H2+ the window asks DWM for its acrylic system backdrop (`DWMWA_SYSTEMBACKDROP_TYPE`)
  and leaves its background partly transparent, so what's behind the window is blurred live. With transparency
  effects off, or on older Windows, it falls back to an opaque background.
- **Text**: Inter and JetBrains Mono are embedded (OFL), so Latin and Ukrainian Cyrillic always render the same.
  Our own single-line layout maps characters to glyphs and draws them with `DrawGlyphRun`; characters the
  embedded fonts lack fall back to system faces.
- **Engine**: folders are listed in one `FindFirstFileExW` pass (basic info, large fetch) on a worker thread.
  Thumbnails come from `IShellItemImageFactory` on an MTA worker. Results reach the UI through a merged wake
  (an atomic flag plus one posted message), drained once per frame.

Shell calls that can stall (thumbnails, opening files) run on their own STA threads, and a stuck thumbnail worker
is replaced after 2.5 s. Any UI-thread message that takes over 200 ms is logged to `%LOCALAPPDATA%\looked\looked.log`,
along with panics.

The code is split into `model` (pure logic, unit tested), `scene`, `ui` (state, layout, input; platform-free)
and `win` (Win32/COM).

## Building

Requires Windows 10 1703 or later and the Rust MSVC toolchain.

```powershell
cargo run --release
```

Tests run on any platform:

```sh
cargo test
# Renders the main window to target/preview.svg using the embedded fonts:
cargo test svg_preview -- --ignored
```

## Downloads

CI builds both an MSI installer and a portable zip on every push and pull request (see the workflow run's
artifacts). Pushing a `v*` tag publishes both to a GitHub release.

## Credits

Win32 techniques follow [Glint](https://github.com/shadijhade/glint) (MIT). Fonts: [Inter](https://rsms.me/inter/)
and [JetBrains Mono](https://www.jetbrains.com/lp/mono/), both under the SIL Open Font License (see `assets/fonts`).
