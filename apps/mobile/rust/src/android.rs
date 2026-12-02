//! NativeActivity exposes its Context through JNI. Keep platform references inside the call.
pub(crate) mod attachments;
use android_activity::AndroidApp;
use anyhow::Result;
use jni::{
    Env, JValue, JavaVM, jni_sig, jni_str,
    objects::{JObject, JString},
    refs::Global,
};

fn clipboard<'a>(env: &mut Env<'a>, activity: &JObject<'_>) -> Result<JObject<'a>> {
    let name = env.new_string("clipboard")?;
    Ok(env
        .call_method(
            activity,
            jni_str!("getSystemService"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
            &[JValue::Object(&name)],
        )?
        .l()?)
}

pub(crate) fn copy_text(app: &AndroidApp, text: &str) -> Result<()> {
    JavaVM::singleton()?.attach_current_thread(|env: &mut Env| -> Result<()> {
        let raw = app.activity_as_ptr().cast();
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        let manager = clipboard(env, &activity)?;
        let text = env.new_string(text)?;
        let label = env.new_string("pi Remote")?;
        let clip = env
            .call_static_method(
                jni_str!("android/content/ClipData"),
                jni_str!("newPlainText"),
                jni_sig!(
                    "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;"
                ),
                &[JValue::Object(&label), JValue::Object(&text)],
            )?
            .l()?;
        env.call_method(
            &manager,
            jni_str!("setPrimaryClip"),
            jni_sig!("(Landroid/content/ClipData;)V"),
            &[JValue::Object(&clip)],
        )?;
        Ok(())
    })
}

pub(crate) fn share_text(app: &AndroidApp, text: &str) -> Result<()> {
    JavaVM::singleton()?.attach_current_thread(|env: &mut Env| -> Result<()> {
        let raw = app.activity_as_ptr().cast();
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        let action = env.new_string("android.intent.action.SEND")?;
        let send = env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&action)],
        )?;
        let mime = env.new_string("text/plain")?;
        env.call_method(
            &send,
            jni_str!("setType"),
            jni_sig!("(Ljava/lang/String;)Landroid/content/Intent;"),
            &[JValue::Object(&mime)],
        )?;
        let extra = env.new_string("android.intent.extra.TEXT")?;
        let text = env.new_string(text)?;
        env.call_method(
            &send,
            jni_str!("putExtra"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;"),
            &[JValue::Object(&extra), JValue::Object(&text)],
        )?;
        let chooser = env
            .call_static_method(
                jni_str!("android/content/Intent"),
                jni_str!("createChooser"),
                jni_sig!(
                    "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;"
                ),
                &[JValue::Object(&send), JValue::Object(&JObject::null())],
            )?
            .l()?;
        env.call_method(
            &activity,
            jni_str!("startActivity"),
            jni_sig!("(Landroid/content/Intent;)V"),
            &[JValue::Object(&chooser)],
        )?;
        Ok(())
    })
}

pub(crate) fn pairing_text(app: &AndroidApp, from_clipboard: bool) -> Result<Option<String>> {
    JavaVM::singleton()?.attach_current_thread(|env: &mut Env| -> Result<_> {
        let raw = app.activity_as_ptr().cast();
        // The activity owns this global reference and lives through the callback.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        let text = if from_clipboard {
            let manager = clipboard(env, &activity)?;
            let clip = env
                .call_method(
                    &manager,
                    jni_str!("getPrimaryClip"),
                    jni_sig!("()Landroid/content/ClipData;"),
                    &[],
                )?
                .l()?;
            if clip.is_null()
                || env
                    .call_method(&clip, jni_str!("getItemCount"), jni_sig!("()I"), &[])?
                    .i()?
                    == 0
            {
                return Ok(None);
            }
            let item = env
                .call_method(
                    &clip,
                    jni_str!("getItemAt"),
                    jni_sig!("(I)Landroid/content/ClipData$Item;"),
                    &[JValue::Int(0)],
                )?
                .l()?;
            let chars = env
                .call_method(
                    &item,
                    jni_str!("getText"),
                    jni_sig!("()Ljava/lang/CharSequence;"),
                    &[],
                )?
                .l()?;
            if chars.is_null() {
                return Ok(None);
            }
            env.call_method(
                &chars,
                jni_str!("toString"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?
        } else {
            let intent = env
                .call_method(
                    activity,
                    jni_str!("getIntent"),
                    jni_sig!("()Landroid/content/Intent;"),
                    &[],
                )?
                .l()?;
            if intent.is_null() {
                return Ok(None);
            }
            env.call_method(
                &intent,
                jni_str!("getDataString"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?
        };
        if text.is_null() {
            return Ok(None);
        }
        let value = env.cast_local::<JString>(text)?.try_to_string(env)?;
        Ok(value.trim().starts_with("pidesk://pair#").then_some(value))
    })
}

mod vault;
pub(crate) fn identity(dir: &std::path::Path) -> Result<x25519_dalek::StaticSecret> {
    vault::identity(dir)
}

pub(crate) fn write_file(path: &std::path::Path, contents: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut tmp = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| anyhow::anyhow!("Invalid storage path"))?,
    )?;
    tmp.write_all(contents)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

/// NativeActivity may retain its initial native AssetManager across a uiMode change.
/// Read the Activity's current Resources during a rendered frame.
pub(crate) fn window_state(app: &AndroidApp) -> Result<(bool, i32)> {
    JavaVM::singleton()?.attach_current_thread(|env: &mut Env| -> Result<_> {
        let raw = app.activity_as_ptr().cast();
        // Borrow the Activity's global reference only for this JNI frame.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        let resources = env
            .call_method(
                &activity,
                jni_str!("getResources"),
                jni_sig!("()Landroid/content/res/Resources;"),
                &[],
            )?
            .l()?;
        let config = env
            .call_method(
                &resources,
                jni_str!("getConfiguration"),
                jni_sig!("()Landroid/content/res/Configuration;"),
                &[],
            )?
            .l()?;
        let mode = env
            .get_field(&config, jni_str!("uiMode"), jni::jni_sig!("I"))?
            .i()?;
        let bottom = env
            .call_method(activity, jni_str!("piVisibleBottom"), jni_sig!("()I"), &[])?
            .i()?;
        Ok((mode & 0x30 == 0x20, bottom))
    })
}

static STATUS_INSET: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

pub(crate) fn status_bar_inset() -> i32 {
    STATUS_INSET.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn update_system_bars(app: &AndroidApp, dark: bool, ctx: &eframe::egui::Context) {
    let activity = app.clone();
    let ctx = ctx.clone();
    app.run_on_java_main_thread(Box::new(move || {
        if let Err(error) = set_bar_appearance(&activity, dark) {
            eprintln!("Could not update Android system bar appearance: {error}");
        }
        ctx.request_repaint();
    }));
}

fn set_bar_appearance(app: &AndroidApp, dark: bool) -> Result<()> {
    JavaVM::singleton()?.attach_current_thread(|env: &mut Env| -> Result<_> {
        let raw = app.activity_as_ptr().cast();
        // AndroidApp retains the Activity for this main-thread callback.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        let window = env
            .call_method(
                activity,
                jni_str!("getWindow"),
                jni_sig!("()Landroid/view/Window;"),
                &[],
            )?
            .l()?;
        // Android 11 can retain the decor flags supplied by the launch theme even
        // after the insets controller changes. Keep both sources in agreement.
        let view = env
            .call_method(
                &window,
                jni_str!("getDecorView"),
                jni_sig!("()Landroid/view/View;"),
                &[],
            )?
            .l()?;
        let flags = env
            .call_method(
                &view,
                jni_str!("getSystemUiVisibility"),
                jni_sig!("()I"),
                &[],
            )?
            .i()?;
        // Preserve layout and immersive flags on Android 9 and 10.
        let mask = 0x2000 | 0x10;
        let flags = if dark { flags & !mask } else { flags | mask };
        // Let the native activity paint the background behind the status icons.
        // The content rectangle still reserves the system inset for controls.
        let flags = flags | 0x400; // LAYOUT_FULLSCREEN
        env.call_method(
            &view,
            jni_str!("setSystemUiVisibility"),
            jni_sig!("(I)V"),
            &[JValue::Int(flags)],
        )?;
        let sdk = env
            .get_static_field(
                jni_str!("android/os/Build$VERSION"),
                jni_str!("SDK_INT"),
                jni_sig!("I"),
            )?
            .i()?;
        if sdk >= 30 {
            let controller = env
                .call_method(
                    &window,
                    jni_str!("getInsetsController"),
                    jni_sig!("()Landroid/view/WindowInsetsController;"),
                    &[],
                )?
                .l()?;
            if !controller.is_null() {
                // APPEARANCE_LIGHT_STATUS_BARS | APPEARANCE_LIGHT_NAVIGATION_BARS
                let mask = 8 | 16;
                env.call_method(
                    &controller,
                    jni_str!("setSystemBarsAppearance"),
                    jni_sig!("(II)V"),
                    &[JValue::Int(if dark { 0 } else { mask }), JValue::Int(mask)],
                )?;
            }
        }
        let background = if dark { 0xff1f1f1fu32 } else { 0xffffffffu32 } as i32;
        env.call_method(
            &window,
            jni_str!("setStatusBarColor"),
            jni_sig!("(I)V"),
            &[JValue::Int(0)],
        )?;
        env.call_method(
            &window,
            jni_str!("setNavigationBarColor"),
            jni_sig!("(I)V"),
            &[JValue::Int(background)],
        )?;
        let insets = env
            .call_method(
                &view,
                jni_str!("getRootWindowInsets"),
                jni_sig!("()Landroid/view/WindowInsets;"),
                &[],
            )?
            .l()?;
        if !insets.is_null() {
            let top = env
                .call_method(&insets, jni_str!("getStableInsetTop"), jni_sig!("()I"), &[])?
                .i()?;
            STATUS_INSET.store(top, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    })
}
