#[cfg(target_os = "linux")]
pub const PCI: &str = include_str!(concat!(env!("OUT_DIR"), "/pci.ids"));
#[cfg(target_os = "linux")]
pub const USB: &str = include_str!(concat!(env!("OUT_DIR"), "/usb.ids"));
pub const OUI_MA_L: &str = include_str!(concat!(env!("OUT_DIR"), "/oui.csv"));
pub const OUI_MA_M: &str = include_str!(concat!(env!("OUT_DIR"), "/mam.csv"));
pub const OUI_MA_S: &str = include_str!(concat!(env!("OUT_DIR"), "/oui36.csv"));
