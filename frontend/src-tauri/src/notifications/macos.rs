use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotificationDefaultActionIdentifier, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::ptr::NonNull;
use tauri::AppHandle;

use super::Permission;

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "OnyxNotificationDelegate"]
    #[ivars = AppHandle]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion: &DynBlock<dyn Fn()>,
        ) {
            let default = unsafe { UNNotificationDefaultActionIdentifier };
            if *response.actionIdentifier() == *default {
                let id = response.notification().request().identifier();
                super::open(self.ivars(), &id.to_string());
            }
            completion.call(());
        }
    }
);

impl Delegate {
    fn new(app: AppHandle) -> Retained<Self> {
        let this = Self::alloc().set_ivars(app);
        unsafe { msg_send![super(this), init] }
    }
}

// The notification center throws an exception outside an application bundle,
// which is how development builds run.
fn center() -> Option<Retained<UNUserNotificationCenter>> {
    static BUNDLED: OnceLock<bool> = OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            !tauri::is_dev() && NSBundle::mainBundle().bundleIdentifier().is_some()
        })
        .then(UNUserNotificationCenter::currentNotificationCenter)
}

pub fn initialize(app: &AppHandle) {
    let Some(center) = center() else { return };
    let delegate = Delegate::new(app.clone());
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center keeps a weak reference and the app never replaces it.
    std::mem::forget(delegate);
    // Requests from an earlier run have expired.
    center.removeAllDeliveredNotifications();
}

pub fn show(_: &AppHandle, id: String, title: &'static str, body: &'static str) {
    let Some(center) = center() else { return };
    // The system asks the user once and then answers from the saved choice.
    let handler = RcBlock::new(move |granted: Bool, _: *mut NSError| {
        if !granted.as_bool() {
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&id),
            &content,
            None,
        );
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, None);
    });
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert,
        &handler,
    );
}

pub fn withdraw(_: &AppHandle, id: String) {
    if let Some(center) = center() {
        let ids = NSArray::from_retained_slice(&[NSString::from_str(&id)]);
        center.removePendingNotificationRequestsWithIdentifiers(&ids);
        center.removeDeliveredNotificationsWithIdentifiers(&ids);
    }
}

pub fn permission(_: &AppHandle) -> Permission {
    let Some(center) = center() else {
        return Permission::Unavailable;
    };
    let (sender, receiver) = mpsc::channel();
    let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = sender.send(status);
    });
    center.getNotificationSettingsWithCompletionHandler(&handler);
    match receiver.recv_timeout(Duration::from_secs(3)) {
        Ok(UNAuthorizationStatus::Denied) => Permission::Blocked,
        // An undecided user is asked when the first request arrives.
        Ok(_) => Permission::Allowed,
        Err(_) => Permission::Unavailable,
    }
}
