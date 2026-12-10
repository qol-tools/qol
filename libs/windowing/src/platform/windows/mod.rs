use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Once;
use std::time::{Duration, Instant};

use crate::{WindowId, WindowOps, WindowRect};
use qol_platform::native::wide::from_wide;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, TRUE};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject,
    EnumDisplayMonitors, GetDC, GetMonitorInfoW, GetWindowRgnBox, MonitorFromPoint,
    MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
    DIB_RGB_COLORS, HDC, HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, RGN_ERROR, SRCCOPY,
};
use windows_sys::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClassNameW, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, IsZoomed, PostMessageW,
    SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync, GWL_EXSTYLE, GW_OWNER,
    HWND_TOP, SHOW_WINDOW_CMD, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, WM_CLOSE, WS_EX_TOOLWINDOW,
};

const BASE_DPI: f32 = 96.0;
const FOREIGN_WAIT: Duration = Duration::from_millis(300);
const FOREIGN_POLL: Duration = Duration::from_millis(5);
const SHELL_CLASSES: [&str; 4] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
];

pub fn ensure_dpi_awareness() {
    static AWARE: Once = Once::new();
    AWARE.call_once(|| unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

#[derive(Clone, Copy)]
pub struct Window(HWND);

impl Window {
    pub fn foreground() -> Option<Self> {
        let hwnd = unsafe { GetForegroundWindow() };
        (!hwnd.is_null())
            .then_some(Self(hwnd))
            .filter(|window| !window.is_shell())
    }

    pub fn from_id(id: &WindowId) -> Option<Self> {
        id.as_u32().map(|handle| Self(handle as usize as HWND))
    }

    pub fn try_from_id(id: &WindowId) -> Result<Self, String> {
        Self::from_id(id).ok_or_else(|| format!("Invalid window ID: {}", id.as_str()))
    }

    pub fn id(self) -> WindowId {
        WindowId::from_u32(self.0 as usize as u32)
    }

    pub fn handle(self) -> HWND {
        self.0
    }

    pub fn exists(self) -> bool {
        unsafe { IsWindow(self.0) != 0 }
    }

    pub fn is_minimized(self) -> bool {
        unsafe { IsIconic(self.0) != 0 }
    }

    pub fn is_maximized(self) -> bool {
        unsafe { IsZoomed(self.0) != 0 }
    }

    pub fn is_switchable(self) -> bool {
        let shown = unsafe { IsWindowVisible(self.0) != 0 };
        let owned = unsafe { !GetWindow(self.0, GW_OWNER).is_null() };
        let style = unsafe { GetWindowLongPtrW(self.0, GWL_EXSTYLE) };
        let tool = style & WS_EX_TOOLWINDOW as isize != 0;
        shown && !owned && !tool && !self.is_cloaked() && !self.is_shell()
    }

    pub fn is_shown(self) -> bool {
        unsafe { IsWindowVisible(self.0) != 0 && !self.is_cloaked() }
    }

    fn is_cloaked(self) -> bool {
        let mut cloaked = 0u32;
        let read = unsafe {
            DwmGetWindowAttribute(
                self.0,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        read >= 0 && cloaked != 0
    }

    fn is_shell(self) -> bool {
        let mut buffer = [0u16; 64];
        let length = unsafe { GetClassNameW(self.0, buffer.as_mut_ptr(), buffer.len() as i32) };
        let class = String::from_utf16_lossy(&buffer[..length.max(0) as usize]);
        SHELL_CLASSES.contains(&class.as_str())
    }

    pub fn frame(self) -> Option<WindowRect> {
        self.visible_rect().map(to_frame)
    }

    pub fn client_frame(self) -> Option<WindowRect> {
        let mut client = empty_rect();
        if unsafe { GetClientRect(self.0, &mut client) } == 0 {
            return None;
        }
        let mut origin = POINT { x: 0, y: 0 };
        if unsafe { ClientToScreen(self.0, &mut origin) } == 0 {
            return None;
        }
        Some(to_frame(RECT {
            left: origin.x,
            top: origin.y,
            right: origin.x + client.right - client.left,
            bottom: origin.y + client.bottom - client.top,
        }))
    }

    fn visible_rect(self) -> Option<RECT> {
        let mut rect = empty_rect();
        let read = unsafe {
            DwmGetWindowAttribute(
                self.0,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        };
        if read >= 0 {
            return Some(rect);
        }
        self.outer_rect()
    }

    fn outer_rect(self) -> Option<RECT> {
        let mut rect = empty_rect();
        (unsafe { GetWindowRect(self.0, &mut rect) } != 0).then_some(rect)
    }

    pub fn region(self) -> Option<WindowRect> {
        let outer = self.outer_rect()?;
        let mut region = empty_rect();
        if unsafe { GetWindowRgnBox(self.0, &mut region) } == RGN_ERROR {
            return None;
        }
        Some(to_frame(offset_rect(region, outer.left, outer.top)))
    }

    pub fn is_hung(self) -> bool {
        unsafe { IsHungAppWindow(self.0) != 0 }
    }

    fn is_foreign(self) -> bool {
        let owner = unsafe { GetWindowThreadProcessId(self.0, null_mut()) };
        placement_is_async(owner, unsafe { GetCurrentThreadId() })
    }

    fn show(self, command: SHOW_WINDOW_CMD, foreign: bool) {
        if foreign {
            unsafe { ShowWindowAsync(self.0, command) };
        } else {
            unsafe { ShowWindow(self.0, command) };
        }
    }

    pub fn set_frame(self, target: WindowRect) -> Result<(), String> {
        let foreign = self.is_foreign();
        let dpi = unsafe { GetDpiForWindow(self.0) };
        let before = self.frame();
        self.set_frame_nonblocking(target)?;
        if foreign {
            wait_until(FOREIGN_WAIT, || {
                placement_landed(before, self.frame(), target)
            });
        }
        if unsafe { GetDpiForWindow(self.0) } != dpi {
            self.set_frame_nonblocking(target)?;
        }
        Ok(())
    }

    pub fn set_frame_nonblocking(self, target: WindowRect) -> Result<(), String> {
        let foreign = self.is_foreign();
        if self.is_minimized() || self.is_maximized() {
            self.show(SW_RESTORE, foreign);
        }
        let flags = if foreign { SWP_ASYNCWINDOWPOS } else { 0 };
        self.place(target, SWP_NOZORDER | SWP_NOACTIVATE | flags)
    }

    fn place(self, target: WindowRect, flags: u32) -> Result<(), String> {
        let outer = self.outer_rect().ok_or("Cannot read window geometry")?;
        let visible = self.visible_rect().ok_or("Cannot read window geometry")?;
        let left = visible.left - outer.left;
        let top = visible.top - outer.top;
        let right = outer.right - visible.right;
        let bottom = outer.bottom - visible.bottom;
        let placed = unsafe {
            SetWindowPos(
                self.0,
                null_mut(),
                target.x.round() as i32 - left,
                target.y.round() as i32 - top,
                target.width.round() as i32 + left + right,
                target.height.round() as i32 + top + bottom,
                flags,
            )
        };
        if placed == 0 {
            return Err("Failed to set window geometry".to_string());
        }
        Ok(())
    }

    pub fn maximize(self) {
        self.show(SW_MAXIMIZE, self.is_foreign());
    }

    pub fn minimize(self) -> bool {
        let foreign = self.is_foreign();
        self.show(SW_MINIMIZE, foreign);
        if foreign {
            wait_until(FOREIGN_WAIT, || self.is_minimized());
        }
        self.is_minimized()
    }

    pub fn activate(self) -> bool {
        let foreign = self.is_foreign();
        if self.is_minimized() {
            self.show(SW_RESTORE, foreign);
            if foreign {
                wait_until(FOREIGN_WAIT, || !self.is_minimized());
            }
        }
        unsafe {
            let this_thread = GetCurrentThreadId();
            let foreground_thread = GetWindowThreadProcessId(GetForegroundWindow(), null_mut());
            let attached = foreground_thread != 0
                && foreground_thread != this_thread
                && AttachThreadInput(this_thread, foreground_thread, TRUE) != 0;
            if foreign {
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS;
                SetWindowPos(self.0, HWND_TOP, 0, 0, 0, 0, flags);
            } else {
                BringWindowToTop(self.0);
            }
            let activated = SetForegroundWindow(self.0) != 0;
            if attached {
                AttachThreadInput(this_thread, foreground_thread, 0);
            }
            activated
        }
    }

    pub fn monitor(self) -> Option<Monitor> {
        monitor_info(unsafe { MonitorFromWindow(self.0, MONITOR_DEFAULTTONEAREST) })
    }

    pub fn work_area(self) -> Option<WindowRect> {
        self.monitor().map(|monitor| monitor.work_area)
    }

    pub fn title(self) -> String {
        let mut buffer = [0u16; 512];
        let length = unsafe { GetWindowTextW(self.0, buffer.as_mut_ptr(), buffer.len() as i32) };
        String::from_utf16_lossy(&buffer[..length.max(0) as usize])
    }

    pub fn request_close(self) -> bool {
        unsafe { PostMessageW(self.0, WM_CLOSE, 0, 0) != 0 }
    }

    pub fn capture_bgra(self) -> Option<WindowPixels> {
        let outer = self.outer_rect()?;
        let visible = self.visible_rect()?;
        let width = usize::try_from(outer.right - outer.left).ok()?;
        let height = usize::try_from(outer.bottom - outer.top).ok()?;
        let bgra = print_window(self.0, width, height)?;
        let crop = WindowRect {
            x: f64::from(visible.left - outer.left),
            y: f64::from(visible.top - outer.top),
            width: f64::from(visible.right - visible.left),
            height: f64::from(visible.bottom - visible.top),
        };
        Some(cropped_bgra(&bgra, width, crop))
    }

    pub fn pid(self) -> Option<u32> {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(self.0, &mut pid) };
        (pid != 0).then_some(pid)
    }
}

fn placement_is_async(owner_thread: u32, this_thread: u32) -> bool {
    owner_thread != 0 && owner_thread != this_thread
}

fn placement_landed(
    before: Option<WindowRect>,
    now: Option<WindowRect>,
    target: WindowRect,
) -> bool {
    let Some(now) = now else {
        return true;
    };
    before != Some(now) || same_frame(now, target)
}

fn same_frame(a: WindowRect, b: WindowRect) -> bool {
    [
        (a.x, b.x),
        (a.y, b.y),
        (a.width, b.width),
        (a.height, b.height),
    ]
    .iter()
    .all(|(left, right)| (left - right).abs() < 1.0)
}

fn wait_until(wait: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(FOREIGN_POLL);
    }
}

pub struct Win32Windows;

impl WindowOps for Win32Windows {
    fn enumerate_windows(&self) -> Result<Vec<WindowId>, String> {
        Ok(top_level_windows()
            .into_iter()
            .filter(|window| window.is_switchable())
            .map(Window::id)
            .collect())
    }

    fn window_geometry(&self, window_id: &WindowId) -> Result<Option<WindowRect>, String> {
        let window = Window::try_from_id(window_id)?;
        if !window.exists() {
            return Ok(None);
        }
        Ok(window.frame())
    }

    fn move_resize(&self, window_id: &WindowId, rect: WindowRect) -> Result<(), String> {
        Window::try_from_id(window_id)?.set_frame(rect)
    }

    fn focus_window(&self, window_id: &WindowId) -> Result<bool, String> {
        Ok(Window::try_from_id(window_id)?.activate())
    }

    fn minimize_window(&self, window_id: &WindowId) -> Result<bool, String> {
        Ok(Window::try_from_id(window_id)?.minimize())
    }

    fn restore_window(&self, window_id: &WindowId) -> Result<bool, String> {
        self.focus_window(window_id)
    }

    fn active_window_id(&self) -> Result<Option<WindowId>, String> {
        Ok(Window::foreground().map(Window::id))
    }
}

pub fn top_level_windows() -> Vec<Window> {
    let mut windows: Vec<Window> = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect_window),
            &mut windows as *mut Vec<Window> as LPARAM,
        );
    }
    windows
}

unsafe extern "system" fn collect_window(hwnd: HWND, data: LPARAM) -> BOOL {
    let windows = unsafe { &mut *(data as *mut Vec<Window>) };
    windows.push(Window(hwnd));
    TRUE
}

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub bounds: WindowRect,
    pub work_area: WindowRect,
    pub device_name: String,
    pub scale: f32,
}

pub fn monitors() -> Vec<Monitor> {
    monitor_handles()
        .into_iter()
        .filter_map(monitor_info)
        .collect()
}

pub fn monitor_handle(matches: impl Fn(&Monitor) -> bool) -> Option<HMONITOR> {
    monitor_handles()
        .into_iter()
        .find(|handle| monitor_info(*handle).is_some_and(|found| matches(&found)))
}

fn monitor_handles() -> Vec<HMONITOR> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect_monitor),
            &mut handles as *mut Vec<HMONITOR> as LPARAM,
        );
    }
    handles
}

pub fn monitor_at(x: i32, y: i32) -> Option<Monitor> {
    monitor_info(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
}

pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut point) } != 0).then_some((point.x, point.y))
}

pub fn work_areas_left_to_right() -> Vec<WindowRect> {
    let mut areas: Vec<WindowRect> = monitors()
        .into_iter()
        .map(|monitor| monitor.work_area)
        .collect();
    areas.sort_by(|a, b| a.x.total_cmp(&b.x));
    areas
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let monitors = unsafe { &mut *(data as *mut Vec<HMONITOR>) };
    monitors.push(monitor);
    TRUE
}

fn monitor_info(monitor: HMONITOR) -> Option<Monitor> {
    if monitor.is_null() {
        return None;
    }
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    let read = unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast()) };
    if read == 0 {
        return None;
    }
    Some(Monitor {
        bounds: to_frame(info.monitorInfo.rcMonitor),
        work_area: to_frame(info.monitorInfo.rcWork),
        device_name: from_wide(&info.szDevice),
        scale: monitor_scale(monitor),
    })
}

fn monitor_scale(monitor: HMONITOR) -> f32 {
    let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
    let result = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if result < 0 || dpi_x == 0 {
        return 1.0;
    }
    dpi_x as f32 / BASE_DPI
}

pub struct WindowPixels {
    pub width: usize,
    pub height: usize,
    pub bgra: Vec<u8>,
}

const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = 2;

pub fn capture_screen_bgra(x: i32, y: i32, width: usize, height: usize) -> Option<Vec<u8>> {
    let columns = i32::try_from(width).ok()?;
    let rows = i32::try_from(height).ok()?;
    let screen = unsafe { GetDC(null_mut()) };
    if screen.is_null() {
        return None;
    }
    let pixels = render_to_dib(width, height, |dc| unsafe {
        BitBlt(dc, 0, 0, columns, rows, screen, x, y, SRCCOPY | CAPTUREBLT) != 0
    });
    unsafe { ReleaseDC(null_mut(), screen) };
    let mut pixels = pixels?;
    make_opaque(&mut pixels);
    Some(pixels)
}

fn make_opaque(bgra: &mut [u8]) {
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel[3] = u8::MAX;
    }
}

fn print_window(hwnd: HWND, width: usize, height: usize) -> Option<Vec<u8>> {
    render_to_dib(width, height, |dc| unsafe {
        PrintWindow(hwnd, dc, PW_RENDERFULLCONTENT) != 0
    })
}

fn render_to_dib(width: usize, height: usize, draw: impl FnOnce(HDC) -> bool) -> Option<Vec<u8>> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(width).ok()?,
            biHeight: -i32::try_from(height).ok()?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [unsafe { std::mem::zeroed() }],
    };
    let dc = unsafe { CreateCompatibleDC(null_mut()) };
    if dc.is_null() {
        return None;
    }
    let mut bits: *mut c_void = null_mut();
    let bitmap = unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
    if bitmap.is_null() || bits.is_null() {
        unsafe { DeleteDC(dc) };
        return None;
    }
    let previous = unsafe { SelectObject(dc, bitmap) };
    let drawn = draw(dc);
    let pixels =
        unsafe { std::slice::from_raw_parts(bits as *const u8, width * height * 4) }.to_vec();
    unsafe {
        SelectObject(dc, previous);
        DeleteObject(bitmap);
        DeleteDC(dc);
    }
    drawn.then_some(pixels)
}

fn cropped_bgra(bgra: &[u8], source_width: usize, crop: WindowRect) -> WindowPixels {
    let (left, top) = (crop.x.max(0.0) as usize, crop.y.max(0.0) as usize);
    let width = (crop.width.max(0.0) as usize).min(source_width.saturating_sub(left));
    let source_height = bgra.len() / 4 / source_width.max(1);
    let height = (crop.height.max(0.0) as usize).min(source_height.saturating_sub(top));
    let mut opaque = Vec::with_capacity(width * height * 4);
    for row in top..top + height {
        let start = (row * source_width + left) * 4;
        for pixel in bgra[start..start + width * 4].as_chunks::<4>().0 {
            opaque.extend_from_slice(&[pixel[0], pixel[1], pixel[2], u8::MAX]);
        }
    }
    WindowPixels {
        width,
        height,
        bgra: opaque,
    }
}

fn to_frame(rect: RECT) -> WindowRect {
    WindowRect {
        x: f64::from(rect.left),
        y: f64::from(rect.top),
        width: f64::from(rect.right - rect.left),
        height: f64::from(rect.bottom - rect.top),
    }
}

fn offset_rect(rect: RECT, x: i32, y: i32) -> RECT {
    RECT {
        left: rect.left + x,
        top: rect.top + y,
        right: rect.right + x,
        bottom: rect.bottom + y,
    }
}

fn empty_rect() -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_bgra_keeps_the_visible_frame_opaque() {
        let bgra: Vec<u8> = (0..4 * 3)
            .flat_map(|index| [index as u8, 100, 200, 0])
            .collect();
        let cases = [
            (
                "inner",
                rect(1.0, 1.0, 2.0, 1.0),
                2,
                1,
                vec![5, 100, 200, 255, 6, 100, 200, 255],
            ),
            (
                "clamped",
                rect(3.0, 2.0, 5.0, 5.0),
                1,
                1,
                vec![11, 100, 200, 255],
            ),
        ];
        for (name, crop, width, height, expected) in cases {
            let pixels = cropped_bgra(&bgra, 4, crop);
            assert_eq!(
                (pixels.width, pixels.height, pixels.bgra),
                (width, height, expected),
                "{name}"
            );
        }
    }

    #[test]
    fn make_opaque_sets_only_the_alpha_channel() {
        let cases: [(Vec<u8>, Vec<u8>); 3] = [
            (vec![], vec![]),
            (vec![1, 2, 3, 0], vec![1, 2, 3, 255]),
            (
                vec![9, 8, 7, 6, 5, 4, 3, 2],
                vec![9, 8, 7, 255, 5, 4, 3, 255],
            ),
        ];
        for (mut bgra, expected) in cases {
            make_opaque(&mut bgra);
            assert_eq!(bgra, expected);
        }
    }

    #[test]
    fn only_windows_of_other_threads_are_placed_asynchronously() {
        let cases = [(7, 7, false), (8, 7, true), (0, 7, false)];
        for (owner, this, expected) in cases {
            assert_eq!(
                placement_is_async(owner, this),
                expected,
                "owner={owner} this={this}"
            );
        }
    }

    #[test]
    fn a_placement_lands_when_the_frame_moves_reaches_the_target_or_the_window_goes() {
        let before = rect(0.0, 0.0, 100.0, 100.0);
        let target = rect(50.0, 0.0, 100.0, 100.0);
        let cases = [
            ("unchanged", Some(before), Some(before), false),
            (
                "moved",
                Some(before),
                Some(rect(20.0, 0.0, 100.0, 100.0)),
                true,
            ),
            ("already there", Some(target), Some(target), true),
            ("unreadable before", None, Some(before), true),
            ("gone", Some(before), None, true),
        ];
        for (name, earlier, now, landed) in cases {
            assert_eq!(placement_landed(earlier, now, target), landed, "{name}");
        }
    }

    #[test]
    fn a_window_region_moves_with_the_window() {
        let region = RECT {
            left: 10,
            top: 0,
            right: 110,
            bottom: 40,
        };
        assert_eq!(
            to_frame(offset_rect(region, -1920, 200)),
            rect(-1910.0, 200.0, 100.0, 40.0)
        );
        assert_eq!(
            to_frame(offset_rect(empty_rect(), 5, 5)),
            rect(5.0, 5.0, 0.0, 0.0)
        );
    }

    #[test]
    fn waiting_stops_as_soon_as_the_condition_holds_or_the_bound_passes() {
        let mut checks = 0;
        assert!(wait_until(Duration::from_secs(5), || {
            checks += 1;
            checks == 3
        }));
        assert_eq!(checks, 3);

        let started = Instant::now();
        assert!(!wait_until(Duration::from_millis(20), || false));
        assert!(started.elapsed() >= Duration::from_millis(20));
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> WindowRect {
        WindowRect {
            x,
            y,
            width,
            height,
        }
    }
}
