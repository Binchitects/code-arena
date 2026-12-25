//! The bridge between the Android app's Java shell and its engine (`ca-phone`): five calls in, four out, each turned
//! into the other side's and nothing decided here. The Java side is `android/app/src/main/java/codearena/shell/Engine.java`:
//! the names of the five functions hold its package and class, so neither can be renamed.
//!
//! - Text goes as bytes of UTF-8, never as Java's strings, whose own encoding differs for emoji.
//! - One engine a process, in a `static`: no pointer goes to Java and back.
//! - No panic crosses into Java: each call runs in `catch_unwind`. The library is built with the profile `phone`, which
//!   unwinds; with `release` a panic would end the app.
//! - The callbacks come on the engine's thread `phone-calls` alone, which is made known to the Java machine once. They
//!   call methods of the object given at `start` and look up no class by name: from a thread Java did not make, that
//!   finds the system's classes only. An exception thrown in one is cleared; for `sign` and `wrap` it is a no.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ca_phone::{Engine, Key, Shell, Zeroizing};
use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::jlong;
use jni::{JNIEnv, JavaVM};

/// The engine that runs, if one does.
static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

fn engine() -> MutexGuard<'static, Option<Engine>> {
    ENGINE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The object given at `start` (`Engine.Calls`).
struct Calls {
    vm: JavaVM,
    object: GlobalRef,
}

impl Calls {
    /// Runs one callback with room for its local references, which are freed after. Whether it came back without an
    /// exception.
    fn call(&self, body: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<()>) -> bool {
        // The thread lives as long as the engine: known once, it stays known, and is let go when it ends.
        let Ok(mut env) = self.vm.attach_current_thread_permanently() else { return false };
        let object = self.object.as_obj();
        let done: jni::errors::Result<()> = env.with_local_frame(16, |env| body(env, object));
        let thrown = env.exception_check().unwrap_or(true);
        if thrown {
            let _ = env.exception_clear();
        }
        done.is_ok() && !thrown
    }

    /// A `sign` or a `wrap` that did not arrive is answered here: a no.
    fn no(&self, ask: u64) {
        if let Some(e) = engine().as_ref() {
            e.give(ask, None, "fault");
        }
    }
}

impl Shell for Calls {
    fn to_page(&self, lines: &str) {
        self.call(|env, o| {
            let bytes = env.byte_array_from_slice(lines.as_bytes())?;
            env.call_method(o, "toPage", "([B)V", &[JValue::Object(&bytes)]).map(drop)
        });
    }

    fn to_shell(&self, line: &str) {
        self.call(|env, o| {
            let bytes = env.byte_array_from_slice(line.as_bytes())?;
            env.call_method(o, "toShell", "([B)V", &[JValue::Object(&bytes)]).map(drop)
        });
    }

    fn sign(&self, ask: u64, key: Key, sheet: u64, text: &[u8]) {
        let came = self.call(|env, o| {
            // "who" and "yes" are the same bytes in Java's own encoding.
            let key = env.new_string(key.name())?;
            let text = env.byte_array_from_slice(text)?;
            let values = [
                JValue::Long(ask.cast_signed()),
                JValue::Object(&key),
                JValue::Long(sheet.cast_signed()),
                JValue::Object(&text),
            ];
            env.call_method(o, "sign", "(JLjava/lang/String;J[B)V", &values).map(drop)
        });
        if !came {
            self.no(ask);
        }
    }

    fn wrap(&self, ask: u64, open: bool, bytes: &[u8]) {
        let came = self.call(|env, o| {
            let bytes = env.byte_array_from_slice(bytes)?;
            let values = [JValue::Long(ask.cast_signed()), JValue::Bool(open.into()), JValue::Object(&bytes)];
            env.call_method(o, "wrap", "(JZ[B)V", &values).map(drop)
        });
        if !came {
            self.no(ask);
        }
    }
}

/// The bytes of an array; none for null.
fn bytes(env: &JNIEnv, array: &JByteArray) -> Option<Vec<u8>> {
    if array.as_raw().is_null() { None } else { env.convert_byte_array(array).ok() }
}

/// Runs a call of Java's. A panic in it does nothing more: the engine's own threads say their faults themselves.
fn held(call: impl FnOnce()) {
    let _ = catch_unwind(AssertUnwindSafe(call));
}

/// `static native void start(byte[] setup, Calls shell)`. One that runs already is ended first. What cannot be started
/// is thrown as an `IllegalStateException` with its words.
#[unsafe(no_mangle)]
pub extern "system" fn Java_codearena_shell_Engine_start<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    setup: JByteArray<'l>,
    shell: JObject<'l>,
) {
    let started = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        let setup = bytes(&env, &setup).ok_or("no setup")?;
        let vm = env.get_java_vm().map_err(|e| e.to_string())?;
        let object = env.new_global_ref(&shell).map_err(|e| e.to_string())?;
        let before = engine().take();
        drop(before);
        let made = Engine::start(&setup, Arc::new(Calls { vm, object })).map_err(|e| e.to_string())?;
        *engine() = Some(made);
        Ok(())
    }));
    let why = match started {
        Ok(Ok(())) => return,
        Ok(Err(why)) => why,
        Err(_) => "the engine had a fault".to_string(),
    };
    let _ = env.throw_new("java/lang/IllegalStateException", why);
}

/// `static native void page(byte[] line)`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_codearena_shell_Engine_page<'l>(env: JNIEnv<'l>, _: JClass<'l>, line: JByteArray<'l>) {
    held(|| {
        if let (Some(line), Some(e)) = (bytes(&env, &line), engine().as_ref()) {
            e.page(&line);
        }
    });
}

/// `static native void shell(byte[] line, byte[] secret)`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_codearena_shell_Engine_shell<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    line: JByteArray<'l>,
    secret: JByteArray<'l>,
) {
    held(|| {
        let secret = bytes(&env, &secret).map(Zeroizing::new);
        if let (Some(line), Some(e)) = (bytes(&env, &line), engine().as_ref()) {
            e.shell(&line, secret);
        }
    });
}

/// `static native void give(long ask, byte[] bytes, String why)`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_codearena_shell_Engine_give<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    ask: jlong,
    given: JByteArray<'l>,
    why: JString<'l>,
) {
    held(|| {
        let given = bytes(&env, &given).map(Zeroizing::new);
        let why: String = if why.as_raw().is_null() {
            String::new()
        } else {
            env.get_string(&why).map(Into::into).unwrap_or_default()
        };
        if let Some(e) = engine().as_ref() {
            e.give(ask.cast_unsigned(), given, &why);
        }
    });
}

/// `static native void stop()`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_codearena_shell_Engine_stop<'l>(_: JNIEnv<'l>, _: JClass<'l>) {
    held(|| {
        let running = engine().take();
        drop(running);
    });
}

/// `static native void panicForTest()`, in builds for `android/try/BridgeTry.java` alone: a panic in a part of the
/// engine, which must come back as words (`show_fault`).
#[cfg(feature = "for-test")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_codearena_shell_Engine_panicForTest<'l>(_: JNIEnv<'l>, _: JClass<'l>) {
    held(|| {
        if let Some(e) = engine().as_ref() {
            e.panic_for_test();
        }
    });
}

/// `static native void callsForTest()`, as the one above: `sign` and `wrap` tried out.
#[cfg(feature = "for-test")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_codearena_shell_Engine_callsForTest<'l>(_: JNIEnv<'l>, _: JClass<'l>) {
    held(|| {
        if let Some(e) = engine().as_ref() {
            e.calls_for_test();
        }
    });
}
