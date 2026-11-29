//! macOS sends opened files and magnet links as Apple Events, not as program arguments.
//! winit owns the application delegate, so we register Apple Event handlers instead.

use std::sync::{Arc, OnceLock};

use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AllocAnyThread};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol,
    NSString,
};
use parking_lot::Mutex;

const fn four_cc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const K_INTERNET_EVENT_CLASS: u32 = four_cc(b"GURL");
const K_AE_GET_URL: u32 = four_cc(b"GURL");
const K_CORE_EVENT_CLASS: u32 = four_cc(b"aevt");
const K_AE_OPEN_DOCUMENTS: u32 = four_cc(b"odoc");
const KEY_DIRECT_OBJECT: u32 = four_cc(b"----");

struct Target {
    queue: Arc<Mutex<Vec<String>>>,
    ctx: Option<egui::Context>,
}

static TARGET: OnceLock<Mutex<Target>> = OnceLock::new();

fn deliver(items: Vec<String>) {
    if items.is_empty() {
        return;
    }
    if let Some(t) = TARGET.get() {
        let t = t.lock();
        t.queue.lock().extend(items);
        if let Some(ctx) = &t.ctx {
            ctx.request_repaint();
        }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "OpenTorrentAppleEventHandler"]
    struct Handler;

    unsafe impl NSObjectProtocol for Handler {}

    impl Handler {
        #[unsafe(method(handleGetURL:withReply:))]
        fn handle_get_url(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let url = event
                .paramDescriptorForKeyword(KEY_DIRECT_OBJECT)
                .and_then(|d| d.stringValue())
                .map(|s| s.to_string());
            deliver(url.into_iter().collect());
        }

        #[unsafe(method(handleOpenDocuments:withReply:))]
        fn handle_open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let mut items = Vec::new();
            if let Some(list) = event.paramDescriptorForKeyword(KEY_DIRECT_OBJECT) {
                let n = list.numberOfItems();
                // A single file can come as one descriptor instead of a list.
                let descs: Vec<Retained<NSAppleEventDescriptor>> = if n == 0 {
                    vec![list]
                } else {
                    (1..=n).filter_map(|i| list.descriptorAtIndex(i)).collect()
                };
                for d in descs {
                    if let Some(path) = d.fileURLValue().and_then(|u| u.path()) {
                        items.push(path.to_string());
                    }
                }
            }
            deliver(items);
        }

        /// AppKit installs its default handlers while it launches. This runs after that
        /// and before AppKit sends the launch events, so the launch file is not lost.
        #[unsafe(method(appWillFinishLaunching:))]
        fn app_will_finish_launching(&self, _note: &NSNotification) {
            register(self);
        }
    }
);

impl Handler {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// The single handler object. It is leaked on purpose: it must live for the whole process.
static HANDLER: OnceLock<usize> = OnceLock::new();

fn handler() -> &'static Handler {
    let ptr = *HANDLER.get_or_init(|| Retained::into_raw(Handler::new()) as usize);
    // SAFETY: the pointer comes from Retained::into_raw and is never released.
    unsafe { &*(ptr as *const Handler) }
}

fn register(handler: &Handler) {
    let mgr = NSAppleEventManager::sharedAppleEventManager();
    let obj: &AnyObject = handler;
    // SAFETY: the selectors exist on Handler with the (event, reply) signature that
    // NSAppleEventManager expects. The handler is kept alive for the whole process.
    unsafe {
        mgr.setEventHandler_andSelector_forEventClass_andEventID(
            obj,
            sel!(handleGetURL:withReply:),
            K_INTERNET_EVENT_CLASS,
            K_AE_GET_URL,
        );
        mgr.setEventHandler_andSelector_forEventClass_andEventID(
            obj,
            sel!(handleOpenDocuments:withReply:),
            K_CORE_EVENT_CLASS,
            K_AE_OPEN_DOCUMENTS,
        );
    }
}

/// Call early in main, before the event loop starts, so launch events are not lost.
pub fn install_early(queue: Arc<Mutex<Vec<String>>>) {
    if TARGET.set(Mutex::new(Target { queue, ctx: None })).is_err() {
        return;
    }
    let h = handler();
    register(h);
    let name = NSString::from_str("NSApplicationWillFinishLaunchingNotification");
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: the selector exists on Handler and takes one NSNotification argument.
    unsafe {
        center.addObserver_selector_name_object(h, sel!(appWillFinishLaunching:), Some(&name), None);
    }
}

/// Call after the event loop exists. AppKit installs its own handlers when it finishes
/// launching, so register ours again and connect the repaint signal.
pub fn install_late(ctx: egui::Context) {
    if let Some(t) = TARGET.get() {
        t.lock().ctx = Some(ctx);
        register(handler());
    }
}
