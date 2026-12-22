//! Keeps a window at its minimum size unless it is maximized.
//!
//! GPUI can only turn off resizing and maximizing together, so on Windows the window keeps its resizable frame
//! and the messages that would resize it are filtered here. Elsewhere the window only has a minimum size.

use gpui::Window;

#[cfg(not(windows))]
pub fn keep_size(_window: &Window) {}

#[cfg(windows)]
pub fn keep_size(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{Foundation::HWND, UI::Shell::SetWindowSubclass};

    let handle = match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => HWND(handle.hwnd.get() as *mut _),
        Ok(_) => return,
        Err(err) => {
            log::warn!("Unable to fix the window size, no window handle: {err}");
            return;
        },
    };

    // SAFETY: the handle belongs to a live window of this thread, `filter` removes itself with the window
    if !unsafe { SetWindowSubclass(handle, Some(windows_impl::filter), windows_impl::SUBCLASS_ID, 0) }.as_bool() {
        log::warn!("Unable to fix the window size");
    }
}

#[cfg(windows)]
mod windows_impl {
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass},
            WindowsAndMessaging::*,
        },
    };

    pub const SUBCLASS_ID: usize = 1;

    /// Rounding when moving between screens with a different scale
    const TOLERANCE: i32 = 2;

    pub unsafe extern "system" fn filter(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        // SAFETY: called by Windows with a valid window, and `lparam` points to what the message says
        unsafe {
            match message {
                WM_NCHITTEST => {
                    let hit = DefSubclassProc(window, message, wparam, lparam);
                    LRESULT(without_resize_edges(hit.0 as u32).map_or(hit.0, |hit| hit as isize))
                },
                // "Size" in the window menu. The low four bits are used by Windows.
                WM_SYSCOMMAND if wparam.0 as u32 & 0xFFF0 == SC_SIZE => LRESULT(0),
                WM_WINDOWPOSCHANGING => {
                    let position = &mut *(lparam.0 as *mut WINDOWPOS);
                    let resizes = !position.flags.contains(SWP_NOSIZE);
                    if resizes && !IsZoomed(window).as_bool() && !IsIconic(window).as_bool() {
                        let mut info = MINMAXINFO::default();
                        DefSubclassProc(
                            window,
                            WM_GETMINMAXINFO,
                            WPARAM(0),
                            LPARAM(&mut info as *mut MINMAXINFO as isize),
                        );
                        let size = info.ptMinTrackSize;
                        if (position.cx - size.x).abs() > TOLERANCE || (position.cy - size.y).abs() > TOLERANCE {
                            // Snapping to a part of the screen: the window stays where it is
                            position.cx = size.x;
                            position.cy = size.y;
                            position.flags |= SWP_NOMOVE;
                        }
                    }
                    DefSubclassProc(window, message, wparam, lparam)
                },
                WM_NCDESTROY => {
                    let _ = RemoveWindowSubclass(window, Some(filter), SUBCLASS_ID);
                    DefSubclassProc(window, message, wparam, lparam)
                },
                _ => DefSubclassProc(window, message, wparam, lparam),
            }
        }
    }

    /// What to report instead of an edge that resizes the window. The top one still moves it, like the title bar.
    fn without_resize_edges(hit: u32) -> Option<u32> {
        match hit {
            HTTOP | HTTOPLEFT | HTTOPRIGHT => Some(HTCAPTION),
            HTLEFT | HTRIGHT | HTBOTTOM | HTBOTTOMLEFT | HTBOTTOMRIGHT => Some(HTBORDER),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn edges_do_not_resize() {
            for hit in HTLEFT..=HTBOTTOMRIGHT {
                assert!(matches!(without_resize_edges(hit), Some(HTCAPTION | HTBORDER)));
            }
            for hit in [HTCLIENT, HTCAPTION, HTMAXBUTTON, HTMINBUTTON, HTCLOSE] {
                assert_eq!(without_resize_edges(hit), None);
            }
        }
    }
}
