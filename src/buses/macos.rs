use super::{Device, State};
use std::{
    ffi::{CStr, c_char, c_void},
    ptr,
};
type Cf = *const c_void;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegistryGetRootEntry(port: u32) -> u32;
    fn IORegistryEntryCreateIterator(
        entry: u32,
        plane: *const c_char,
        options: u32,
        iterator: *mut u32,
    ) -> i32;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryGetRegistryEntryID(entry: u32, id: *mut u64) -> i32;
    fn IORegistryEntryGetParentEntry(entry: u32, plane: *const c_char, parent: *mut u32) -> i32;
    fn IORegistryEntryGetName(entry: u32, name: *mut c_char) -> i32;
    fn IOObjectGetClass(entry: u32, name: *mut c_char) -> i32;
    fn IORegistryEntryCreateCFProperty(entry: u32, key: Cf, allocator: Cf, options: u32) -> Cf;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: Cf, text: *const c_char, encoding: u32) -> Cf;
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetCString(value: Cf, buffer: *mut c_char, size: isize, encoding: u32) -> bool;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(value: Cf, kind: i32, buffer: *mut c_void) -> bool;
    fn CFDataGetTypeID() -> usize;
    fn CFDataGetLength(value: Cf) -> isize;
    fn CFDataGetBytePtr(value: Cf) -> *const u8;
    fn CFGetTypeID(value: Cf) -> usize;
    fn CFRelease(value: Cf);
}

struct Object(u32);
impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: Object owns an IOKit reference from a create/copy/get/next call.
        unsafe {
            IOObjectRelease(self.0);
        }
    }
}
struct Property(Cf);
impl Drop for Property {
    fn drop(&mut self) {
        // SAFETY: Property owns a CF create result.
        unsafe {
            CFRelease(self.0);
        }
    }
}

fn property(entry: u32, key: &CStr) -> Option<Property> {
    // SAFETY: key is NUL terminated; all created CF references are checked and released.
    unsafe {
        let name = CFStringCreateWithCString(ptr::null(), key.as_ptr(), 0x08000100);
        if name.is_null() {
            return None;
        }
        let name = Property(name);
        let result = IORegistryEntryCreateCFProperty(entry, name.0, ptr::null(), 0);
        if result.is_null() {
            None
        } else {
            Some(Property(result))
        }
    }
}
fn text(entry: u32, key: &CStr) -> Option<String> {
    let value = property(entry, key)?;
    // SAFETY: CF type is verified before typed access; bounded data is copied before release.
    unsafe {
        let kind = CFGetTypeID(value.0);
        let bytes = if kind == CFStringGetTypeID() {
            let mut output = vec![0u8; 4096];
            if !CFStringGetCString(
                value.0,
                output.as_mut_ptr().cast(),
                output.len() as isize,
                0x08000100,
            ) {
                return None;
            }
            output
        } else if kind == CFDataGetTypeID() {
            let size = CFDataGetLength(value.0);
            let pointer = CFDataGetBytePtr(value.0);
            if !(1..=65536).contains(&size) || pointer.is_null() {
                return None;
            }
            std::slice::from_raw_parts(pointer, size as usize).to_vec()
        } else {
            return None;
        };
        let bytes = bytes.split(|b| *b == 0).next()?;
        let text = String::from_utf8_lossy(bytes).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}
fn number(entry: u32, key: &CStr) -> Option<u64> {
    let value = property(entry, key)?;
    // SAFETY: type and data width are validated before reading the CF value.
    unsafe {
        if CFGetTypeID(value.0) == CFNumberGetTypeID() {
            let mut number = 0i64;
            if CFNumberGetValue(value.0, 4, (&mut number as *mut i64).cast()) && number >= 0 {
                return Some(number as u64);
            }
        } else if CFGetTypeID(value.0) == CFDataGetTypeID() {
            let size = CFDataGetLength(value.0);
            let pointer = CFDataGetBytePtr(value.0);
            if (1..=8).contains(&size) && !pointer.is_null() {
                let mut bytes = [0u8; 8];
                bytes[..size as usize]
                    .copy_from_slice(std::slice::from_raw_parts(pointer, size as usize));
                return Some(u64::from_le_bytes(bytes));
            }
        }
        None
    }
}
fn registry_id(entry: u32) -> Option<String> {
    let mut id = 0;
    // SAFETY: entry is live and id is writable.
    (unsafe { IORegistryEntryGetRegistryEntryID(entry, &mut id) } == 0)
        .then(|| format!("ioreg:{id:x}"))
}

pub(super) fn read() -> State {
    // SAFETY: IOKit calls use live references with balanced releases. Fixed name buffers
    // match io_name_t (128 bytes); strings are decoded only up to their first NUL.
    unsafe {
        let root = IORegistryGetRootEntry(0);
        if root == 0 {
            return State {
                error: Some("无法打开 I/O Registry".into()),
                ..State::default()
            };
        }
        let root = Object(root);
        let mut iterator = 0;
        if IORegistryEntryCreateIterator(root.0, c"IOService".as_ptr(), 1, &mut iterator) != 0 {
            return State {
                error: Some("无法遍历 I/O Registry".into()),
                ..State::default()
            };
        }
        let iterator = Object(iterator);
        let mut devices = Vec::new();
        loop {
            let entry = IOIteratorNext(iterator.0);
            if entry == 0 {
                break;
            }
            let entry = Object(entry);
            let Some(id) = registry_id(entry.0) else {
                continue;
            };
            let mut parent = 0;
            let parent_id = if IORegistryEntryGetParentEntry(
                entry.0,
                c"IOService".as_ptr(),
                &mut parent,
            ) == 0
            {
                let parent = Object(parent);
                registry_id(parent.0)
            } else {
                None
            };
            let mut name = [0u8; 128];
            IORegistryEntryGetName(entry.0, name.as_mut_ptr().cast());
            let name = String::from_utf8_lossy(name.split(|c| *c == 0).next().unwrap_or_default())
                .into_owned();
            let mut class = [0u8; 128];
            IOObjectGetClass(entry.0, class.as_mut_ptr().cast());
            let class =
                String::from_utf8_lossy(class.split(|c| *c == 0).next().unwrap_or_default())
                    .into_owned();
            let vendor = number(entry.0, c"vendor-id").or_else(|| number(entry.0, c"idVendor"));
            let product = number(entry.0, c"device-id").or_else(|| number(entry.0, c"idProduct"));
            let bus = if class.contains("PCI") {
                "PCI"
            } else if class.contains("USB") {
                "USB"
            } else if class.contains("Thunderbolt") {
                "Thunderbolt"
            } else {
                "IOService"
            }
            .to_owned();
            devices.push(Device {
                id,
                parent_id,
                name,
                model: text(entry.0, c"model").or_else(|| text(entry.0, c"USB Product Name")),
                hardware_id: vendor.zip(product).map(|(v, p)| format!("{v:04x}:{p:04x}")),
                driver: text(entry.0, c"IOClass")
                    .or_else(|| (!class.is_empty()).then(|| class.clone())),
                bus,
                device_type: text(entry.0, c"device_type")
                    .or_else(|| (!class.is_empty()).then_some(class)),
                ..Device::default()
            });
        }
        State {
            devices,
            error: None,
        }
    }
}
