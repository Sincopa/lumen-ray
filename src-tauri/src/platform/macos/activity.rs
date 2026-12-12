use objc2::{
    rc::{autoreleasepool, Retained},
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use std::sync::Mutex;

struct Activity(Retained<ProtocolObject<dyn NSObjectProtocol>>);
unsafe impl Send for Activity {}

static ACTIVITY: Mutex<Option<Activity>> = Mutex::new(None);

pub fn keep_active(active: bool) {
    let Ok(mut held) = ACTIVITY.lock() else {
        return;
    };
    if active == held.is_some() {
        return;
    }
    autoreleasepool(|_| {
        let info = NSProcessInfo::processInfo();
        if let Some(Activity(token)) = held.take() {
            // SAFETY: the token came from `beginActivityWithOptions:reason:`.
            unsafe { info.endActivity(&token) };
            log::info!("App Nap allowed again: no connection is active");
        } else {
            let reason = NSString::from_str("Lumen keeps the VPN connection running");
            let token = info.beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
                &reason,
            );
            *held = Some(Activity(token));
            log::info!("App Nap held off while the connection is active");
        }
    });
}
