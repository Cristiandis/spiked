use crate::{android, route::{self, Page}};
use nxrs::alloc::{format, string::String};

type Bind = extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JString, jni::JObject) -> jni::JObject;
type Fire = extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JString, jni::JString);

const CLASS: jni::JClass = 1 as jni::JClass;
const KEYS: [&core::ffi::CStr; 2] = [c"BrowserService.OpenBrowserWindow", c"BrowserService.SendCommand"];

fn export(name: &str) -> Option<*const u8> {
    android::export_symbol(&format!("Java_com_roblox_engine_jni_memstorage_MemStorage_{name}")).map(|at| at as *const u8)
}

type ProtocolString = extern "C" fn(*const jni::JNIEnv, jni::JClass) -> jni::JString;
type MessageId = extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JString, jni::JString) -> jni::JString;
type SetHandler = extern "C" fn(*const jni::JNIEnv, jni::JObject, jni::JString, jni::JString, jni::JObject);
type Subscribe = extern "C" fn(*const jni::JNIEnv, jni::JObject, jni::JString, jni::JObject, u8) -> jni::JObject;
type Initialize = extern "C" fn(*const jni::JNIEnv, jni::JClass);
type Publish = extern "C" fn(*const jni::JNIEnv, jni::JObject, jni::JString, jni::JString);

const MESSAGE_BUS: &str = "com/roblox/universalapp/messagebus/MessageBus";

fn web_view(name: &str) -> Option<*const u8> {
    android::export_symbol(&format!("Java_com_roblox_protocols_webview_WebViewProtocol_{name}")).map(|at| at as *const u8)
}

fn message_bus(name: &str) -> Option<*const u8> {
    android::export_symbol(&format!("Java_com_roblox_universalapp_messagebus_MessageBus_{name}")).map(|at| at as *const u8)
}

fn protocol_string(name: &str) -> Option<jni::JString> {
    let function: ProtocolString = unsafe { core::mem::transmute(web_view(name)?) };
    Some(function(jni::new_environment(), CLASS))
}

fn message_id(method: &str) -> Option<jni::JString> {
    let function: MessageId = unsafe { core::mem::transmute(message_bus("getMessageId")?) };
    Some(function(jni::new_environment(), CLASS, protocol_string("getProtocolName")?, protocol_string(method)?))
}

fn register_web_view() -> Option<()> {
    let set_handler: SetHandler = unsafe { core::mem::transmute(message_bus("setRequestHandlerRaw")?) };
    let subscribe: Subscribe = unsafe { core::mem::transmute(message_bus("doSubscribeRaw")?) };
    let initialize: Initialize = unsafe { core::mem::transmute(web_view("initializeAndroidWebViewProtocol")?) };
    let bus = jni::new_instance(MESSAGE_BUS);
    let handler = jni::new_instance("com/roblox/universalapp/messagebus/RequestHandlerRaw");
    set_handler(jni::new_environment(), bus, protocol_string("getProtocolName")?, protocol_string("getIsAvailableId")?, handler);
    let callback = jni::new_instance("com/roblox/universalapp/messagebus/RawCallback");
    jni::set_web_view_callback(callback);
    subscribe(jni::new_environment(), bus, message_id("getOpenWindowId")?, callback, 0);
    // Mocktail's logs show Roblox sending closeWindow after it is told the window
    // closed, so seeing this arrive tells whether our message got through.
    let close = jni::new_instance("com/roblox/universalapp/messagebus/RawCallback");
    jni::set_web_view_close_callback(close);
    subscribe(jni::new_environment(), bus, message_id("getCloseWindowId")?, close, 0);
    // Our own copy of the message we publish on close: if it arrives, the bus delivers it.
    let echo = jni::new_instance("com/roblox/universalapp/messagebus/RawCallback");
    jni::set_web_view_echo_callback(echo);
    subscribe(jni::new_environment(), bus, message_id("getHandleWindowCloseId")?, echo, 0);
    initialize(jni::new_environment(), CLASS);
    Some(())
}

fn close_web_view() -> Option<()> {
    let publish: Publish = unsafe { core::mem::transmute(message_bus("publishRaw")?) };
    let id = message_id("getHandleWindowCloseId")?;
    publish(jni::new_environment(), jni::new_instance(MESSAGE_BUS), id, jni::new_utf8(c"{}"));
    Some(())
}

pub fn bind() {
    // To find how the engine expects its web page to be closed.
    if register_web_view().is_none() {
        crate::log::line("browser: WebViewProtocol exports missing");
    }
    let Some(bind) = export("bind") else {
        crate::log::line("browser: MemStorage bind missing");
        return;
    };
    let bind: Bind = unsafe { core::mem::transmute(bind) };
    let env = jni::new_environment();
    for key in KEYS {
        let callback = jni::new_instance("com/roblox/engine/jni/memstorage/Callback");
        bind(env, CLASS, jni::new_utf8(key), callback);
    }
}

pub enum Request {
    Open(Page),
    Close,
}

fn parse(payload: &str) -> Option<Request> {
    let url = if payload.starts_with('{') {
        let command: serde_json::Value = serde_json::from_str(payload).ok()?;
        match command["command"].as_str() {
            Some("close") => return Some(Request::Close),
            Some(name) if name != "open" => return None,
            _ => String::from(command["url"].as_str()?),
        }
    } else {
        String::from(payload)
    };
    route::classify(&url).map(Request::Open)
}

fn closed() {
    let Some(fire) = export("fire") else { return; };
    let fire: Fire = unsafe { core::mem::transmute(fire) };
    fire(jni::new_environment(), CLASS, jni::new_utf8(c"BrowserService.BrowserWindowClosed"), jni::new_utf8(c""));
}

/// Tells the engine its web window is gone.
pub fn finish() {
    closed();
    let _ = close_web_view();
    back();
}

/// Presses Android's Back for the engine: the app's page behind the web window
/// stays blank after the close message alone.
fn back() {
    let Some(address) = android::export_symbol("Java_com_roblox_engine_jni_NativeGLInterface_nativeHandleBackPressed") else {
        crate::log::line("browser: nativeHandleBackPressed missing");
        return;
    };
    // The Java signature is not known. Passing only the two standard JNI
    // arguments assumes it takes none of its own.
    let handle: extern "C" fn(*const jni::JNIEnv, jni::JClass) -> u64 =
        unsafe { core::mem::transmute(address as *const u8) };
    handle(jni::new_environment(), CLASS);
}

pub fn take() -> Option<Request> {
    let mut buffer = [0u8; jni::OVERLAY_URL_CAPACITY];
    let length = jni::take_native_overlay(&mut buffer)?;
    let request = core::str::from_utf8(&buffer[..length]).ok().and_then(parse);
    match &request {
        Some(Request::Open(Page::Link { url })) => crate::log::line(&format!(
            "browser: QR code for {}",
            url.split(['?', '#']).next().unwrap_or("")
        )),
        Some(Request::Close) => {}
        None => crate::log::line("browser: unsupported request"),
        _ => {}
    }
    request
}
