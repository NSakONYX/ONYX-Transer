//! Calls the commands of `SystemPlugin.kt` directly. The way through Tauri needs an activity,
//! and there is none while the application only works in the background.
use std::sync::OnceLock;

use jni::errors::Error;
use jni::objects::{GlobalRef, JObject, JString};
use jni::{JNIEnv, JavaVM};

struct Bridge {
    vm: JavaVM,
    object: GlobalRef,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// `Bridge.connect` in `Bridge.kt`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_onyxtransfer_mobile_Bridge_connect(env: JNIEnv, this: JObject) {
    match env.get_java_vm().and_then(|vm| Ok((vm, env.new_global_ref(this)?))) {
        Ok((vm, object)) => {
            let _ = BRIDGE.set(Bridge { vm, object });
        }
        Err(error) => eprintln!("The functions of Android are not available: {error}"),
    }
}

/// Run a command and wait for its result in JSON. The main thread must not do this, because
/// some commands need it. The inner error is the one that the command has reported.
pub fn call(command: &str, data: &str) -> Result<Result<String, String>, String> {
    let bridge = BRIDGE.get().ok_or("The functions of Android are not available.")?;
    let mut env = bridge
        .vm
        .attach_current_thread_permanently()
        .map_err(|error| error.to_string())?;
    let answer = env.with_local_frame(8, |env| -> Result<String, Error> {
        let command = env.new_string(command)?;
        let data = env.new_string(data)?;
        let answer = env
            .call_method(
                &bridge.object,
                "call",
                "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[(&command).into(), (&data).into()],
            )?
            .l()?;
        Ok(env.get_string(&JString::from(answer))?.into())
    });
    let answer = answer.map_err(|error| {
        // The thread could not call anything else before.
        let _ = env.exception_clear();
        error.to_string()
    })?;
    Ok(match answer.strip_prefix('+') {
        Some(result) => Ok(result.to_owned()),
        None => Err(answer.get(1..).unwrap_or_default().to_owned()),
    })
}
