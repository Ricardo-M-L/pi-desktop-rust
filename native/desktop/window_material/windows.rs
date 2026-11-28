use super::Material;
use std::sync::LazyLock;
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Graphics::Dwm::{
            DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW,
            DWMWA_SYSTEMBACKDROP_TYPE, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
        },
        System::SystemInformation::OSVERSIONINFOW,
        UI::Controls::MARGINS,
    },
};
use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};

static SUPPORTED: LazyLock<bool> = LazyLock::new(|| {
    let mut version = OSVERSIONINFOW::default();
    version.dwOSVersionInfoSize = size_of_val(&version) as u32;
    // RtlGetVersion reports the running kernel even without a compatibility manifest.
    unsafe {
        RtlGetVersion(&mut version) >= 0
            && version.dwMajorVersion >= 10
            && version.dwBuildNumber >= 22621
    }
});

pub(super) fn apply(frame: &eframe::Frame, requested: Material) -> bool {
    if !*SUPPORTED {
        return false;
    }
    let Ok(handle) = frame.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return false;
    };
    let hwnd = handle.hwnd.get() as _;
    let backdrop = match requested {
        Material::None => DWMSBT_NONE,
        Material::Mica => DWMSBT_MAINWINDOW,
        Material::Acrylic => DWMSBT_TRANSIENTWINDOW,
        Material::Tabbed => DWMSBT_TABBEDWINDOW,
    };
    let set = |value: i32| unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE as _,
            (&raw const value).cast(),
            size_of_val(&value) as _,
        )
    };
    let margin = if requested == Material::None { 0 } else { -1 };
    let margins = MARGINS {
        cxLeftWidth: margin,
        cxRightWidth: margin,
        cyTopHeight: margin,
        cyBottomHeight: margin,
    };
    // DWM borrows the active HWND and the fixed-size attributes synchronously.
    if set(backdrop) < 0 || unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) } < 0 {
        set(DWMSBT_NONE);
        unsafe { DwmExtendFrameIntoClientArea(hwnd, &MARGINS::default()) };
        return false;
    }
    true
}
