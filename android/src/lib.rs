//! fcop as an Android app: the NativeActivity loads this library and calls `android_main`
//! (android-activity, through winit). Everything else is in the fcop crate (`fcop::android`).

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    fcop::android::main(app);
}

/// Runs when the library is loaded, before the activity's onCreate starts android_main's
/// thread: that thread's stack must be large (`fcop::android::set_stack`).
#[cfg(target_os = "android")]
#[used]
#[unsafe(link_section = ".init_array")]
static INIT: extern "C" fn() = {
    extern "C" fn init() {
        fcop::android::set_stack();
    }
    init
};
