use std::collections::HashMap;

#[cfg(windows)]
pub fn read() -> HashMap<String, f64> {
    use windows_sys::Wdk::Graphics::Direct3D::*;

    struct Adapters(Vec<D3DKMT_ADAPTERINFO>);
    impl Drop for Adapters {
        fn drop(&mut self) {
            for adapter in &self.0 {
                if adapter.hAdapter != 0 {
                    // SAFETY: enumeration opened these handles; each is closed exactly once.
                    unsafe {
                        D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
                            hAdapter: adapter.hAdapter,
                        });
                    }
                }
            }
        }
    }

    fn query<T>(handle: u32, kind: KMTQUERYADAPTERINFOTYPE, data: &mut T) -> bool {
        let mut request = D3DKMT_QUERYADAPTERINFO {
            hAdapter: handle,
            Type: kind,
            pPrivateDriverData: std::ptr::from_mut(data).cast(),
            PrivateDriverDataSize: size_of::<T>() as u32,
        };
        // SAFETY: callers supply the SDK structure corresponding to the query type; its pointer
        // and size stay valid until the synchronous query returns.
        unsafe { D3DKMTQueryAdapterInfo(&mut request) >= 0 }
    }

    let mut temperatures = HashMap::new();
    let mut enumeration = D3DKMT_ENUMADAPTERS2::default();
    // SAFETY: the first call requests a count with a null buffer, as specified by the API.
    if unsafe { D3DKMTEnumAdapters2(&mut enumeration) } < 0 || enumeration.NumAdapters == 0 {
        return temperatures;
    }
    // Retry on the next sampling cycle if hotplug changes the required buffer size.
    let mut adapters = Adapters(vec![
        D3DKMT_ADAPTERINFO::default();
        enumeration.NumAdapters as usize
    ]);
    enumeration.pAdapters = adapters.0.as_mut_ptr();
    // SAFETY: the buffer has capacity for NumAdapters entries and is kept alive by Adapters.
    if unsafe { D3DKMTEnumAdapters2(&mut enumeration) } < 0 {
        return temperatures;
    }
    for adapter in &adapters.0 {
        if adapter.hAdapter == 0 {
            continue;
        }
        let mut address = D3DKMT_ADAPTERADDRESS::default();
        let mut performance = D3DKMT_ADAPTER_PERFDATA::default();
        if query(adapter.hAdapter, KMTQAITYPE_ADAPTERADDRESS, &mut address)
            && query(
                adapter.hAdapter,
                KMTQAITYPE_ADAPTERPERFDATA,
                &mut performance,
            )
            && let Some(value) = decicelsius(performance.Temperature)
        {
            let id = format!(
                "0000:{:02x}:{:02x}.{:x}",
                address.BusNumber, address.DeviceNumber, address.FunctionNumber
            );
            temperatures.insert(id, value);
        }
    }
    temperatures
}

// The Windows SDK defines D3DKMT_ADAPTER_PERFDATA.Temperature in 0.1 °C units.
// Drivers that don't implement temperature commonly leave this field at zero.
#[cfg(any(windows, test))]
fn decicelsius(raw: u32) -> Option<f64> {
    (1..=2000).contains(&raw).then_some(raw as f64 / 10.0)
}

#[cfg(not(windows))]
pub fn read() -> HashMap<String, f64> {
    HashMap::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperature_units_and_unavailable_values() {
        assert_eq!(decicelsius(465), Some(46.5));
        assert_eq!(decicelsius(0), None);
        assert_eq!(decicelsius(u32::MAX), None);
    }
}
