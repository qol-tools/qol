use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use objc2_foundation::NSString;

pub(super) fn pid_of(bundle_id: &str) -> Option<i32> {
    objc2::rc::autoreleasepool(|_| {
        let bundle_id = NSString::from_str(bundle_id);
        let running =
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle_id).to_vec();
        running
            .first()
            .map(|app| app.processIdentifier())
            .filter(|pid| *pid > 0)
    })
}

pub(super) fn activate(pid: i32) -> bool {
    objc2::rc::autoreleasepool(|_| {
        #[allow(deprecated)]
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid).is_some_and(|app| {
            app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps)
        })
    })
}
