// Optional Linux system-bus discovery. No shell commands or Rust D-Bus dependency.
#[derive(Clone, Debug, Default)]
pub struct Adapter {
    pub name: String,
    pub pci: Option<String>,
    pub default: Option<bool>,
    pub discrete: Option<bool>,
}

#[derive(Debug)]
enum Value {
    Text(String),
    Bool(bool),
    List(Vec<Value>),
    Other,
}

fn property<'a>(dictionary: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::List(entries) = dictionary else {
        return None;
    };
    entries.iter().find_map(|entry| {
        let Value::List(pair) = entry else {
            return None;
        };
        if let [Value::Text(name), Value::List(variant)] = pair.as_slice()
            && name == key
        {
            variant.first()
        } else {
            None
        }
    })
}

fn adapters(properties: &Value) -> Vec<Adapter> {
    let Some(Value::List(gpus)) = property(properties, "GPUs") else {
        return Vec::new();
    };
    gpus.iter()
        .filter_map(|gpu| {
            let Some(Value::Text(name)) = property(gpu, "Name") else {
                return None;
            };
            if name.trim().is_empty() {
                return None;
            }
            let flag = |key| match property(gpu, key) {
                Some(Value::Bool(value)) => Some(*value),
                _ => None,
            };
            let pci = match property(gpu, "Environment") {
                Some(Value::List(environment)) => {
                    environment.as_chunks::<2>().0.iter().find_map(|pair| {
                        let [Value::Text(key), Value::Text(value)] = pair else {
                            return None;
                        };
                        if key != "DRI_PRIME" {
                            return None;
                        }
                        let parts: Vec<_> = value.strip_prefix("pci-")?.split('_').collect();
                        (parts.len() == 4
                            && parts
                                .iter()
                                .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_hexdigit())))
                        .then(|| format!("{}:{}:{}.{}", parts[0], parts[1], parts[2], parts[3]))
                    })
                }
                _ => None,
            };
            Some(Adapter {
                name: name.clone(),
                pci,
                default: flag("Default"),
                discrete: flag("Discrete"),
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use std::{
        ffi::{CStr, c_char, c_void},
        ptr,
        sync::{
            Arc, Mutex,
            mpsc::{self, Sender},
        },
        thread,
        time::Duration,
    };

    type Ptr = *mut c_void;
    struct Library(Ptr);
    impl Drop for Library {
        fn drop(&mut self) {
            // SAFETY: handle was returned by dlopen, all calls finish before this drop.
            unsafe {
                libc::dlclose(self.0);
            }
        }
    }
    struct Api {
        _library: Library,
        open: unsafe extern "C" fn(*mut Ptr) -> i32,
        bus_unref: unsafe extern "C" fn(Ptr) -> Ptr,
        timeout: unsafe extern "C" fn(Ptr, u64) -> i32,
        call: unsafe extern "C" fn(
            Ptr,
            *const c_char,
            *const c_char,
            *const c_char,
            *const c_char,
            Ptr,
            *mut Ptr,
            *const c_char,
            ...
        ) -> i32,
        message_unref: unsafe extern "C" fn(Ptr) -> Ptr,
        peek: unsafe extern "C" fn(Ptr, *mut c_char, *mut *const c_char) -> i32,
        enter: unsafe extern "C" fn(Ptr, c_char, *const c_char) -> i32,
        exit: unsafe extern "C" fn(Ptr) -> i32,
        read: unsafe extern "C" fn(Ptr, c_char, Ptr) -> i32,
        skip: unsafe extern "C" fn(Ptr, *const c_char) -> i32,
    }
    impl Api {
        fn load() -> Option<Self> {
            // SAFETY: constant soname; symbols below are matched to their native sd-bus signatures.
            unsafe {
                let handle = libc::dlopen(
                    c"libsystemd.so.0".as_ptr(),
                    libc::RTLD_LOCAL | libc::RTLD_NOW,
                );
                if handle.is_null() {
                    return None;
                }
                let library = Library(handle);
                macro_rules! symbol {
                    ($name:literal, $ty:ty) => {{
                        let pointer = libc::dlsym(handle, concat!($name, "\0").as_ptr().cast());
                        if pointer.is_null() {
                            return None;
                        }
                        std::mem::transmute::<Ptr, $ty>(pointer)
                    }};
                }
                Some(Self {
                    open: symbol!("sd_bus_open_system", unsafe extern "C" fn(*mut Ptr) -> i32),
                    bus_unref: symbol!("sd_bus_unref", unsafe extern "C" fn(Ptr) -> Ptr),
                    timeout: symbol!(
                        "sd_bus_set_method_call_timeout",
                        unsafe extern "C" fn(Ptr, u64) -> i32
                    ),
                    call: symbol!(
                        "sd_bus_call_method",
                        unsafe extern "C" fn(
                            Ptr,
                            *const c_char,
                            *const c_char,
                            *const c_char,
                            *const c_char,
                            Ptr,
                            *mut Ptr,
                            *const c_char,
                            ...
                        ) -> i32
                    ),
                    message_unref: symbol!(
                        "sd_bus_message_unref",
                        unsafe extern "C" fn(Ptr) -> Ptr
                    ),
                    peek: symbol!(
                        "sd_bus_message_peek_type",
                        unsafe extern "C" fn(Ptr, *mut c_char, *mut *const c_char) -> i32
                    ),
                    enter: symbol!(
                        "sd_bus_message_enter_container",
                        unsafe extern "C" fn(Ptr, c_char, *const c_char) -> i32
                    ),
                    exit: symbol!(
                        "sd_bus_message_exit_container",
                        unsafe extern "C" fn(Ptr) -> i32
                    ),
                    read: symbol!(
                        "sd_bus_message_read_basic",
                        unsafe extern "C" fn(Ptr, c_char, Ptr) -> i32
                    ),
                    skip: symbol!(
                        "sd_bus_message_skip",
                        unsafe extern "C" fn(Ptr, *const c_char) -> i32
                    ),
                    _library: library,
                })
            }
        }

        fn value(&self, message: Ptr, depth: usize, remaining: &mut usize) -> Option<Value> {
            if depth > 16 || *remaining == 0 {
                return None;
            }
            *remaining -= 1;
            let mut kind = 0;
            let mut contents = ptr::null();
            // SAFETY: message is an owned reply kept alive by the caller; all native
            // output buffers are initialized and typed for the requested D-Bus type.
            unsafe {
                if (self.peek)(message, &mut kind, &mut contents) <= 0 {
                    return None;
                }
                match kind.to_ne_bytes()[0] {
                    b's' | b'o' | b'g' => {
                        let mut text: *const c_char = ptr::null();
                        if (self.read)(message, kind, (&mut text as *mut *const c_char).cast()) <= 0
                            || text.is_null()
                        {
                            return None;
                        }
                        let text = CStr::from_ptr(text).to_bytes();
                        if text.len() > 16384 {
                            return None;
                        }
                        Some(Value::Text(String::from_utf8_lossy(text).into_owned()))
                    }
                    b'b' => {
                        let mut flag = 0i32;
                        ((self.read)(message, kind, (&mut flag as *mut i32).cast()) > 0)
                            .then_some(Value::Bool(flag != 0))
                    }
                    b'a' | b'v' | b'e' | b'r' => {
                        if (self.enter)(message, kind, contents) <= 0 {
                            return None;
                        }
                        let mut values = Vec::new();
                        loop {
                            let next = (self.peek)(message, &mut kind, &mut contents);
                            if next < 0 {
                                return None;
                            }
                            if next == 0 {
                                break;
                            }
                            values.push(self.value(message, depth + 1, remaining)?);
                        }
                        if (self.exit)(message) < 0 {
                            return None;
                        }
                        Some(Value::List(values))
                    }
                    _ => {
                        let signature = [kind, 0];
                        ((self.skip)(message, signature.as_ptr()) >= 0).then_some(Value::Other)
                    }
                }
            }
        }
    }

    struct Owned {
        pointer: Ptr,
        release: unsafe extern "C" fn(Ptr) -> Ptr,
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: each successful native allocation is released exactly once.
            unsafe {
                (self.release)(self.pointer);
            }
        }
    }

    fn query() -> Option<Vec<Adapter>> {
        let api = Api::load()?;
        let mut bus = ptr::null_mut();
        // SAFETY: native handles stay alive until their corresponding guards drop.
        unsafe {
            if (api.open)(&mut bus) < 0 || bus.is_null() {
                return None;
            }
            let bus = Owned {
                pointer: bus,
                release: api.bus_unref,
            };
            if (api.timeout)(bus.pointer, 250_000) < 0 {
                return None;
            }
            let mut reply = ptr::null_mut();
            let result = (api.call)(
                bus.pointer,
                c"net.hadess.SwitcherooControl".as_ptr(),
                c"/net/hadess/SwitcherooControl".as_ptr(),
                c"org.freedesktop.DBus.Properties".as_ptr(),
                c"GetAll".as_ptr(),
                ptr::null_mut(),
                &mut reply,
                c"s".as_ptr(),
                c"net.hadess.SwitcherooControl".as_ptr(),
            );
            if result < 0 || reply.is_null() {
                return None;
            }
            let reply = Owned {
                pointer: reply,
                release: api.message_unref,
            };
            let value = api.value(reply.pointer, 0, &mut 4096)?;
            Some(adapters(&value))
        }
    }

    pub struct Monitor {
        cache: Arc<Mutex<Vec<Adapter>>>,
        shutdown: Sender<()>,
        worker: Option<thread::JoinHandle<()>>,
    }
    impl Monitor {
        pub fn new() -> Self {
            let cache = Arc::new(Mutex::new(Vec::new()));
            let shared = Arc::clone(&cache);
            let (shutdown, receiver) = mpsc::channel();
            let worker = thread::spawn(move || {
                loop {
                    let data = query().unwrap_or_default();
                    if let Ok(mut cache) = shared.lock() {
                        *cache = data;
                    }
                    if receiver.recv_timeout(Duration::from_secs(10)).is_ok()
                        || matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected))
                    {
                        break;
                    }
                }
            });
            Self {
                cache,
                shutdown,
                worker: Some(worker),
            }
        }
        pub fn adapters(&self) -> Vec<Adapter> {
            self.cache
                .lock()
                .map(|cache| cache.clone())
                .unwrap_or_default()
        }
    }
    impl Drop for Monitor {
        fn drop(&mut self) {
            let _ = self.shutdown.send(());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use native::Monitor;

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(name: &str, value: Value) -> Value {
        Value::List(vec![Value::Text(name.into()), Value::List(vec![value])])
    }
    #[test]
    fn switcheroo_properties_preserve_identity_and_optional_flags() {
        let gpu = Value::List(vec![
            entry("Name", Value::Text("Example GPU".into())),
            entry("Default", Value::Bool(true)),
            entry(
                "Environment",
                Value::List(vec![
                    Value::Text("DRI_PRIME".into()),
                    Value::Text("pci-0000_01_00_0".into()),
                ]),
            ),
        ]);
        let parsed = adapters(&Value::List(vec![entry("GPUs", Value::List(vec![gpu]))]));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "Example GPU");
        assert_eq!(parsed[0].pci.as_deref(), Some("0000:01:00.0"));
        assert_eq!(parsed[0].default, Some(true));
        assert_eq!(parsed[0].discrete, None);
        assert!(adapters(&Value::Other).is_empty());
    }
}
