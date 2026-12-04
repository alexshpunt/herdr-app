//! Win32 helpers shared by native browser and app views.
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_DIFF},
};

/// Cut `holes` (`[x, y, width, height]`, relative to the window) out of a
/// child window of `width` x `height` device pixels, or show all of it again.
/// Children of the window are clipped by the same region.
pub fn set_holes(hwnd: HWND, width: i32, height: i32, holes: &[[i32; 4]]) {
    unsafe {
        if holes.is_empty() {
            SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
            return;
        }
        let region = CreateRectRgn(0, 0, width, height);
        for &[x, y, w, h] in holes {
            let hole = CreateRectRgn(x, y, x + w, y + h);
            CombineRgn(region, region, hole, RGN_DIFF);
            DeleteObject(hole);
        }
        // The window owns the region from here on.
        if SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
        }
    }
}
