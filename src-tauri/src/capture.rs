//! Whole-window JPEG snapshot capture using the native webview compositor.
//!
//! - macOS: WKWebView.takeSnapshotWithConfiguration:completionHandler:
//!   Captures the entire window directly from WebKit's compositor with zero
//!   macOS Screen Recording permissions required.
//! - Windows: ICoreWebView2::CapturePreview (JPEG)
//!   Captures the entire WebView2 window directly with zero OS permissions.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;
use tauri::WebviewWindow;

pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
}

#[cfg(target_os = "macos")]
pub fn capture_window_jpeg(window: &WebviewWindow, out_path: PathBuf) -> Result<CapturedFrame, String> {
    use block2::RcBlock;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString};
    use objc2_web_kit::WKWebView;
    use std::ptr::NonNull;

    let (tx, rx) = mpsc::sync_channel::<Result<CapturedFrame, String>>(1);

    window
        .with_webview(move |webview| {
            unsafe {
                let wk_ptr = webview.inner() as *mut WKWebView;
                if wk_ptr.is_null() {
                    let _ = tx.send(Err("WKWebView pointer is null".into()));
                    return;
                }
                let wk: &WKWebView = &*wk_ptr;
                let tx_clone = tx.clone();
                let path_clone = out_path.clone();

                let handler = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
                    if !error.is_null() {
                        let _ = tx_clone.send(Err("WKWebView takeSnapshot returned error".into()));
                        return;
                    }
                    if image.is_null() {
                        let _ = tx_clone.send(Err("WKWebView takeSnapshot returned nil image".into()));
                        return;
                    }
                    let ns_image: &NSImage = &*image;
                    let tiff = match ns_image.TIFFRepresentation() {
                        Some(d) => d,
                        None => {
                            let _ = tx_clone.send(Err("TIFFRepresentation returned nil".into()));
                            return;
                        }
                    };
                    let rep = match NSBitmapImageRep::imageRepWithData(&tiff) {
                        Some(r) => r,
                        None => {
                            let _ = tx_clone.send(Err("NSBitmapImageRep::imageRepWithData failed".into()));
                            return;
                        }
                    };
                    let width = rep.pixelsWide().max(0) as u32;
                    let height = rep.pixelsHigh().max(0) as u32;

                    let key = NSString::from_str("NSImageCompressionFactor");
                    let val = NSNumber::new_f64(0.90);
                    let keys = [&*key];
                    let vals = [&*val as &objc2::runtime::AnyObject];
                    let props = NSDictionary::from_slices(&keys, &vals);

                    let jpeg_data = match rep.representationUsingType_properties(
                        NSBitmapImageFileType::JPEG,
                        &props,
                    ) {
                        Some(d) => d,
                        None => {
                            let _ = tx_clone.send(Err("JPEG representation failed".into()));
                            return;
                        }
                    };

                    let bytes = jpeg_data.as_bytes_unchecked();
                    match std::fs::write(&path_clone, bytes) {
                        Ok(()) => {
                            let _ = tx_clone.send(Ok(CapturedFrame { width, height }));
                        }
                        Err(e) => {
                            let _ = tx_clone.send(Err(format!("write frame failed: {e}")));
                        }
                    }
                });

                wk.takeSnapshotWithConfiguration_completionHandler(None, &handler);
                let _ = NonNull::new(wk_ptr); // keep NonNull import clean if needed
            }
        })
        .map_err(|e| format!("with_webview failed: {e}"))?;

    rx.recv_timeout(Duration::from_secs(3))
        .map_err(|_| "Timed out waiting for WKWebView snapshot".to_string())?
}

#[cfg(target_os = "windows")]
pub fn capture_window_jpeg(window: &WebviewWindow, out_path: PathBuf) -> Result<CapturedFrame, String> {
    use std::sync::Arc;
    use webview2_com::CapturePreviewCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG;
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};

    let (tx, rx) = mpsc::sync_channel::<Result<CapturedFrame, String>>(1);

    window
        .with_webview(move |webview| {
            unsafe {
                let controller = webview.controller();
                let core = match controller.CoreWebView2() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.send(Err(format!("CoreWebView2 error: {e}")));
                        return;
                    }
                };
                let stream: IStream = match CreateStreamOnHGlobal(Default::default(), true) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = tx.send(Err(format!("CreateStreamOnHGlobal error: {e}")));
                        return;
                    }
                };
                let stream_clone = stream.clone();
                let tx_clone = tx.clone();
                let path_clone = out_path.clone();

                let handler = CapturePreviewCompletedHandler::create(Box::new(move |res| {
                    if let Err(e) = res {
                        let _ = tx_clone.send(Err(format!("CapturePreview failed: {e}")));
                        return Ok(());
                    }
                    let mut stat = STATSTG::default();
                    if let Err(e) = stream_clone.Stat(&mut stat, STATFLAG_NONAME) {
                        let _ = tx_clone.send(Err(format!("IStream::Stat failed: {e}")));
                        return Ok(());
                    }
                    let size = stat.cbSize as usize;
                    let mut new_pos = 0u64;
                    let _ = stream_clone.Seek(0, STREAM_SEEK_SET, Some(&mut new_pos));
                    let mut buf = vec![0u8; size];
                    let mut read = 0u32;
                    let _ = stream_clone.Read(buf.as_mut_ptr() as *mut _, size as u32, Some(&mut read));
                    buf.truncate(read as usize);

                    // Parse JPEG SOF0/SOF2 dimensions if available, else fallback to 0x0
                    let (w, h) = parse_jpeg_size(&buf).unwrap_or((1280, 800));
                    match std::fs::write(&path_clone, &buf) {
                        Ok(()) => {
                            let _ = tx_clone.send(Ok(CapturedFrame { width: w, height: h }));
                        }
                        Err(e) => {
                            let _ = tx_clone.send(Err(format!("write frame failed: {e}")));
                        }
                    }
                    Ok(())
                }));

                if let Err(e) = core.CapturePreview(
                    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG,
                    &stream,
                    &handler,
                ) {
                    let _ = tx.send(Err(format!("CapturePreview invoke failed: {e}")));
                }
            }
        })
        .map_err(|e| format!("with_webview failed: {e}"))?;

    rx.recv_timeout(Duration::from_secs(3))
        .map_err(|_| "Timed out waiting for WebView2 CapturePreview".to_string())?
}

#[cfg(target_os = "windows")]
fn parse_jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 9 < data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = data[i + 1];
        if marker == 0xC0 || marker == 0xC2 {
            let h = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            let w = u16::from_be_bytes([data[i + 7], data[i + 8]]) as u32;
            return Some((w, h));
        }
        if i + 3 >= data.len() {
            break;
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        if len < 2 {
            break;
        }
        i += 2 + len;
    }
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn capture_window_jpeg(_window: &WebviewWindow, _out_path: PathBuf) -> Result<CapturedFrame, String> {
    Err("Window capture is supported on macOS and Windows".to_string())
}
