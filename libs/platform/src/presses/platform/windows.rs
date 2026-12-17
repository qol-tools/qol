use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_CAPITAL, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU,
    VK_NUMLOCK, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, SetTimer, HC_ACTION, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WM_TIMER, WM_XBUTTONDOWN,
};

use super::super::feed::{Feed, Unobservable};
use super::super::Press;
use crate::native::hooks::{self, LowLevelHooks, MouseHook};
use crate::native::security::process_elevated;

const LIVENESS_CHECK_MS: u32 = 1_000;
const UNSEEN_SLACK_MS: u32 = 500;
const MODIFIERS: [u16; 13] = [
    VK_SHIFT,
    VK_CONTROL,
    VK_MENU,
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LCONTROL,
    VK_RCONTROL,
    VK_LMENU,
    VK_RMENU,
    VK_LWIN,
    VK_RWIN,
    VK_CAPITAL,
    VK_NUMLOCK,
];

static FEED: OnceLock<&'static Feed> = OnceLock::new();
static SEEN: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static HELD: RefCell<Held> = RefCell::new(Held::default());
}

#[derive(Default)]
struct Held([u64; 4]);

impl Held {
    fn press(&mut self, message: u32, key: u32) -> Option<bool> {
        let index = usize::try_from(key).ok().filter(|index| *index < 256)?;
        let (word, bit) = (index / 64, 1u64 << (index % 64));
        match message {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let repeat = self.0[word] & bit != 0;
                self.0[word] |= bit;
                let modifier = MODIFIERS.iter().any(|vk| u32::from(*vk) == key);
                (!repeat && !modifier).then_some(key == u32::from(VK_ESCAPE))
            }
            WM_KEYUP | WM_SYSKEYUP => {
                self.0[word] &= !bit;
                None
            }
            _ => None,
        }
    }
}

pub(in super::super) fn start(feed: &'static Feed) {
    let _ = FEED.set(feed);
    let spawned = std::thread::Builder::new()
        .name("qol-presses".into())
        .spawn(move || listen(feed));
    if spawned.is_err() {
        feed.refused(Unobservable::Failed);
    }
}

fn listen(feed: &'static Feed) {
    let mut armed = match LowLevelHooks::arm(keyboard_hook, mouse_hook, MouseHook::Required) {
        Ok(armed) => armed,
        Err(message) => {
            log::warn!("{message}");
            feed.refused(Unobservable::Failed);
            return;
        }
    };
    SEEN.store(unsafe { GetTickCount() }, Ordering::Relaxed);
    feed.live(true);
    let own = process_elevated(std::process::id());
    unsafe { SetTimer(std::ptr::null_mut(), 0, LIVENESS_CHECK_MS, None) };
    let mut message: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
        if message.message == WM_TIMER {
            armed = rearm_if_lost(armed, own, feed);
        }
    }
    armed.unhook();
    feed.refused(Unobservable::Failed);
}

fn rearm_if_lost(armed: LowLevelHooks, own: Option<bool>, feed: &Feed) -> LowLevelHooks {
    let Some(input) = hooks::last_input_tick() else {
        return armed;
    };
    if !unseen(input, SEEN.load(Ordering::Relaxed)) || !hooks::foreground_reaches_hooks(own) {
        return armed;
    }
    match LowLevelHooks::arm(keyboard_hook, mouse_hook, MouseHook::Required) {
        Ok(fresh) => {
            armed.unhook();
            HELD.with_borrow_mut(|held| *held = Held::default());
            SEEN.store(input, Ordering::Relaxed);
            feed.live(true);
            fresh
        }
        Err(message) => {
            log::warn!("re-arming the press hooks failed: {message}");
            armed
        }
    }
}

fn unseen(input: u32, seen: u32) -> bool {
    let gap = input.wrapping_sub(seen);
    gap > UNSEEN_SLACK_MS && gap < u32::MAX / 2
}

fn note(press: Press, time: u32, escape: bool) {
    if let Some(feed) = FEED.get() {
        let age = unsafe { GetTickCount() }.wrapping_sub(time);
        feed.note(press, Duration::from_millis(u64::from(age)), escape);
    }
}

fn is_button_press(message: u32) -> bool {
    matches!(
        message,
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
    )
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let time = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) }.time;
        SEEN.store(time, Ordering::Relaxed);
        if is_button_press(wparam as u32) {
            note(Press::Pointer, time, false);
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let event = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        SEEN.store(event.time, Ordering::Relaxed);
        let pressed = HELD.with_borrow_mut(|held| held.press(wparam as u32, event.vkCode));
        if let Some(escape) = pressed {
            note(Press::Key, event.time, escape);
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL};

    #[test]
    fn a_held_key_counts_once_and_a_modifier_never() {
        let a = 0x41;
        let escape = u32::from(VK_ESCAPE);
        let shift = u32::from(VK_LSHIFT);
        let mut held = Held::default();
        let steps = [
            ("first press", WM_KEYDOWN, a, Some(false)),
            ("auto-repeat", WM_KEYDOWN, a, None),
            ("release", WM_KEYUP, a, None),
            ("pressed again", WM_KEYDOWN, a, Some(false)),
            ("escape", WM_SYSKEYDOWN, escape, Some(true)),
            ("a modifier", WM_KEYDOWN, shift, None),
            ("out of range", WM_KEYDOWN, 300, None),
        ];
        for (step, message, key, expected) in steps {
            assert_eq!(held.press(message, key), expected, "step: {step}");
        }
    }

    #[test]
    fn only_button_presses_count_as_pointer_presses() {
        let cases = [
            (WM_LBUTTONDOWN, true),
            (WM_RBUTTONDOWN, true),
            (WM_MBUTTONDOWN, true),
            (WM_XBUTTONDOWN, true),
            (WM_LBUTTONUP, false),
            (WM_MOUSEMOVE, false),
            (WM_MOUSEWHEEL, false),
        ];
        for (message, expected) in cases {
            assert_eq!(is_button_press(message), expected, "message={message:#x}");
        }
    }

    #[test]
    fn input_the_hooks_missed_for_longer_than_the_slack_means_they_were_removed() {
        let cases = [
            (10_000, 10_000, false),
            (10_400, 10_000, false),
            (11_000, 10_000, true),
            (9_000, 10_000, false),
            (200, u32::MAX - 1_000, true),
        ];
        for (input, seen, expected) in cases {
            assert_eq!(unseen(input, seen), expected, "input={input} seen={seen}");
        }
    }
}
