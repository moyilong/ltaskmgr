use ltaskmgr_monitor::ffi::*;
use std::{ffi::CStr, ptr};

#[test]
fn ffi_ownership_repeated_samples_and_errors() {
    assert_eq!(ltaskmgr_abi_version(), 1);
    // SAFETY: pointers reference separate initialized storage; handles and strings
    // are released exactly once and calls remain on the creating thread.
    unsafe {
        let mut monitor = ptr::null_mut();
        let mut error = ptr::null_mut();
        assert_eq!(
            ltaskmgr_create(0, &mut monitor, &mut error),
            INVALID_ARGUMENT
        );
        assert!(monitor.is_null());
        assert!(!error.is_null());
        assert!(
            CStr::from_ptr(error)
                .to_str()
                .unwrap()
                .contains("interval_ms")
        );
        ltaskmgr_string_free(error);
        error = ptr::null_mut();
        assert_eq!(ltaskmgr_create(500, &mut monitor, &mut error), OK);
        assert!(!monitor.is_null());
        assert!(error.is_null());
        let mut first = ptr::null_mut();
        let mut second = ptr::null_mut();
        assert_eq!(ltaskmgr_sample_json(monitor, &mut first, &mut error), OK);
        assert!(error.is_null());
        let original = CStr::from_ptr(first).to_bytes().to_vec();
        assert_eq!(ltaskmgr_sample_json(monitor, &mut second, &mut error), OK);
        ltaskmgr_destroy(monitor);
        assert_eq!(CStr::from_ptr(first).to_bytes(), original);
        for text in [first, second] {
            let bytes = CStr::from_ptr(text).to_bytes();
            assert!(!bytes.contains(&b'\n'));
            let value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            assert_eq!(value["schema_version"], 1);
            assert!(value["processes"].is_array());
            ltaskmgr_string_free(text);
        }
        let mut json = ptr::null_mut();
        assert_eq!(
            ltaskmgr_sample_json(ptr::null_mut(), &mut json, &mut error),
            INVALID_ARGUMENT
        );
        assert!(json.is_null());
        assert!(!error.is_null());
        ltaskmgr_string_free(error);
        assert_eq!(
            ltaskmgr_create(500, ptr::null_mut(), ptr::null_mut()),
            INVALID_ARGUMENT
        );
        ltaskmgr_string_free(ptr::null_mut());
        ltaskmgr_destroy(ptr::null_mut());
    }
}
