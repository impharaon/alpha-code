//! The functions the engine calls, in plain Node-API. `engine/native.ts` has their types.
//!
//! All of them run on the thread of the engine's JavaScript and return at once. A call is an external value: closing it
//! or losing the last reference to it frees everything it holds.
#![allow(non_camel_case_types)]

use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};

use bytes::Bytes;

use crate::call::Call;

type napi_env = *mut c_void;
type napi_value = *mut c_void;
type napi_callback_info = *mut c_void;
type napi_status = i32;
type napi_callback = unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value;
type napi_finalize = unsafe extern "C" fn(napi_env, *mut c_void, *mut c_void);

/// `napi_type_tag`: a number of 128 bits that no other type has.
#[repr(C)]
struct TypeTag {
    lower: u64,
    upper: u64,
}

/// Marks the externals this module made. Every other one is another module's pointer.
static CALL: TypeTag = TypeTag { lower: 0x3f1d_9c52_7ab8_4e06, upper: 0x8a64_e0d7_15c3_4b9f };

const NAPI_OK: napi_status = 0;
const NAPI_AUTO_LENGTH: usize = usize::MAX;

#[cfg_attr(windows, link(name = "node.exe", kind = "raw-dylib"))]
unsafe extern "C" {
    fn napi_create_function(
        env: napi_env,
        name: *const c_char,
        len: usize,
        callback: napi_callback,
        data: *mut c_void,
        out: *mut napi_value,
    ) -> napi_status;
    fn napi_set_named_property(
        env: napi_env,
        object: napi_value,
        name: *const c_char,
        value: napi_value,
    ) -> napi_status;
    fn napi_get_cb_info(
        env: napi_env,
        info: napi_callback_info,
        argc: *mut usize,
        argv: *mut napi_value,
        this: *mut napi_value,
        data: *mut *mut c_void,
    ) -> napi_status;
    fn napi_get_value_string_utf8(
        env: napi_env,
        value: napi_value,
        buffer: *mut c_char,
        size: usize,
        out: *mut usize,
    ) -> napi_status;
    fn napi_create_string_utf8(env: napi_env, text: *const c_char, len: usize, out: *mut napi_value) -> napi_status;
    fn napi_get_value_uint32(env: napi_env, value: napi_value, out: *mut u32) -> napi_status;
    fn napi_create_uint32(env: napi_env, value: u32, out: *mut napi_value) -> napi_status;
    fn napi_get_buffer_info(env: napi_env, value: napi_value, data: *mut *mut c_void, len: *mut usize) -> napi_status;
    fn napi_create_external(
        env: napi_env,
        data: *mut c_void,
        finalize: napi_finalize,
        hint: *mut c_void,
        out: *mut napi_value,
    ) -> napi_status;
    fn napi_get_value_external(env: napi_env, value: napi_value, out: *mut *mut c_void) -> napi_status;
    fn napi_type_tag_object(env: napi_env, value: napi_value, tag: *const TypeTag) -> napi_status;
    fn napi_check_object_type_tag(env: napi_env, value: napi_value, tag: *const TypeTag, out: *mut bool)
    -> napi_status;
    fn napi_throw_error(env: napi_env, code: *const c_char, message: *const c_char) -> napi_status;
}

/// How many steps this process asked through the module.
static OPENED: AtomicU32 = AtomicU32::new(0);

/// How many of them are not closed yet.
static HELD: AtomicU32 = AtomicU32::new(0);

/// A call that is counted while it holds its memory.
struct Counted(Call);

impl Counted {
    fn open(ask: &str) -> Self {
        OPENED.fetch_add(1, Ordering::Relaxed);
        HELD.fetch_add(1, Ordering::Relaxed);
        Self(Call::open(ask))
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        HELD.fetch_sub(1, Ordering::Relaxed);
    }
}

/// `None` once closed.
type Held = RefCell<Option<Counted>>;

/// What the caller did wrong, thrown as a JavaScript error.
type Misuse = &'static CStr;

const NOT_A_CALL: Misuse = c"This is not a call of codepuppy-engine-native";
const NOT_ITS_ARGUMENTS: Misuse = c"codepuppy-engine-native was called with other arguments than it takes";
const CLOSED: Misuse = c"This call of codepuppy-engine-native is closed";
const REFUSED: Misuse = c"Node refused a value of codepuppy-engine-native";

/// The arguments of one function called by Node.
struct Arguments {
    env: napi_env,
    values: [napi_value; 3],
}

impl Arguments {
    fn text(&self, at: usize) -> Result<String, Misuse> {
        let mut len = 0;
        // SAFETY: `env` and the value are those of the running callback; a null buffer asks for the length only.
        if unsafe { napi_get_value_string_utf8(self.env, self.values[at], null_mut(), 0, &mut len) } != NAPI_OK {
            return Err(NOT_ITS_ARGUMENTS);
        }
        let mut bytes = vec![0u8; len + 1];
        // SAFETY: as above, and the buffer has room for `len` bytes and the final zero.
        if unsafe {
            napi_get_value_string_utf8(self.env, self.values[at], bytes.as_mut_ptr().cast(), bytes.len(), &mut len)
        } != NAPI_OK
        {
            return Err(NOT_ITS_ARGUMENTS);
        }
        bytes.truncate(len);
        String::from_utf8(bytes).map_err(|_| NOT_ITS_ARGUMENTS)
    }

    fn number(&self, at: usize) -> Result<u32, Misuse> {
        let mut number = 0;
        // SAFETY: `env` and the value are those of the running callback.
        match unsafe { napi_get_value_uint32(self.env, self.values[at], &mut number) } {
            NAPI_OK => Ok(number),
            _ => Err(NOT_ITS_ARGUMENTS),
        }
    }

    fn bytes(&self, at: usize) -> Result<Bytes, Misuse> {
        let (mut data, mut len) = (null_mut(), 0);
        // SAFETY: `env` and the value are those of the running callback.
        if unsafe { napi_get_buffer_info(self.env, self.values[at], &mut data, &mut len) } != NAPI_OK {
            return Err(NOT_ITS_ARGUMENTS);
        }
        if len == 0 {
            return Ok(Bytes::new());
        }
        // SAFETY: Node keeps the buffer in place while the callback runs, and the bytes are copied before it returns.
        Ok(Bytes::copy_from_slice(unsafe { std::slice::from_raw_parts(data.cast(), len) }))
    }

    fn call<T>(&self, run: impl FnOnce(&mut Call) -> Result<T, Misuse>) -> Result<T, Misuse> {
        let held = self.held()?;
        let mut held = held.try_borrow_mut().map_err(|_| CLOSED)?;
        run(&mut held.as_mut().ok_or(CLOSED)?.0)
    }

    fn held(&self) -> Result<&Held, Misuse> {
        let (mut data, mut ours) = (null_mut(), false);
        // SAFETY: `env` and the value are those of the running callback, and the tag lives as long as the program.
        let tagged = unsafe { napi_check_object_type_tag(self.env, self.values[0], &CALL, &mut ours) };
        if tagged != NAPI_OK || !ours {
            return Err(NOT_A_CALL);
        }
        // SAFETY: `env` and the value are those of the running callback.
        if unsafe { napi_get_value_external(self.env, self.values[0], &mut data) } != NAPI_OK || data.is_null() {
            return Err(NOT_A_CALL);
        }
        // SAFETY: only `open` gives an external this tag, each made from a boxed `Held`, and Node frees it no earlier than
        // the last reference to the value, which the running callback has.
        Ok(unsafe { &*data.cast::<Held>() })
    }

    fn say(&self, text: &str) -> Result<napi_value, Misuse> {
        let mut out = null_mut();
        // SAFETY: `env` is that of the running callback and the text is as long as it is said to be.
        match unsafe { napi_create_string_utf8(self.env, text.as_ptr().cast(), text.len(), &mut out) } {
            NAPI_OK => Ok(out),
            _ => Err(REFUSED),
        }
    }

    fn count(&self, counter: &AtomicU32) -> Result<napi_value, Misuse> {
        let mut out = null_mut();
        // SAFETY: `env` is that of the running callback.
        match unsafe { napi_create_uint32(self.env, counter.load(Ordering::Relaxed), &mut out) } {
            NAPI_OK => Ok(out),
            _ => Err(REFUSED),
        }
    }
}

/// `open(ask: string): Call`
fn open(arguments: &Arguments) -> Result<napi_value, Misuse> {
    let held: Box<Held> = Box::new(RefCell::new(Some(Counted::open(&arguments.text(0)?))));
    let data = Box::into_raw(held);
    let mut out = null_mut();
    // SAFETY: `env` is that of the running callback; Node owns `data` from here and gives it to `free` once.
    if unsafe { napi_create_external(arguments.env, data.cast(), free, null_mut(), &mut out) } != NAPI_OK {
        // SAFETY: Node did not take it, so this is the only owner.
        drop(unsafe { Box::from_raw(data) });
        return Err(REFUSED);
    }
    // SAFETY: the external was made above. Without its tag nobody can use it, and Node frees it.
    match unsafe { napi_type_tag_object(arguments.env, out, &CALL) } {
        NAPI_OK => Ok(out),
        _ => Err(REFUSED),
    }
}

/// `next(call): string`, a `Step` as JSON
fn next(arguments: &Arguments) -> Result<napi_value, Misuse> {
    let step = arguments.call(|call| serde_json::to_string(&call.step()).map_err(|_| REFUSED))?;
    arguments.say(&step)
}

/// `respond(call, status: number, headers: string): void`
fn respond(arguments: &Arguments) -> Result<napi_value, Misuse> {
    let status = u16::try_from(arguments.number(1)?).map_err(|_| NOT_ITS_ARGUMENTS)?;
    let headers = serde_json::from_str(&arguments.text(2)?).map_err(|_| NOT_ITS_ARGUMENTS)?;
    arguments.call(|call| {
        call.respond(status, headers);
        Ok(null_mut())
    })
}

/// `push(call, bytes: Buffer): void`
fn push(arguments: &Arguments) -> Result<napi_value, Misuse> {
    let bytes = arguments.bytes(1)?;
    arguments.call(|call| {
        call.push(bytes);
        Ok(null_mut())
    })
}

/// `finish(call): void`
fn finish(arguments: &Arguments) -> Result<napi_value, Misuse> {
    arguments.call(|call| {
        call.finish();
        Ok(null_mut())
    })
}

/// `close(call): void`, as often as one likes
fn close(arguments: &Arguments) -> Result<napi_value, Misuse> {
    if let Ok(mut held) = arguments.held()?.try_borrow_mut() {
        *held = None;
    }
    Ok(null_mut())
}

/// `opened(): number`
fn opened(arguments: &Arguments) -> Result<napi_value, Misuse> {
    arguments.count(&OPENED)
}

/// `held(): number`
fn held(arguments: &Arguments) -> Result<napi_value, Misuse> {
    arguments.count(&HELD)
}

unsafe extern "C" fn free(_env: napi_env, data: *mut c_void, _hint: *mut c_void) {
    // A panic must not reach Node, and there is nobody left to tell.
    let _ = catch_unwind(|| {
        // SAFETY: `data` is the box `open` gave to Node, and Node gives it back once.
        drop(unsafe { Box::from_raw(data.cast::<Held>()) });
    });
}

/// Runs one of the functions above. Its misuse and its panics become JavaScript errors.
unsafe fn run(
    env: napi_env,
    info: napi_callback_info,
    function: fn(&Arguments) -> Result<napi_value, Misuse>,
) -> napi_value {
    let mut values = [null_mut(); 3];
    let mut count = values.len();
    // SAFETY: Node calls with a live `env` and `info`, and fills at most `count` values, the missing ones with undefined.
    let status = unsafe { napi_get_cb_info(env, info, &mut count, values.as_mut_ptr(), null_mut(), null_mut()) };
    let done = match status {
        NAPI_OK => catch_unwind(AssertUnwindSafe(|| function(&Arguments { env, values })))
            .unwrap_or(Err(c"codepuppy-engine-native panicked")),
        _ => Err(NOT_ITS_ARGUMENTS),
    };
    done.unwrap_or_else(|misuse| {
        // SAFETY: as above; the message ends with a zero.
        unsafe { napi_throw_error(env, std::ptr::null(), misuse.as_ptr()) };
        null_mut()
    })
}

macro_rules! exported {
    ($($function:ident),+) => {
        [$({
            unsafe extern "C" fn called(env: napi_env, info: napi_callback_info) -> napi_value {
                // SAFETY: Node calls this with a live `env` and `info`.
                unsafe { run(env, info, $function) }
            }
            // The name in the source has no zero in it, so this is one C string.
            (concat!(stringify!($function), "\0").as_ptr().cast::<c_char>(), called as napi_callback)
        }),+]
    };
}

/// # Safety
/// Node calls this once per environment that loads the module, with that environment and an empty object.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_register_module_v1(env: napi_env, exports: napi_value) -> napi_value {
    for (name, callback) in exported![open, next, respond, push, finish, close, opened, held] {
        let mut function = null_mut();
        // SAFETY: `env` and `exports` are live while the module registers, and `name` is a C string of the program.
        unsafe {
            if napi_create_function(env, name, NAPI_AUTO_LENGTH, callback, null_mut(), &mut function) == NAPI_OK {
                napi_set_named_property(env, exports, name, function);
            }
        }
    }
    exports
}
