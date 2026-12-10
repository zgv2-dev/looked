//! Preview worker: thumbnails from the shell (Windows' thumbnail cache and handlers) and
//! image dimensions through WIC, on an MTA thread so the UI never waits.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GENERIC_READ, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory, WICDecodeMetadataCacheOnDemand};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_RESIZETOFIT};
use windows::core::HSTRING;

use super::{Msg, Wake};
use crate::model::Kind;

pub struct Request {
    pub id: u64,
    pub path: String,
    pub kind: Kind,
}

/// Raw result that can cross threads; the UI wraps the pixels in an `Rc`.
pub struct Done {
    pub id: u64,
    pub pixels: Option<(u32, u32, Vec<u8>)>,
    pub dimensions: Option<(u32, u32)>,
}

const THUMB_PX: i32 = 512;

/// A request that has run this long is treated as stuck: its worker is abandoned and a fresh
/// one takes the next request, so one bad shell extension can't freeze previews for good.
const STUCK_AFTER: Duration = Duration::from_millis(2500);

/// Owns the current preview worker and replaces it when it gets stuck.
pub struct Previews {
    tx: Sender<Request>,
    busy: Arc<AtomicBool>,
    last_sent: Instant,
    results: Sender<Msg>,
    wake: Wake,
}

impl Previews {
    pub fn new(results: Sender<Msg>, wake: Wake) -> Self {
        let (tx, busy) = spawn(results.clone(), wake.clone());
        Self { tx, busy, last_sent: Instant::now(), results, wake }
    }

    pub fn request(&mut self, req: Request) {
        if self.busy.load(Ordering::Acquire) && self.last_sent.elapsed() > STUCK_AFTER {
            // Dropping the old sender lets the stuck thread exit once its call returns.
            let (tx, busy) = spawn(self.results.clone(), self.wake.clone());
            self.tx = tx;
            self.busy = busy;
        }
        self.last_sent = Instant::now();
        let _ = self.tx.send(req);
    }
}

fn spawn(results: Sender<Msg>, wake: Wake) -> (Sender<Request>, Arc<AtomicBool>) {
    let (tx, requests) = mpsc::channel::<Request>();
    let busy = Arc::new(AtomicBool::new(false));
    let busy_flag = busy.clone();
    std::thread::Builder::new()
        .name("looked-preview".into())
        .spawn(move || {
            // STA on purpose: apartment-threaded shell objects (thumbnail providers, folder
            // thumbnailers) must live on this thread. From an MTA thread COM would create them
            // in the process's main STA, which is the UI thread, and run their work there.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            }
            let wic: Option<IWICImagingFactory> = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
            run(&requests, &results, &wake, &busy_flag, wic.as_ref());
        })
        .expect("spawn preview thread");
    (tx, busy)
}

fn run(requests: &Receiver<Request>, results: &Sender<Msg>, wake: &Wake, busy: &AtomicBool, wic: Option<&IWICImagingFactory>) {
    while let Ok(mut req) = requests.recv() {
        // Only the latest selection matters: skip requests that were superseded.
        while let Ok(newer) = requests.try_recv() {
            req = newer;
        }
        busy.store(true, Ordering::Release);
        // Folder thumbnails make the shell enumerate the folder's contents, which is slow in
        // places like AppData; the pane shows a folder icon instead.
        let pixels = if req.kind == Kind::Folder { None } else { thumbnail(&req.path) };
        let dimensions = if req.kind == Kind::Image { wic.and_then(|f| image_size(f, &req.path)) } else { None };
        busy.store(false, Ordering::Release);
        if results.send(Msg::Preview(Done { id: req.id, pixels, dimensions })).is_err() {
            break;
        }
        wake.wake();
    }
}

fn thumbnail(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let hbmp = factory.GetImage(SIZE { cx: THUMB_PX, cy: THUMB_PX }, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK).ok()?;
        let out = bitmap_pixels(hbmp);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        out
    }
}

/// Copies a 32-bit HBITMAP into top-down premultiplied BGRA.
unsafe fn bitmap_pixels(hbmp: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(HGDIOBJ(hbmp.0), size_of::<BITMAP>() as i32, Some((&raw mut bm).cast())) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let hdc = GetDC(None);
        let lines = GetDIBits(hdc, hbmp, 0, h as u32, Some(buf.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, hdc);
        if lines == 0 {
            return None;
        }
        // Thumbnails of opaque images often come back with alpha all zero.
        if buf.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            buf.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        }
        Some((w as u32, h as u32, buf))
    }
}

fn image_size(factory: &IWICImagingFactory, path: &str) -> Option<(u32, u32)> {
    unsafe {
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h).ok()?;
        Some((w, h))
    }
}
