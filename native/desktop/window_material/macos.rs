use super::Material;
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSUserInterfaceItemIdentification, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindowOrderingMode,
};
use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[derive(Default)]
pub(super) struct Backdrop {
    effect: Option<Retained<NSVisualEffectView>>,
}

impl Backdrop {
    pub(super) fn apply(&mut self, frame: &eframe::Frame, requested: Material) -> bool {
        let Ok(handle) = frame.window_handle() else {
            return false;
        };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return false;
        };
        let Some(main) = MainThreadMarker::new() else {
            return false;
        };
        // The frame borrows this live AppKit content view for the call on the main thread.
        let content = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let Some(window) = content.window() else {
            return false;
        };
        let material = match requested {
            Material::None => {
                if let Some(effect) = self.effect.take() {
                    effect.removeFromSuperview();
                }
                window.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
                window.setOpaque(true);
                return true;
            }
            Material::Mica => NSVisualEffectMaterial::UnderWindowBackground,
            Material::Acrylic => NSVisualEffectMaterial::HUDWindow,
            Material::Tabbed => NSVisualEffectMaterial::Sidebar,
        };
        // winit casts NSWindow.contentView back to its own class. Place the visual
        // effect below that view, preserving the GL surface, responder and child webviews.
        let effect = if let Some(effect) = &self.effect {
            effect
        } else {
            // No view hierarchy mutation occurs between obtaining and using this parent.
            let Some(parent) = (unsafe { content.superview() }) else {
                return false;
            };
            let view =
                NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(main), content.frame());
            view.setIdentifier(Some(objc2_foundation::ns_string!(
                "pi-theme-window-material"
            )));
            view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            view.setState(NSVisualEffectState::FollowsWindowActiveState);
            parent.addSubview_positioned_relativeTo(
                &view,
                NSWindowOrderingMode::Below,
                Some(content),
            );
            self.effect.insert(view)
        };
        effect.setMaterial(material);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setOpaque(false);
        true
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        if let Some(effect) = self.effect.take() {
            effect.removeFromSuperview();
        }
    }
}
