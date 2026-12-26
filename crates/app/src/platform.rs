use anyhow::Result;
use gpui::{Window, WindowBackgroundAppearance};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Open,
    Pause,
    Resume,
    Quit,
}
#[cfg(windows)]
pub struct Tray {
    thread: Option<std::thread::JoinHandle<()>>,
    id: u32,
}
#[cfg(not(windows))]
pub struct Tray;

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        ffi::c_void,
        sync::{OnceLock, mpsc::Sender},
    };
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW,
        RegSetValueExW,
    };
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            System::{
                Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
                DataExchange::RegisterClipboardFormatW,
                LibraryLoader::GetModuleHandleW,
                Memory::{GlobalLock, GlobalSize, GlobalUnlock},
                Ole::{CF_TEXT, CF_UNICODETEXT, ReleaseStgMedium},
            },
            UI::{
                Shell::{
                    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
                    Shell_NotifyIconW,
                },
                WindowsAndMessaging::{
                    AppendMenuW, CS_HREDRAW, CS_VREDRAW, CreatePopupMenu, CreateWindowExW,
                    DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos,
                    GetMessageW, HICON, IDI_APPLICATION, LoadIconW, MF_SEPARATOR, MF_STRING, MSG,
                    PostMessageW, PostThreadMessageW, RegisterClassW, SW_HIDE, SW_RESTORE, SW_SHOW,
                    SetForegroundWindow, ShowWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON,
                    TrackPopupMenu, TranslateMessage, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY,
                    WM_LBUTTONUP, WM_NULL, WM_QUIT, WM_RBUTTONUP, WM_USER, WNDCLASSW, WS_POPUP,
                },
            },
        },
        core::{Interface, PCWSTR, w},
    };
    static SENDER: OnceLock<Sender<TrayEvent>> = OnceLock::new();
    const CALLBACK: u32 = WM_USER + 1;
    const OPEN: usize = 1;
    const PAUSE: usize = 2;
    const RESUME: usize = 3;
    const QUIT: usize = 4;
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn icon() -> HICON {
        unsafe {
            LoadIconW(
                Some(GetModuleHandleW(PCWSTR::null()).unwrap_or_default().into()),
                PCWSTR(1 as *const u16),
            )
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
        }
    }
    fn data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = icon();
        let tip = wide("RDM • Rusty Download Manager");
        data.szTip[..tip.len().min(128)].copy_from_slice(&tip[..tip.len().min(128)]);
        data
    }
    unsafe extern "system" fn wnd(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_DESTROY => {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
                    LRESULT(0)
                }
                WM_COMMAND => {
                    let event = match wparam.0 & 0xffff {
                        OPEN => Some(TrayEvent::Open),
                        PAUSE => Some(TrayEvent::Pause),
                        RESUME => Some(TrayEvent::Resume),
                        QUIT => Some(TrayEvent::Quit),
                        _ => None,
                    };
                    if let Some(event) = event
                        && let Some(tx) = SENDER.get()
                    {
                        let _ = tx.send(event);
                    }
                    LRESULT(0)
                }
                x if x == CALLBACK => {
                    let event = lparam.0 as u32 & 0xffff;
                    if event == WM_LBUTTONUP {
                        if let Some(tx) = SENDER.get() {
                            let _ = tx.send(TrayEvent::Open);
                        }
                    } else if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                        let menu = CreatePopupMenu().unwrap_or_default();
                        if !menu.is_invalid() {
                            let _ = AppendMenuW(
                                menu,
                                MF_STRING,
                                OPEN,
                                PCWSTR(wide("Open RDM").as_ptr()),
                            );
                            let _ = AppendMenuW(
                                menu,
                                MF_STRING,
                                PAUSE,
                                PCWSTR(wide("Pause all").as_ptr()),
                            );
                            let _ = AppendMenuW(
                                menu,
                                MF_STRING,
                                RESUME,
                                PCWSTR(wide("Resume all").as_ptr()),
                            );
                            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                            let _ = AppendMenuW(
                                menu,
                                MF_STRING,
                                QUIT,
                                PCWSTR(wide("Quit RDM").as_ptr()),
                            );
                            let mut point = Default::default();
                            let _ = GetCursorPos(&mut point);
                            let _ = SetForegroundWindow(hwnd);
                            let selected = TrackPopupMenu(
                                menu,
                                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                                point.x,
                                point.y,
                                None,
                                hwnd,
                                None,
                            )
                            .0;
                            if selected != 0 {
                                let _ = PostMessageW(
                                    Some(hwnd),
                                    WM_COMMAND,
                                    WPARAM(selected as usize),
                                    LPARAM(0),
                                );
                            }
                            let _ = DestroyMenu(menu);
                            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                        }
                    }
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }
    pub fn tray() -> Result<(
        std::thread::JoinHandle<()>,
        u32,
        std::sync::mpsc::Receiver<TrayEvent>,
    )> {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = SENDER.set(tx);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            let class = wide("RDMTrayWindow");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd),
                hInstance: GetModuleHandleW(PCWSTR::null()).unwrap_or_default().into(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            let atom = RegisterClassW(&wc);
            if atom == 0 {
                let _ = ready_tx.send(0);
                return;
            }
            let hwnd = CreateWindowExW(
                Default::default(),
                PCWSTR(class.as_ptr()),
                PCWSTR(wide("RDM").as_ptr()),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(wc.hInstance),
                None,
            )
            .unwrap_or_default();
            if hwnd.is_invalid() {
                let _ = ready_tx.send(0);
                return;
            }
            let _ = Shell_NotifyIconW(NIM_ADD, &data(hwnd));
            let id = GetCurrentThreadId();
            let _ = ready_tx.send(id);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
            let _ = DestroyWindow(hwnd);
        });
        let id = ready_rx.recv().unwrap_or(0);
        if id == 0 {
            let _ = thread.join();
            anyhow::bail!("could not create Windows tray icon");
        }
        Ok((thread, id, rx))
    }
    pub fn stop(id: u32) {
        if id != 0 {
            unsafe {
                let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
    pub fn raw(window: &Window) -> Option<isize> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }
    pub fn hide(window: &Window) {
        if let Some(hwnd) = raw(window) {
            unsafe {
                let _ = ShowWindow(HWND(hwnd as *mut c_void), SW_HIDE);
            }
        }
    }
    pub fn show(window: &Window) {
        if let Some(hwnd) = raw(window) {
            unsafe {
                let hwnd = HWND(hwnd as *mut c_void);
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
        window.activate_window();
    }
    pub fn backdrop() -> WindowBackgroundAppearance {
        unsafe {
            let mut info: OSVERSIONINFOW = std::mem::zeroed();
            info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
            if RtlGetVersion(&mut info).is_ok() && info.dwBuildNumber >= 22621 {
                WindowBackgroundAppearance::MicaBackdrop
            } else {
                WindowBackgroundAppearance::Blurred
            }
        }
    }
    pub fn console() {
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            if let Ok(out) = GetStdHandle(STD_OUTPUT_HANDLE) {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, out);
            }
            if let Ok(err) = GetStdHandle(STD_ERROR_HANDLE) {
                let _ = SetStdHandle(STD_ERROR_HANDLE, err);
            }
            if let Ok(input) = GetStdHandle(STD_INPUT_HANDLE) {
                let _ = SetStdHandle(STD_INPUT_HANDLE, input);
            }
        }
    }
    pub fn startup(enabled: bool) -> Result<()> {
        unsafe {
            let key_name = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
            let mut key = Default::default();
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_name.as_ptr()),
                Some(0),
                PCWSTR::null(),
                Default::default(),
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
            .ok()?;
            let name = wide("RDM");
            if enabled {
                let exe = std::env::current_exe()?;
                let value = wide(&format!("\"{}\" --background", exe.display()));
                RegSetValueExW(
                    key,
                    PCWSTR(name.as_ptr()),
                    Some(0),
                    REG_SZ,
                    Some(std::slice::from_raw_parts(
                        value.as_ptr().cast(),
                        value.len() * 2,
                    )),
                )
                .ok()?;
            } else {
                let _ = RegDeleteValueW(key, PCWSTR(name.as_ptr()));
            }
            let _ = RegCloseKey(key);
        }
        Ok(())
    }
    pub fn set_frame(dark: bool) {
        gpui_platform_windows::set_frame_dark(Some(dark));
    }
    pub fn register_drop() {
        gpui_platform_windows::dnd_hint::set_virtual_reader(read_urls);
    }
    fn read_urls(data: *mut c_void, _fetch: bool) -> Option<Vec<PathBuf>> {
        if data.is_null() {
            return None;
        }
        unsafe {
            let object = IDataObject::from_raw_borrowed(&data)?;
            let ansi = RegisterClipboardFormatW(w!("UniformResourceLocator")) as u16;
            let formats = [
                CF_UNICODETEXT.0,
                RegisterClipboardFormatW(w!("UniformResourceLocatorW")) as u16,
                ansi,
                CF_TEXT.0,
            ];
            for format in formats {
                if format == 0 {
                    continue;
                }
                let config = FORMATETC {
                    cfFormat: format,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                if object.QueryGetData(&config).is_err() {
                    continue;
                }
                let Ok(mut medium) = object.GetData(&config) else {
                    continue;
                };
                if medium.u.hGlobal.is_invalid() {
                    ReleaseStgMedium(&mut medium);
                    continue;
                }
                let ptr = GlobalLock(medium.u.hGlobal);
                if ptr.is_null() {
                    ReleaseStgMedium(&mut medium);
                    continue;
                }
                let size = GlobalSize(medium.u.hGlobal);
                if size == 0 {
                    let _ = GlobalUnlock(medium.u.hGlobal);
                    ReleaseStgMedium(&mut medium);
                    continue;
                }
                let text = if format == CF_TEXT.0 || format == ansi {
                    let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), size);
                    let len = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
                    String::from_utf8_lossy(&bytes[..len]).into_owned()
                } else {
                    let words = std::slice::from_raw_parts(ptr.cast::<u16>(), size / 2);
                    let len = words.iter().position(|w| *w == 0).unwrap_or(words.len());
                    String::from_utf16_lossy(&words[..len])
                };
                let _ = GlobalUnlock(medium.u.hGlobal);
                ReleaseStgMedium(&mut medium);
                let urls: Vec<PathBuf> = text
                    .lines()
                    .map(str::trim)
                    .filter(|s| {
                        s.to_ascii_lowercase().starts_with("http://")
                            || s.to_ascii_lowercase().starts_with("https://")
                    })
                    .map(PathBuf::from)
                    .collect();
                if !urls.is_empty() {
                    return Some(urls);
                }
            }
            None
        }
    }
}

#[cfg(windows)]
pub use native::{backdrop, console, hide, register_drop, set_frame, show, startup};
#[cfg(not(windows))]
pub fn backdrop() -> WindowBackgroundAppearance {
    WindowBackgroundAppearance::Opaque
}
#[cfg(not(windows))]
pub fn console() {}
#[cfg(not(windows))]
pub fn hide(_: &Window) {}
#[cfg(not(windows))]
pub fn show(window: &Window) {
    window.activate_window();
}
#[cfg(not(windows))]
pub fn startup(_: bool) -> Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn set_frame(_: bool) {}
#[cfg(not(windows))]
pub fn register_drop() {}

impl Tray {
    #[cfg(windows)]
    pub fn new() -> Result<(Self, std::sync::mpsc::Receiver<TrayEvent>)> {
        let (thread, id, rx) = native::tray()?;
        Ok((
            Self {
                thread: Some(thread),
                id,
            },
            rx,
        ))
    }
    #[cfg(not(windows))]
    pub fn new() -> Result<(Self, std::sync::mpsc::Receiver<TrayEvent>)> {
        let (_tx, rx) = std::sync::mpsc::channel();
        Ok((Self, rx))
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            native::stop(self.id);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

pub fn quit_flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}
pub fn request_quit(flag: &AtomicBool) {
    flag.store(true, Ordering::Relaxed);
}
