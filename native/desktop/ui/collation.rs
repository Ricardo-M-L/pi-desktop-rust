//! Use the host locale for names ordered by JavaScript localeCompare in the original UI.
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use std::sync::LazyLock;

fn system_locale() -> String {
    for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(s) = std::env::var(name)
            && !s.is_empty()
        {
            return s.split(['.', '@']).next().unwrap_or("").replace('_', "-");
        }
    }
    #[cfg(target_os = "macos")]
    {
        return objc2_foundation::NSLocale::currentLocale()
            .localeIdentifier()
            .to_string()
            .replace('_', "-");
    }
    #[cfg(windows)]
    {
        let mut locale = [0u16; 85];
        let n = unsafe {
            windows_sys::Win32::Globalization::GetUserDefaultLocaleName(
                locale.as_mut_ptr(),
                locale.len() as i32,
            )
        };
        if n > 1 {
            return String::from_utf16_lossy(&locale[..(n - 1) as usize]);
        }
    }
    #[cfg(not(target_os = "macos"))]
    String::new()
}
fn preferences() -> CollatorPreferences {
    system_locale()
        .parse()
        .ok()
        .and_then(|loc| CollatorPreferences::from_locale_strict(&loc).ok())
        .unwrap_or_default()
}

pub(crate) static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    Collator::try_new(preferences(), Default::default()).expect("compiled ICU collation data")
});

pub(crate) static BASE_COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    use icu_collator::options::{CollatorOptions, Strength};
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Primary);
    Collator::try_new(preferences(), options).expect("compiled ICU collation data")
});
