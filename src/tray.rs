use crate::ipc::{UserEvent, WindowCommand};
use tao::event_loop::EventLoopProxy;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    const WM_APP: u32 = 0x8000;
    const WM_TRAYICON: u32 = WM_APP + 1;
    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_NULL: u32 = 0x0000;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_CONTEXTMENU: u32 = 0x007B;

    const NIM_ADD: u32 = 0x0000_0000;
    const NIM_DELETE: u32 = 0x0000_0002;
    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;

    const IMAGE_ICON: u32 = 1;
    const LR_DEFAULTCOLOR: u32 = 0x0000;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;

    const MF_STRING: u32 = 0x0000;
    const MF_SEPARATOR: u32 = 0x0800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_RETURNCMD: u32 = 0x0100;
    const TPM_NONOTIFY: u32 = 0x0080;

    const MENU_OPEN: usize = 1001;
    const MENU_QUIT: usize = 1002;
    const TRAY_UID: u32 = 1;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        lprivate: u32,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: isize,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        hwnd: isize,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: isize,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u8; 16],
        h_balloon_icon: isize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(wc: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: isize,
            menu: isize,
            instance: isize,
            param: *mut c_void,
        ) -> isize;
        fn DestroyWindow(hwnd: isize) -> i32;
        fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostQuitMessage(code: i32);
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn LoadImageW(
            hinst: isize,
            name: *const u16,
            img_type: u32,
            cx: i32,
            cy: i32,
            fu_load: u32,
        ) -> isize;
        fn DestroyIcon(hicon: isize) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn CreatePopupMenu() -> isize;
        fn AppendMenuW(hmenu: isize, flags: u32, id: usize, text: *const u16) -> i32;
        fn SetMenuDefaultItem(hmenu: isize, item: u32, by_pos: u32) -> i32;
        fn TrackPopupMenu(
            hmenu: isize,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            hwnd: isize,
            rect: *const c_void,
        ) -> i32;
        fn DestroyMenu(hmenu: isize) -> i32;
        fn GetCursorPos(pt: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, new_long: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> i32;
    }

    const GWLP_USERDATA: i32 = -21;

    struct TrayState {
        proxy: EventLoopProxy<UserEvent>,
        hicon: isize,
        wm_taskbar_created: u32,
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn build_nid(hwnd: isize, hicon: isize) -> NotifyIconDataW {
        let mut tip = [0u16; 128];
        for (i, ch) in "Antigravity Rust".encode_utf16().enumerate().take(127) {
            tip[i] = ch;
        }
        NotifyIconDataW {
            cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
            hwnd,
            u_id: TRAY_UID,
            u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            u_callback_message: WM_TRAYICON,
            h_icon: hicon,
            sz_tip: tip,
            dw_state: 0,
            dw_state_mask: 0,
            sz_info: [0u16; 256],
            u_timeout_or_version: 0,
            sz_info_title: [0u16; 64],
            dw_info_flags: 0,
            guid_item: [0u8; 16],
            h_balloon_icon: 0,
        }
    }

    unsafe fn show_context_menu(hwnd: isize, proxy: &EventLoopProxy<UserEvent>) {
        let hmenu = CreatePopupMenu();
        if hmenu == 0 {
            return;
        }
        let open_txt = to_wide("Открыть Antigravity");
        let quit_txt = to_wide("Выход");
        let _ = AppendMenuW(hmenu, MF_STRING, MENU_OPEN, open_txt.as_ptr());
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
        let _ = AppendMenuW(hmenu, MF_STRING, MENU_QUIT, quit_txt.as_ptr());
        let _ = SetMenuDefaultItem(hmenu, MENU_OPEN as u32, 0);

        let mut pt = Point { x: 0, y: 0 };
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            hmenu,
            TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            ptr::null(),
        ) as usize;
        let _ = PostMessageW(hwnd, WM_NULL, 0, 0);
        let _ = DestroyMenu(hmenu);

        if cmd == MENU_OPEN {
            let _ = proxy.send_event(UserEvent::WindowCmd(WindowCommand::FocusHub));
        } else if cmd == MENU_QUIT {
            let _ = proxy.send_event(UserEvent::WindowCmd(WindowCommand::Quit));
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayState;
        if !state_ptr.is_null() {
            let state = &*state_ptr;
            if msg == WM_TRAYICON {
                let ev = (lparam as u32) & 0xFFFF;
                if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                    let _ = state
                        .proxy
                        .send_event(UserEvent::WindowCmd(WindowCommand::FocusHub));
                    return 0;
                } else if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    show_context_menu(hwnd, &state.proxy);
                    return 0;
                }
            } else if state.wm_taskbar_created != 0 && msg == state.wm_taskbar_created {
                let nid = build_nid(hwnd, state.hicon);
                let _ = Shell_NotifyIconW(NIM_ADD, &nid);
                return 0;
            }
        }

        if msg == WM_CLOSE {
            let _ = DestroyWindow(hwnd);
            return 0;
        }
        if msg == WM_DESTROY {
            if !state_ptr.is_null() {
                let state = Box::from_raw(state_ptr);
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let nid = build_nid(hwnd, state.hicon);
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                if state.hicon != 0 {
                    let _ = DestroyIcon(state.hicon);
                }
            }
            PostQuitMessage(0);
            return 0;
        }

        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub struct TrayGuard {
        hwnd: Arc<AtomicIsize>,
    }

    impl Drop for TrayGuard {
        fn drop(&mut self) {
            let h = self.hwnd.swap(0, Ordering::SeqCst);
            if h != 0 {
                unsafe {
                    let _ = PostMessageW(h, WM_CLOSE, 0, 0);
                }
            }
        }
    }

    pub fn spawn_tray(proxy: EventLoopProxy<UserEvent>) -> TrayGuard {
        let hwnd_slot = Arc::new(AtomicIsize::new(0));
        let hwnd_slot_bg = Arc::clone(&hwnd_slot);

        thread::spawn(move || unsafe {
            let hinst = GetModuleHandleW(ptr::null());
            let class_name = to_wide("AntigravityRustTrayClass");
            let wc = WndClassExW {
                cb_size: std::mem::size_of::<WndClassExW>() as u32,
                style: 0,
                lpfn_wnd_proc: Some(tray_wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinst,
                h_icon: 0,
                h_cursor: 0,
                hbr_background: 0,
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
                h_icon_sm: 0,
            };
            let _ = RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                hinst,
                ptr::null_mut(),
            );
            if hwnd == 0 {
                return;
            }
            hwnd_slot_bg.store(hwnd, Ordering::SeqCst);

            let cx = GetSystemMetrics(SM_CXSMICON).max(16);
            let cy = GetSystemMetrics(SM_CYSMICON).max(16);
            let hicon = LoadImageW(hinst, 1usize as *const u16, IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR);
            let taskbar_msg_name = to_wide("TaskbarCreated");
            let wm_taskbar_created = RegisterWindowMessageW(taskbar_msg_name.as_ptr());

            let state = Box::new(TrayState {
                proxy,
                hicon,
                wm_taskbar_created,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);

            let nid = build_nid(hwnd, hicon);
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);

            let mut msg: Msg = std::mem::zeroed();
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        });

        TrayGuard { hwnd: hwnd_slot }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub struct TrayGuard;
    pub fn spawn_tray(_proxy: EventLoopProxy<UserEvent>) -> TrayGuard {
        TrayGuard
    }
}

pub use imp::{spawn_tray, TrayGuard};
