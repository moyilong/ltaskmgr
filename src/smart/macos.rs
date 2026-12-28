use super::{
    Device, State,
    raw::{self, Identity},
};
use std::{
    ffi::{c_char, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::atomic::{AtomicBool, Ordering},
};

#[repr(C)]
struct Record {
    path: [c_char; 128],
    model: [c_char; 256],
    serial: [c_char; 128],
    firmware: [c_char; 64],
    kind: i32,
    identify_ok: i32,
    data_ok: i32,
    threshold_ok: i32,
    status: i32,
    error: [c_char; 256],
    identify: [u8; 512],
    data: [u8; 512],
    thresholds: [u8; 512],
}
const _: () = {
    assert!(std::mem::size_of::<Record>() == 2388);
    assert!(std::mem::offset_of!(Record, identify) == 852);
    assert!(std::mem::offset_of!(Record, data) == 1364);
};
unsafe extern "C" {
    fn ltaskmgr_macos_smart_read(
        callback: unsafe extern "C" fn(*const Record, *mut c_void),
        stop: unsafe extern "C" fn(*mut c_void) -> i32,
        context: *mut c_void,
    ) -> i32;
}
struct Context<'a> {
    state: State,
    stop: &'a AtomicBool,
}
fn text(bytes: &[c_char]) -> String {
    let bytes: Vec<_> = bytes
        .iter()
        .take_while(|b| **b != 0)
        .map(|b| *b as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_owned()
}
unsafe extern "C" fn stopped(context: *mut c_void) -> i32 {
    // SAFETY: the synchronous bridge borrows this Context for the duration of read_all.
    i32::from(
        unsafe { &*context.cast::<Context<'_>>() }
            .stop
            .load(Ordering::Relaxed),
    )
}
unsafe extern "C" fn record(record: *const Record, context: *mut c_void) {
    // SAFETY: the C bridge passes a live immutable record and exclusive Context access.
    let context = unsafe { &mut *context.cast::<Context<'_>>() };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let record = unsafe { &*record };
        let path = text(&record.path);
        let mut identity = Identity {
            model: text(&record.model),
            serial: text(&record.serial),
            firmware: text(&record.firmware),
            capacity: None,
        };
        if record.identify_ok != 0
            && let Some(value) = raw::ata_identity(&record.identify)
        {
            identity = value;
        }
        let protocol = match record.kind {
            1 => "ATA/SATA",
            2 => "NVMe",
            _ => "未知",
        };
        let read = || -> Result<Device, String> {
            if record.data_ok == 0 {
                return Err(text(&record.error));
            }
            if record.kind == 2 {
                raw::nvme_health(
                    &path,
                    &identity.model,
                    &identity.serial,
                    &identity.firmware,
                    &record.data,
                )
            } else {
                raw::ata_report(
                    &path,
                    identity.clone(),
                    &record.data,
                    (record.threshold_ok != 0).then_some(record.thresholds.as_slice()),
                    match record.status {
                        0 => Some(false),
                        1 => Some(true),
                        _ => None,
                    },
                )
            }
        };
        context
            .state
            .devices
            .push(read().unwrap_or_else(|e| raw::failure(&path, identity, protocol, e)));
    }));
    if result.is_err() {
        context.state.message = Some("macOS SMART 结果处理失败".into());
    }
}
pub(super) fn read_all(stop: &AtomicBool) -> State {
    let mut context = Context {
        state: State::default(),
        stop,
    };
    // SAFETY: callbacks and context stay alive throughout this synchronous call.
    let result = unsafe {
        ltaskmgr_macos_smart_read(record, stopped, (&mut context as *mut Context<'_>).cast())
    };
    if result != 0 {
        context.state.message = Some(format!("无法枚举 IOKit 存储设备：0x{:08x}", result as u32));
    }
    context.state.devices.sort_by(|a, b| a.path.cmp(&b.path));
    context.state
}
