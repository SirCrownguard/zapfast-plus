use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsIconic, IsWindowVisible, SendMessageW, WM_NCACTIVATE,
};

/// Gives the window of `frame` any focus that it or the app missed on opening.
/// Cheap to call every frame.
pub fn restore(frame: &eframe::Frame) {
    if let Ok(handle) = frame.window_handle()
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
    {
        let window = HWND(handle.hwnd.get() as *mut _);
        restore_window(window);
        if let Some(app) = frame.winit_window() {
            // SAFETY: only reads which window is in front.
            report_active(window, unsafe { GetForegroundWindow() }, app.has_focus());
        }
    }
}

/// Never activates `window` or takes the focus from another one. A minimized
/// window has no focus to miss: Windows gives it back on restoring.
fn restore_window(window: HWND) {
    // SAFETY: these only read the window and this thread's own focus, and a
    // window that is not this thread's active one is left alone.
    unsafe {
        if GetActiveWindow() == window
            && GetFocus().is_invalid()
            && IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
        {
            let _ = SetFocus(Some(window));
        }
    }
}

/// Windows activates a window opened behind other apps as inactive, and the
/// app keeps that after it comes to the front: no caret, nothing marked read.
fn report_active(window: HWND, foreground: HWND, app_focused: bool) {
    // SAFETY: the window belongs to this thread.
    unsafe {
        if !app_focused && foreground == window && GetFocus() == window {
            log::info!("the window in front was inactive to the app; activating it");
            SendMessageW(window, WM_NCACTIVATE, Some(WPARAM(1)), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use windows::Win32::Foundation::{GENERIC_ALL, LPARAM, LRESULT};
    use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
    use windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_SHOW, SW_SHOWMAXIMIZED, ShowWindow, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{PCWSTR, w};

    /// Moves this test's thread to a desktop that is never shown: on the real
    /// one its windows would flash up and take the keyboard from whoever is
    /// using the computer.
    fn leave_the_visible_desktop(name: PCWSTR) {
        // SAFETY: the thread has no windows yet. The desktop closes with the
        // process.
        unsafe {
            let desktop =
                CreateDesktopW(name, None, None, Default::default(), GENERIC_ALL.0, None).unwrap();
            SetThreadDesktop(desktop).unwrap();
        }
    }

    fn window() -> HWND {
        // SAFETY: a plain window of a system class, destroyed by the test.
        unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("focus test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        }
    }

    /// Leaves `window` as opening maximized can: active, with nothing focused.
    /// Whether hiding a window takes its focus depends on the desktop, so this
    /// drops it by hand.
    fn lose_the_focus(window: HWND) {
        // SAFETY: the window belongs to this thread.
        unsafe {
            let _ = SetActiveWindow(window);
            let _ = SetFocus(None);
            assert_eq!(GetActiveWindow(), window, "the window is active");
            assert!(GetFocus().is_invalid(), "and nothing has the focus");
        }
    }

    #[test]
    fn an_active_window_without_the_keyboard_focus_gets_it() {
        // A thread of its own: the test runner's may go on to run other tests.
        std::thread::spawn(|| {
            leave_the_visible_desktop(w!("zapfast-focus-test"));
            let main = window();
            // SAFETY: the windows belong to this thread and outlive every use.
            unsafe {
                let _ = ShowWindow(main, SW_SHOWMAXIMIZED);
                lose_the_focus(main);
                restore_window(main);
                assert_eq!(GetFocus(), main);

                // The pop-out call window keeps the keyboard while in front.
                let popout = window();
                let _ = ShowWindow(popout, SW_SHOW);
                let _ = SetFocus(Some(popout));
                restore_window(main);
                assert_eq!(GetFocus(), popout);

                // Nor does the main window take it while it is not active.
                lose_the_focus(popout);
                restore_window(main);
                assert!(GetFocus().is_invalid());

                DestroyWindow(popout).unwrap();
                DestroyWindow(main).unwrap();
            }
        })
        .join()
        .unwrap();
    }

    /// Keeps what the window was last told, as the window library does.
    unsafe extern "system" fn record(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        active: usize,
    ) -> LRESULT {
        // SAFETY: `active` outlives the window, on the same thread.
        unsafe {
            if message == WM_NCACTIVATE {
                (*(active as *const Cell<bool>)).set(wparam.0 != 0);
            }
            DefSubclassProc(window, message, wparam, lparam)
        }
    }

    #[test]
    fn a_window_in_front_that_the_app_thinks_inactive_is_told_again() {
        std::thread::spawn(|| {
            leave_the_visible_desktop(w!("zapfast-active-test"));
            let main = window();
            let active = Cell::new(false);
            // SAFETY: the window belongs to this thread and `active` outlives it.
            unsafe {
                let state = &raw const active as usize;
                assert!(SetWindowSubclass(main, Some(record), 1, state).as_bool());
                let _ = ShowWindow(main, SW_SHOWMAXIMIZED);
                let _ = SetFocus(Some(main));
                // As Windows activates a window opened behind other apps.
                SendMessageW(main, WM_NCACTIVATE, Some(WPARAM(0)), None);

                // Not while another window is in front.
                report_active(main, HWND::default(), false);
                assert!(!active.get());

                // Nor while the app already has it as focused.
                report_active(main, main, true);
                assert!(!active.get());

                // Nor without the keyboard.
                let _ = SetFocus(None);
                report_active(main, main, false);
                assert!(!active.get());

                let _ = SetFocus(Some(main));
                SendMessageW(main, WM_NCACTIVATE, Some(WPARAM(0)), None);
                report_active(main, main, false);
                assert!(active.get());

                DestroyWindow(main).unwrap();
            }
        })
        .join()
        .unwrap();
    }
}
