// This Node-API test driver posts key events inside the reference application's own window.
#import <AppKit/AppKit.h>
#include <node_api.h>
#include <string.h>

static napi_value post(napi_env env, napi_callback_info info) {
    size_t argc = 4;
    napi_value args[4];
    uint32_t code, flags;
    char raw[8];
    size_t length;
    void *bytes, *nativeView;
    size_t bytesLength;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 4 ||
        napi_get_buffer_info(env, args[0], &bytes, &bytesLength) != napi_ok || bytesLength != sizeof nativeView ||
        napi_get_value_uint32(env, args[1], &code) != napi_ok || code > 127 ||
        napi_get_value_string_utf8(env, args[2], raw, sizeof raw, &length) != napi_ok || length == 0 || length >= sizeof raw ||
        napi_get_value_uint32(env, args[3], &flags) != napi_ok || flags > 3) {
        napi_throw_type_error(env, NULL, "Expected the BrowserWindow handle, key code, character and modifier flags");
        return NULL;
    }
    if (!NSThread.isMainThread) {
        napi_throw_error(env, NULL, "AppKit keys require the main thread");
        return NULL;
    }
    // Electron documents getNativeWindowHandle() as an NSView pointer on macOS.
    memcpy(&nativeView, bytes, sizeof nativeView);
    NSWindow *window = ((__bridge NSView *)nativeView).window;
    if (!window) {
        napi_throw_error(env, NULL, "The reference BrowserWindow has no native NSWindow");
        return NULL;
    }
    NSString *text = [NSString stringWithUTF8String:raw];
    if (text.length != 1) {
        napi_throw_type_error(env, NULL, "Expected one AppKit key character");
        return NULL;
    }
    NSEventModifierFlags modifiers = ((flags & 1) ? NSEventModifierFlagCommand : 0) |
                                     ((flags & 2) ? NSEventModifierFlagShift : 0);
    NSEventType types[] = { NSEventTypeKeyDown, NSEventTypeKeyUp };
    for (unsigned i = 0; i < 2; i++) {
        NSEvent *key = [NSEvent keyEventWithType:types[i] location:NSZeroPoint modifierFlags:modifiers
            timestamp:0 windowNumber:window.windowNumber context:nil characters:text
            charactersIgnoringModifiers:text isARepeat:NO keyCode:(unsigned short)code];
        [NSApp postEvent:key atStart:NO];
    }
    napi_value result;
    napi_get_undefined(env, &result);
    return result;
}

NAPI_MODULE_INIT() {
    napi_value fn;
    if (napi_create_function(env, "post", NAPI_AUTO_LENGTH, post, NULL, &fn) != napi_ok) return NULL;
    return fn;
}
