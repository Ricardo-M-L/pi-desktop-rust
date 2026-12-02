use anyhow::Result;
use eframe::egui::Key;
use webview2_com::{AcceleratorKeyPressedEventHandler, Microsoft::Web::WebView2::Win32::*};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use wry::{WebView, WebViewExtWindows};

pub(super) struct Listener {
    controller: ICoreWebView2Controller,
    token: i64,
}

impl Listener {
    pub(super) fn attach(
        view: &WebView,
        dispatch: impl Fn(Key, bool, bool, bool) -> bool + 'static,
    ) -> Result<Self> {
        let controller = view.controller();
        let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else {
                return Ok(());
            };
            unsafe {
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                args.KeyEventKind(&mut kind)?;
                if !matches!(
                    kind,
                    COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        | COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                ) {
                    return Ok(());
                }
                let mut vk = 0;
                args.VirtualKey(&mut vk)?;
                let ctrl = GetKeyState(i32::from(VK_CONTROL)) < 0;
                let shift = GetKeyState(i32::from(VK_SHIFT)) < 0;
                let alt = GetKeyState(i32::from(VK_MENU)) < 0;
                let key = match vk as u16 {
                    VK_F5 => Some(Key::F5),
                    VK_LEFT => Some(Key::ArrowLeft),
                    VK_RIGHT => Some(Key::ArrowRight),
                    _ if ctrl && !alt => translated_key(vk, shift),
                    _ => None,
                };
                if key.is_some_and(|k| dispatch(k, ctrl, shift, alt)) {
                    args.SetHandled(true)?;
                }
            }
            Ok(())
        }));
        let mut token = 0;
        unsafe {
            controller.add_AcceleratorKeyPressed(&handler, &mut token)?;
        }
        Ok(Self { controller, token })
    }
}

fn translated_key(vk: u32, shift: bool) -> Option<Key> {
    let mut state = [0u8; 256];
    state[usize::from(VK_SHIFT)] = if shift { 0x80 } else { 0 };
    let mut chars = [0u16; 4];
    // Flag 4 reads the current layout without changing its dead-key composition state.
    let len = unsafe {
        ToUnicode(
            vk,
            MapVirtualKeyW(vk, MAPVK_VK_TO_VSC),
            state.as_ptr(),
            chars.as_mut_ptr(),
            chars.len() as i32,
            4,
        )
    };
    if len != 1 {
        return None;
    }
    let ch = char::from_u32(u32::from(chars[0]))?;
    Key::from_name(ch.encode_utf8(&mut [0; 4]))
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = unsafe { self.controller.remove_AcceleratorKeyPressed(self.token) };
    }
}
