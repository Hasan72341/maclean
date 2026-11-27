//! The realtime agent's Mach service, built directly on Apple's libxpc.
//!
//! The agent runs as a launchd LaunchAgent that declares the service in its
//! `MachServices` dictionary. This module accepts incoming connections, answers
//! one request per message, and keeps the process alive while FSEvents does the
//! actual watching (see [`crate::monitor_engine`]).
//!
//! The wire format is deliberately small: a message carries a JSON request in
//! the `"request"` string, and the reply carries a JSON answer in the
//! `"response"` string. The agent's models are already JSON, so nothing is
//! translated twice.

use crate::monitor_engine::MonitorEngine;
use crate::monitor_protocol::MACH_SERVICE_NAME;
use block::ConcreteBlock;
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Arc;

#[link(name = "xpc")]
extern "C" {
    fn xpc_connection_create_mach_service(
        name: *const c_char,
        target_queue: *mut c_void,
        flags: u64,
    ) -> *mut c_void;
    fn xpc_connection_set_event_handler(connection: *mut c_void, handler: *const c_void);
    fn xpc_connection_resume(connection: *mut c_void);
    fn xpc_connection_cancel(connection: *mut c_void);
    fn xpc_connection_send_message(connection: *mut c_void, message: *mut c_void);
    fn xpc_connection_send_message_with_reply(
        connection: *mut c_void,
        message: *mut c_void,
        queue: *mut c_void,
        handler: *const c_void,
    );
    fn xpc_dictionary_create(
        keys: *const *const c_char,
        values: *const *mut c_void,
        count: usize,
    ) -> *mut c_void;
    fn xpc_dictionary_create_reply(original: *mut c_void) -> *mut c_void;
    fn xpc_dictionary_get_string(dictionary: *mut c_void, key: *const c_char) -> *const c_char;
    fn xpc_dictionary_set_string(dictionary: *mut c_void, key: *const c_char, value: *const c_char);
    fn xpc_get_type(object: *mut c_void) -> *const c_void;
    fn xpc_release(object: *mut c_void);
    fn xpc_retain(object: *mut c_void) -> *mut c_void;

    static _xpc_type_error: u8;
    static _xpc_type_dictionary: u8;

    fn dispatch_main() -> !;
    fn dispatch_get_global_queue(identifier: i64, flags: u64) -> *mut c_void;
    fn dispatch_semaphore_create(value: i64) -> *mut c_void;
    fn dispatch_semaphore_signal(semaphore: *mut c_void) -> i64;
    fn dispatch_semaphore_wait(semaphore: *mut c_void, timeout: u64) -> i64;
    fn dispatch_time(when: u64, delta: i64) -> u64;
}

/// `XPC_CONNECTION_MACH_SERVICE_LISTENER`: the process owns the name.
const XPC_CONNECTION_MACH_SERVICE_LISTENER: u64 = 1;

fn is_error(object: *mut c_void) -> bool {
    unsafe { xpc_get_type(object) == &_xpc_type_error as *const u8 as *const c_void }
}

fn is_dictionary(object: *mut c_void) -> bool {
    unsafe { xpc_get_type(object) == &_xpc_type_dictionary as *const u8 as *const c_void }
}

#[derive(Deserialize)]
struct Request {
    command: String,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    sentinel: Option<bool>,
}

#[derive(Serialize)]
struct Response {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Response {
    fn data<T: Serialize>(value: T) -> Response {
        match serde_json::to_value(value) {
            Ok(data) => Response { ok: true, data: Some(data), error: None },
            Err(error) => Response::error(error.to_string()),
        }
    }

    fn error(message: impl Into<String>) -> Response {
        Response { ok: false, data: None, error: Some(message.into()) }
    }
}

fn handle_request(engine: &MonitorEngine, request: Request) -> Response {
    match request.command.as_str() {
        "status" => Response::data(engine.status()),
        "alerts" => Response::data(engine.alerts()),
        "start" => match engine.start() {
            Ok(message) => Response::data(message),
            Err(error) => Response::error(error),
        },
        "stop" => {
            engine.stop();
            Response::data("Monitoring stopped.")
        }
        "clearAlerts" => {
            engine.clear_alerts();
            Response::data(engine.alerts())
        }
        "setSentinel" => {
            engine.set_sentinel(request.sentinel.unwrap_or(false));
            Response::data(engine.status())
        }
        "scan" => {
            let paths = if request.paths.is_empty() {
                engine.status().watched_paths
            } else {
                request.paths
            };
            Response::data(engine.scan_paths(&paths))
        }
        "quarantine" => match (request.path.as_deref(), request.reason.as_deref()) {
            (Some(path), Some(reason)) => match engine.quarantine(path, reason) {
                Ok(record) => Response::data(record),
                Err(error) => Response::error(error),
            },
            _ => Response::error("quarantine needs a path and a reason"),
        },
        "ping" => Response::data("pong"),
        other => Response::error(format!("unknown command: {}", other)),
    }
}

/// Registers the Mach service and runs forever. The process must have been
/// started by launchd with the service listed in `MachServices`.
pub fn serve(engine: Arc<MonitorEngine>) -> ! {
    unsafe {
        let name = CString::new(MACH_SERVICE_NAME).unwrap_or_default();
        let listener = xpc_connection_create_mach_service(
            name.as_ptr(),
            std::ptr::null_mut(),
            XPC_CONNECTION_MACH_SERVICE_LISTENER,
        );
        if listener.is_null() {
            engine.log("could not create the XPC Mach service");
            eprintln!(
                "maclean-monitor: could not create the XPC Mach service {}",
                MACH_SERVICE_NAME
            );
            std::process::exit(1);
        }

        let handler_engine = Arc::clone(&engine);
        let handler = ConcreteBlock::new(move |event: *mut c_void| {
            on_listener_event(&handler_engine, event);
        })
        .copy();
        xpc_connection_set_event_handler(listener, &*handler as *const _ as *const c_void);
        xpc_connection_resume(listener);
        engine.log(&format!("XPC service {} registered", MACH_SERVICE_NAME));

        dispatch_main()
    }
}

unsafe fn on_listener_event(engine: &Arc<MonitorEngine>, event: *mut c_void) {
    if event.is_null() {
        return;
    }
    if is_error(event) {
        engine.log("the XPC listener received an error");
        return;
    }

    // A new peer. Keep it for the life of the process and answer its messages.
    let connection = xpc_retain(event);
    let handler_engine = Arc::clone(engine);
    let address = connection as usize;
    let handler = ConcreteBlock::new(move |message: *mut c_void| {
        on_connection_event(&handler_engine, address as *mut c_void, message);
    })
    .copy();
    xpc_connection_set_event_handler(connection, &*handler as *const _ as *const c_void);
    xpc_connection_resume(connection);
}

unsafe fn on_connection_event(
    engine: &Arc<MonitorEngine>,
    connection: *mut c_void,
    message: *mut c_void,
) {
    if message.is_null() {
        return;
    }
    if is_error(message) {
        xpc_connection_cancel(connection);
        return;
    }
    if !is_dictionary(message) {
        return;
    }

    let request_pointer = xpc_dictionary_get_string(message, c"request".as_ptr());
    let response = if request_pointer.is_null() {
        Response::error("missing request")
    } else {
        let text = CStr::from_ptr(request_pointer).to_string_lossy();
        match serde_json::from_str::<Request>(&text) {
            Ok(request) => handle_request(engine, request),
            Err(error) => Response::error(format!("bad request: {}", error)),
        }
    };

    let encoded = serde_json::to_string(&response)
        .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"could not encode the answer\"}".to_string());
    let reply = xpc_dictionary_create_reply(message);
    if reply.is_null() {
        return;
    }
    if let Ok(text) = CString::new(encoded) {
        xpc_dictionary_set_string(reply, c"response".as_ptr(), text.as_ptr());
        xpc_connection_send_message(connection, reply);
    }
    xpc_release(reply);
}

/// A one-shot client, used by `maclean-monitor --probe` to check the running
/// agent without the app. The synchronous reply call is not safe off a
/// dispatch queue, so this waits on a semaphore instead.
pub fn probe(request: &serde_json::Value) -> Result<String, String> {
    let encoded = serde_json::to_string(request).map_err(|error| error.to_string())?;
    unsafe {
        let name = CString::new(MACH_SERVICE_NAME).unwrap_or_default();
        let connection =
            xpc_connection_create_mach_service(name.as_ptr(), std::ptr::null_mut(), 0);
        if connection.is_null() {
            return Err("could not create the XPC connection".to_string());
        }

        // A connection needs an event handler; errors are ignored here and
        // surface as the timeout or the empty reply.
        let events = ConcreteBlock::new(|_event: *mut c_void| {}).copy();
        xpc_connection_set_event_handler(connection, &*events as *const _ as *const c_void);
        xpc_connection_resume(connection);

        let message = xpc_dictionary_create(std::ptr::null(), std::ptr::null(), 0);
        if message.is_null() {
            xpc_connection_cancel(connection);
            xpc_release(connection);
            return Err("could not create the XPC message".to_string());
        }
        let text = CString::new(encoded).unwrap_or_default();
        xpc_dictionary_set_string(message, c"request".as_ptr(), text.as_ptr());

        let semaphore = dispatch_semaphore_create(0);
        let answer: Arc<std::sync::Mutex<Option<Result<String, String>>>> =
            Arc::new(std::sync::Mutex::new(None));
        let slot = Arc::clone(&answer);
        let semaphore_address = semaphore as usize;
        let reply = ConcreteBlock::new(move |object: *mut c_void| {
            let value = if is_error(object) {
                Err("the monitor is not running".to_string())
            } else {
                let pointer = xpc_dictionary_get_string(object, c"response".as_ptr());
                if pointer.is_null() {
                    Err("the monitor sent no answer".to_string())
                } else {
                    Ok(CStr::from_ptr(pointer).to_string_lossy().into_owned())
                }
            };
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(value);
            }
            dispatch_semaphore_signal(semaphore_address as *mut c_void);
        })
        .copy();

        xpc_connection_send_message_with_reply(
            connection,
            message,
            dispatch_get_global_queue(0, 0),
            &*reply as *const _ as *const c_void,
        );
        xpc_release(message);

        let timeout = dispatch_time(0, 10_000_000_000);
        let timed_out = dispatch_semaphore_wait(semaphore, timeout) != 0;

        let result = match answer.lock() {
            Ok(mut slot) => match slot.take() {
                Some(value) => value,
                None => Err("the monitor did not answer".to_string()),
            },
            Err(_) => Err("the monitor did not answer".to_string()),
        };
        let result = if timed_out {
            Err("the monitor did not answer".to_string())
        } else {
            result
        };

        xpc_connection_cancel(connection);
        xpc_release(connection);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_encode() {
        let encoded = serde_json::to_string(&Response::data("pong")).unwrap();
        assert_eq!(encoded, "{\"ok\":true,\"data\":\"pong\"}");

        let encoded = serde_json::to_string(&Response::error("nope")).unwrap();
        assert_eq!(encoded, "{\"ok\":false,\"error\":\"nope\"}");
    }

    #[test]
    fn requests_decode() {
        let request: Request =
            serde_json::from_str(r#"{"command":"scan","paths":["/tmp"]}"#).unwrap();
        assert_eq!(request.command, "scan");
        assert_eq!(request.paths, vec!["/tmp".to_string()]);
        assert!(request.path.is_none());

        let request: Request =
            serde_json::from_str(r#"{"command":"setSentinel","sentinel":true}"#).unwrap();
        assert_eq!(request.command, "setSentinel");
        assert_eq!(request.sentinel, Some(true));
    }
}
