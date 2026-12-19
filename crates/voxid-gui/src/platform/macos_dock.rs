//! macOS Dock icon rendering and CoreGraphics owned buffer bridge (ADR 0178, ADR 0186).

#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGDataProviderCreateWithData(
        info: *mut core::ffi::c_void,
        data: *const core::ffi::c_void,
        size: usize,
        release_data: Option<
            unsafe extern "C" fn(*mut core::ffi::c_void, *const core::ffi::c_void, usize),
        >,
    ) -> *mut core::ffi::c_void;
    fn CGDataProviderRelease(provider: *mut core::ffi::c_void);
}

#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
unsafe extern "C" fn release_cg_data_box<T>(
    info: *mut core::ffi::c_void,
    _data: *const core::ffi::c_void,
    _size: usize,
) {
    if !info.is_null() {
        // SAFETY: `info` came from `Box::into_raw(Box::new(data))` in
        // `create_owned_cg_data_provider::<T>` and CoreGraphics calls this once on release.
        unsafe {
            drop(Box::from_raw(info.cast::<T>()));
        }
    }
}

#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
fn create_owned_cg_data_provider<T: AsRef<[u8]>>(data: T) -> *mut core::ffi::c_void {
    let boxed = Box::new(data);
    let slice = (*boxed).as_ref();
    let data_ptr = slice.as_ptr().cast::<core::ffi::c_void>();
    let len = slice.len();
    let info = Box::into_raw(boxed);
    // SAFETY: `data_ptr` lives in the heap allocation owned by `boxed` until
    // `release_cg_data_box::<T>` runs (or immediately below if creation returns null).
    let provider = unsafe {
        CGDataProviderCreateWithData(
            info.cast::<core::ffi::c_void>(),
            data_ptr,
            len,
            Some(release_cg_data_box::<T>),
        )
    };
    if provider.is_null() {
        unsafe {
            drop(Box::from_raw(info));
        }
    }
    provider
}

#[cfg(feature = "native-window")]
pub fn set_macos_dock_icon() {
    use std::{
        ffi::{c_char, c_void},
        ptr,
    };

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGImageCreate(
            width: usize,
            height: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
            provider: *mut c_void,
            decode: *const f64,
            should_interpolate: bool,
            intent: i32,
        ) -> *mut c_void;
        fn CGImageRelease(image: *mut c_void);
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSSize {
        width: f64,
        height: f64,
    }

    const SIZE: usize = 128;
    let mut rgba = vec![0_u8; SIZE * SIZE * 4];
    let scale = SIZE as f32 / 64.0;
    let rx = 14.0 * scale;
    let margin = 4.0 * scale;
    let inner = SIZE as f32 - margin;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let in_rect = px >= margin && px <= inner && py >= margin && py <= inner;
            if !in_rect {
                continue;
            }
            let cx = if px < margin + rx {
                Some(margin + rx)
            } else if px > inner - rx {
                Some(inner - rx)
            } else {
                None
            };
            let cy = if py < margin + rx {
                Some(margin + rx)
            } else if py > inner - rx {
                Some(inner - rx)
            } else {
                None
            };
            if let (Some(cx), Some(cy)) = (cx, cy) {
                let dx = px - cx;
                let dy = py - cy;
                if dx * dx + dy * dy > rx * rx {
                    continue;
                }
            }
            let idx = (y * SIZE + x) * 4;
            rgba[idx] = 0x09;
            rgba[idx + 1] = 0x0D;
            rgba[idx + 2] = 0x16;
            rgba[idx + 3] = 0xFF;
        }
    }

    const SEGMENTS: [((f32, f32), (f32, f32)); 4] = [
        ((14.0, 18.0), (24.0, 46.0)),
        ((24.0, 46.0), (34.0, 18.0)),
        ((34.0, 18.0), (50.0, 46.0)),
        ((50.0, 18.0), (34.0, 46.0)),
    ];
    let half_stroke = 2.25 * scale;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let mut min_dist = f32::MAX;
            for ((x0, y0), (x1, y1)) in SEGMENTS {
                let ax = x0 * scale;
                let ay = y0 * scale;
                let bx = x1 * scale;
                let by = y1 * scale;
                let vx = bx - ax;
                let vy = by - ay;
                let len_sq = vx * vx + vy * vy;
                let t = (((px - ax) * vx + (py - ay) * vy) / len_sq).clamp(0.0, 1.0);
                let dx = px - (ax + t * vx);
                let dy = py - (ay + t * vy);
                min_dist = min_dist.min((dx * dx + dy * dy).sqrt());
            }
            let alpha = (half_stroke + 0.75 - min_dist).clamp(0.0, 1.0);
            if alpha > 0.0 {
                let ux = px / scale;
                let uy = py / scale;
                let t = (((ux - 12.0) * 40.0 + (uy - 16.0) * 32.0) / 2624.0).clamp(0.0, 1.0);
                let (c0, c1, s) = if t < 0.5 {
                    (
                        (0xF4_u8, 0x72_u8, 0xB6_u8),
                        (0x81_u8, 0x8C_u8, 0xF8_u8),
                        t * 2.0,
                    )
                } else {
                    (
                        (0x81_u8, 0x8C_u8, 0xF8_u8),
                        (0x38_u8, 0xBD_u8, 0xF8_u8),
                        (t - 0.5) * 2.0,
                    )
                };
                let r = c0.0 as f32 + (c1.0 as f32 - c0.0 as f32) * s;
                let g = c0.1 as f32 + (c1.1 as f32 - c0.1 as f32) * s;
                let b = c0.2 as f32 + (c1.2 as f32 - c0.2 as f32) * s;
                let idx = (y * SIZE + x) * 4;
                rgba[idx] = (rgba[idx] as f32 * (1.0 - alpha) + r * alpha).round() as u8;
                rgba[idx + 1] = (rgba[idx + 1] as f32 * (1.0 - alpha) + g * alpha).round() as u8;
                rgba[idx + 2] = (rgba[idx + 2] as f32 * (1.0 - alpha) + b * alpha).round() as u8;
                rgba[idx + 3] = 0xFF;
            }
        }
    }

    unsafe {
        let space = CGColorSpaceCreateDeviceRGB();
        let provider = create_owned_cg_data_provider(rgba);
        if provider.is_null() {
            CGColorSpaceRelease(space);
            return;
        }
        // kCGBitmapByteOrderDefault (0) | kCGImageAlphaLast (3)
        let cg_image = CGImageCreate(
            SIZE,
            SIZE,
            8,
            32,
            SIZE * 4,
            space,
            3,
            provider,
            ptr::null(),
            true,
            0,
        );
        if !cg_image.is_null() {
            let ns_image_cls = objc_getClass(c"NSImage".as_ptr());
            let alloc_sel = sel_registerName(c"alloc".as_ptr());
            let init_sel = sel_registerName(c"initWithCGImage:size:".as_ptr());
            let ns_app_cls = objc_getClass(c"NSApplication".as_ptr());
            let shared_sel = sel_registerName(c"sharedApplication".as_ptr());
            let set_icon_sel = sel_registerName(c"setApplicationIconImage:".as_ptr());
            let release_sel = sel_registerName(c"release".as_ptr());

            let msg_send_0: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_send_init: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
                NSSize,
            ) -> *mut c_void = std::mem::transmute(objc_msgSend as *const ());
            let msg_send_1: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
                std::mem::transmute(objc_msgSend as *const ());

            let alloc_img = msg_send_0(ns_image_cls, alloc_sel);
            let ns_img = msg_send_init(
                alloc_img,
                init_sel,
                cg_image,
                NSSize {
                    width: SIZE as f64,
                    height: SIZE as f64,
                },
            );
            let app = msg_send_0(ns_app_cls, shared_sel);
            if !app.is_null() && !ns_img.is_null() {
                msg_send_1(app, set_icon_sel, ns_img);
                msg_send_0(ns_img, release_sel);
            }
            CGImageRelease(cg_image);
        }
        CGDataProviderRelease(provider);
        CGColorSpaceRelease(space);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct TrackedBuf {
        bytes: Vec<u8>,
        drops: Arc<AtomicUsize>,
    }

    impl AsRef<[u8]> for TrackedBuf {
        fn as_ref(&self) -> &[u8] {
            &self.bytes
        }
    }

    impl Drop for TrackedBuf {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn adr0186_i5_a3_dock_icon_data_provider_releases_buffer_on_release() {
        let drops = Arc::new(AtomicUsize::new(0));
        let buf = TrackedBuf {
            bytes: vec![0x42_u8; 64],
            drops: Arc::clone(&drops),
        };
        let provider = create_owned_cg_data_provider(buf);
        assert!(!provider.is_null(), "CGDataProvider must be created");
        assert_eq!(
            drops.load(Ordering::SeqCst),
            0,
            "buffer must stay alive until CGDataProviderRelease"
        );
        unsafe { CGDataProviderRelease(provider) };
        assert_eq!(
            drops.load(Ordering::SeqCst),
            1,
            "buffer must be dropped exactly once on CGDataProviderRelease"
        );
    }
}
