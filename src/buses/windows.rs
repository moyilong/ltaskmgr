use super::{Device, PcieLink, State};
use std::ptr;
use windows_sys::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::DEVPROP_TYPE_UINT32},
        Foundation::DEVPROPKEY,
    },
    core::GUID,
};

fn property(node: u32, key: u32) -> Option<String> {
    let mut kind = 0;
    let mut buffer = vec![0u16; 4096];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: buffer is writable and aligned for UTF-16; size is in bytes.
    let result = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            node,
            key,
            &mut kind,
            buffer.as_mut_ptr().cast(),
            &mut size,
            0,
        )
    };
    if result != CR_SUCCESS || ![1, 7].contains(&kind) || size as usize > buffer.len() * 2 {
        return None;
    }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn instance_id(node: u32) -> Option<String> {
    let mut buffer = [0u16; 4096];
    // SAFETY: buffer has the supplied number of UTF-16 code units.
    if unsafe { CM_Get_Device_IDW(node, buffer.as_mut_ptr(), buffer.len() as u32, 0) } != CR_SUCCESS
    {
        return None;
    }
    let end = buffer.iter().position(|c| *c == 0)?;
    Some(String::from_utf16_lossy(&buffer[..end]).to_ascii_uppercase())
}

fn pci_property(node: u32, pid: u32) -> Option<u32> {
    // Microsoft Windows SDK pciprop.h: DEVPKEY_PciDevice_{Current,Max}Link{Speed,Width}.
    let key = DEVPROPKEY {
        fmtid: GUID::from_u128(0x3ab22e31_8264_4b4e_9af5_a8d2d8e33e62),
        pid,
    };
    let mut kind = 0;
    let mut bytes = [0u8; 4];
    let mut size = 4;
    // SAFETY: key and output buffers have the sizes required by Configuration Manager.
    let result = unsafe {
        CM_Get_DevNode_PropertyW(node, &key, &mut kind, bytes.as_mut_ptr(), &mut size, 0)
    };
    (result == CR_SUCCESS && kind == DEVPROP_TYPE_UINT32 && size == 4)
        .then(|| u32::from_le_bytes(bytes))
}

fn link(node: u32, max: bool) -> Option<PcieLink> {
    let speed = pci_property(node, if max { 11 } else { 9 }).and_then(|code| {
        code.checked_sub(1).and_then(|i| {
            [2.5, 5.0, 8.0, 16.0, 32.0, 64.0, 128.0]
                .get(i as usize)
                .copied()
        })
    });
    PcieLink::from_speed(speed, pci_property(node, if max { 12 } else { 10 }))
}

pub(super) fn read() -> State {
    let mut devices = Vec::new();
    let flags = CM_GETIDLIST_FILTER_PRESENT;
    let mut list = Vec::new();
    let mut success = false;
    for _ in 0..3 {
        let mut size = 0;
        // SAFETY: null filter enumerates present devices; size is valid writable storage.
        if unsafe { CM_Get_Device_ID_List_SizeW(&mut size, ptr::null(), flags) } != CR_SUCCESS
            || !(1..=4_194_304).contains(&size)
        {
            break;
        }
        list = vec![0u16; size as usize];
        // SAFETY: list contains the reported number of UTF-16 units. Retry if devices changed.
        if unsafe { CM_Get_Device_ID_ListW(ptr::null(), list.as_mut_ptr(), size, flags) }
            == CR_SUCCESS
        {
            success = true;
            break;
        }
    }
    if !success {
        return State {
            devices,
            error: Some("无法枚举即插即用设备".into()),
        };
    }
    for id in list.split(|v| *v == 0).filter(|s| !s.is_empty()) {
        // Windows device instance IDs are case-insensitive. Normalize both sides
        // so children attach to parents even when the two CM APIs differ in case.
        let name = String::from_utf16_lossy(id).to_ascii_uppercase();
        let terminated: Vec<u16> = id.iter().copied().chain([0]).collect();
        let mut node = 0;
        // SAFETY: device ID is NUL terminated and node is writable storage.
        if unsafe { CM_Locate_DevNodeW(&mut node, terminated.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
            != CR_SUCCESS
        {
            continue;
        }
        let mut parent = 0;
        // SAFETY: node is a valid devinst and parent points to writable storage.
        let parent_id = if unsafe { CM_Get_Parent(&mut parent, node, 0) } == CR_SUCCESS {
            instance_id(parent)
        } else {
            None
        };
        let model = property(node, CM_DRP_DEVICEDESC);
        let bus = name.split('\\').next().unwrap_or("PnP").to_owned();
        let pci = bus == "PCI";
        devices.push(Device {
            id: name.clone(),
            parent_id,
            name: property(node, CM_DRP_FRIENDLYNAME)
                .or_else(|| model.clone())
                .unwrap_or(name),
            model,
            hardware_id: property(node, CM_DRP_HARDWAREID),
            driver: property(node, CM_DRP_SERVICE),
            bus,
            device_type: property(node, CM_DRP_CLASS),
            pcie_current: if pci { link(node, false) } else { None },
            pcie_maximum: if pci { link(node, true) } else { None },
        });
    }
    State {
        devices,
        error: None,
    }
}
