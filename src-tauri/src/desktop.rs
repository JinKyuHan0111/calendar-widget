//! 바탕화면 위젯 동작 (Windows 전용)
//!
//! - keep_on_bottom: 평소에는 항상 다른 창 뒤에 머무르게 한다.
//!   위젯을 클릭해 쓰는 동안(활성 상태)에만 앞으로 나오고, 다른 창을 클릭하면 다시 맨 뒤로 간다.
//!   (Tauri의 alwaysOnBottom만으로는 창이 활성화될 때 앞으로 올라오는 경우가 있음)
//! - set_pinned: 창의 소유자를 바탕화면(Progman)으로 지정해 Win+D에도 사라지지 않게 한다.

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};

    use tauri::WebviewWindow;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetWindowLongPtrW, SetWindowPos, GWLP_HWNDPARENT, HWND_BOTTOM,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WINDOWPOS, WM_ACTIVATE,
        WM_WINDOWPOSCHANGING,
    };

    const SUBCLASS_ID: usize = 0xCA1E;

    /// 위젯이 활성 상태(사용 중)인지. 활성 상태에서는 맨 뒤로 밀지 않는다.
    static ACTIVE: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn keep_bottom_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if msg == WM_ACTIVATE {
            let active = (wparam & 0xFFFF) != 0; // WA_INACTIVE == 0
            ACTIVE.store(active, Ordering::SeqCst);
            let insert_after = if active {
                std::ptr::null_mut() // HWND_TOP
            } else {
                HWND_BOTTOM
            };
            SetWindowPos(
                hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        } else if msg == WM_WINDOWPOSCHANGING && lparam != 0 && !ACTIVE.load(Ordering::SeqCst) {
            let pos = &mut *(lparam as *mut WINDOWPOS);
            pos.hwndInsertAfter = HWND_BOTTOM;
            pos.flags &= !SWP_NOZORDER;
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    /// HWND는 Send가 아니라서 스레드 사이로는 정수로 넘긴다.
    fn hwnd_value(window: &WebviewWindow) -> Result<isize, String> {
        let hwnd = window.hwnd().map_err(|e| e.to_string())?;
        Ok(hwnd.0 as isize)
    }

    fn push_to_bottom(hwnd: HWND) {
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn keep_on_bottom(window: &WebviewWindow) -> Result<(), String> {
        let raw = hwnd_value(window)?;
        window
            .run_on_main_thread(move || unsafe {
                let hwnd = raw as HWND;
                SetWindowSubclass(hwnd, Some(keep_bottom_proc), SUBCLASS_ID, 0);
                push_to_bottom(hwnd);
            })
            .map_err(|e| e.to_string())
    }

    pub fn set_pinned(window: &WebviewWindow, pinned: bool) -> Result<(), String> {
        let raw = hwnd_value(window)?;
        let class: Vec<u16> = "Progman\0".encode_utf16().collect();
        let owner = if pinned {
            let progman = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
            if progman.is_null() {
                return Err("바탕화면 창(Progman)을 찾지 못했습니다.".into());
            }
            progman as isize
        } else {
            0
        };
        window
            .run_on_main_thread(move || unsafe {
                let hwnd = raw as HWND;
                SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner);
                push_to_bottom(hwnd);
            })
            .map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
pub use imp::{keep_on_bottom, set_pinned};

#[cfg(not(windows))]
pub fn keep_on_bottom(_window: &tauri::WebviewWindow) -> Result<(), String> {
    Ok(())
}

#[cfg(not(windows))]
pub fn set_pinned(_window: &tauri::WebviewWindow, _pinned: bool) -> Result<(), String> {
    Ok(())
}
