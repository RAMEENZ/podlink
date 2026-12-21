//! Apple Accessory Protocol (AAP): the L2CAP channel an iPhone uses to talk to
//! AirPods (battery, noise control, ear detection, settings).
//!
//! The protocol is undocumented; packet layouts follow the reverse-engineering
//! work of the LibrePods project. Every packet but the handshake starts with
//! `04 00 04 00`, then a little-endian opcode, then the payload.

#[cfg(target_os = "linux")]
pub const PSM: u16 = 0x1001;

pub const HANDSHAKE: [u8; 16] = [0x00, 0x00, 0x04, 0x00, 0x01, 0x00, 0x02, 0x00, 0, 0, 0, 0, 0, 0, 0, 0];
/// Turns on the extra features (conversational awareness, adaptive mode…).
pub const SET_FEATURES: [u8; 14] = [0x04, 0x00, 0x04, 0x00, 0x4d, 0x00, 0xd7, 0, 0, 0, 0, 0, 0, 0];
/// Asks the AirPods to push battery, ear and settings updates.
pub const REQ_NOTIFICATIONS: [u8; 10] = [0x04, 0x00, 0x04, 0x00, 0x0f, 0x00, 0xff, 0xff, 0xff, 0xff];

const OP_BATTERY: u8 = 0x04;
const OP_EAR: u8 = 0x06;
const OP_CONTROL: u8 = 0x09;
const OP_METADATA: u8 = 0x1d;
const OP_CONVERSATION: u8 = 0x4b;

/// Control-command identifiers (opcode 0x09).
pub mod ctl {
    /// 1 off, 2 noise cancellation, 3 transparency, 4 adaptive.
    pub const LISTENING_MODE: u8 = 0x0d;
    /// Bitmask of modes the long press cycles through: 1 off, 2 ANC, 4 transparency, 8 adaptive.
    pub const LONG_PRESS_MODES: u8 = 0x1a;
    pub const ONE_BUD_ANC: u8 = 0x1b;
    pub const PERSONALIZED_VOLUME: u8 = 0x26;
    pub const CONVERSATION_AWARENESS: u8 = 0x28;
    /// 0-100: how strongly adaptive mode cuts noise.
    pub const ADAPTIVE_LEVEL: u8 = 0x2e;
    /// Volume of the AirPods' own sounds (0-100).
    pub const CHIME_VOLUME: u8 = 0x1f;
    /// Swipe the stem to change the volume.
    pub const VOLUME_SWIPE: u8 = 0x25;
    /// Pause media when you fall asleep.
    pub const SLEEP_DETECTION: u8 = 0x35;
    /// Boolean controls use 1 for on, 2 for off.
    pub const ON: u8 = 0x01;
    pub const OFF: u8 = 0x02;
}

/// A control packet. `data` is the full 4-byte value: some controls use more
/// than the first byte (e.g. chime volume), so keep what the AirPods reported.
pub fn control(id: u8, data: [u8; 4]) -> [u8; 11] {
    let [a, b, c, d] = data;
    [0x04, 0x00, 0x04, 0x00, OP_CONTROL, 0x00, id, a, b, c, d]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    Single,
    Right,
    Left,
    Case,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryEntry {
    pub component: Component,
    pub level: u8,
    pub charging: bool,
    /// The pod is out of range / not reporting.
    pub disconnected: bool,
}

/// Ear status of one pod: 0 in ear, 1 out of ear, 2 in the case.
pub const IN_EAR: u8 = 0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Battery(Vec<BatteryEntry>),
    Ear {
        primary: u8,
        secondary: u8,
    },
    Control {
        id: u8,
        data: [u8; 4],
    },
    /// Conversational awareness: 1-2 the user is speaking, higher values mean back to normal.
    Conversation(u8),
    Metadata {
        name: String,
        model: String,
    },
}

pub fn parse(p: &[u8]) -> Option<Event> {
    if p.len() < 6 || p[..4] != [0x04, 0x00, 0x04, 0x00] {
        return None;
    }
    let body = &p[6..];
    match p[4] {
        OP_BATTERY => {
            let count = *body.first()? as usize;
            if count == 0 || body.len() < 1 + 5 * count {
                return None;
            }
            let entries = body[1..]
                .as_chunks::<5>()
                .0
                .iter()
                .take(count)
                .filter_map(|e| {
                    let component = match e[0] {
                        0x01 => Component::Single,
                        0x02 => Component::Right,
                        0x04 => Component::Left,
                        0x08 => Component::Case,
                        _ => return None,
                    };
                    Some(BatteryEntry {
                        component,
                        level: e[2].min(100),
                        charging: e[3] == 0x01,
                        disconnected: e[3] == 0x04,
                    })
                })
                .collect();
            Some(Event::Battery(entries))
        }
        OP_EAR if body.len() >= 2 => Some(Event::Ear {
            primary: body[0],
            secondary: body[1],
        }),
        OP_CONTROL if body.len() >= 2 => {
            let mut data = [0u8; 4];
            let v = &body[1..body.len().min(5)];
            data[..v.len()].copy_from_slice(v);
            Some(Event::Control { id: body[0], data })
        }
        OP_CONVERSATION if body.len() >= 4 => Some(Event::Conversation(body[3])),
        OP_METADATA => {
            // Null-separated printable strings: name, model number, maker, serials…
            let strings: Vec<String> = body
                .split(|&b| b == 0)
                .map(|s| {
                    s.iter()
                        .filter(|b| b.is_ascii_graphic() || **b == b' ' || **b >= 0x80)
                        .copied()
                        .collect::<Vec<u8>>()
                })
                .map(|s| String::from_utf8_lossy(&s).trim().to_string())
                .filter(|s| s.chars().count() >= 2)
                .collect();
            let model = strings
                .iter()
                .find(|s| s.len() == 5 && s.starts_with('A'))
                .cloned()
                .unwrap_or_default();
            Some(Event::Metadata {
                name: strings.first().cloned().unwrap_or_default(),
                model,
            })
        }
        _ => None,
    }
}

/// Model names for Apple's "A" model numbers (left/right/case share a family).
pub fn model_name(model_number: &str) -> Option<&'static str> {
    Some(match model_number {
        "A1523" | "A1722" => "AirPods",
        "A2031" | "A2032" => "AirPods (2e gén.)",
        "A2564" | "A2565" => "AirPods (3e gén.)",
        "A3053" | "A3050" | "A3054" => "AirPods 4",
        "A3055" | "A3056" | "A3057" => "AirPods 4 (ANC)",
        "A2083" | "A2084" => "AirPods Pro",
        "A2698" | "A2699" | "A2931" | "A3047" | "A3048" | "A3049" => "AirPods Pro 2",
        "A3063" | "A3064" | "A3065" => "AirPods Pro 3",
        "A2096" => "AirPods Max",
        _ => return None,
    })
}

// ------------------------------------------------------------------ BLE advertisement

/// Battery (percent, charging) of the left bud, right bud and case.
pub type AdvBattery = [Option<(u8, bool)>; 3];

/// Reads the "proximity pairing" message AirPods broadcast, from Apple's
/// manufacturer data (company id already removed): model id and battery in
/// 10 % steps. Works without any channel, so without a driver on Windows.
#[cfg_attr(not(windows), allow(dead_code))] // Linux gets the battery over AAP
pub fn proximity_battery(d: &[u8]) -> Option<(u16, AdvBattery)> {
    if d.len() < 8 || d[0] != 0x07 {
        return None;
    }
    let model = u16::from_le_bytes([d[3], d[4]]);
    // Bit 0x20 says which bud sends: the nibbles are swapped when it is clear.
    let flipped = d[5] & 0x20 == 0;
    let (hi, lo) = (d[6] >> 4, d[6] & 0x0f);
    let (left, right) = if flipped { (hi, lo) } else { (lo, hi) };
    let charging = d[7] >> 4;
    let (cl, cr) = if flipped { (0b10, 0b01) } else { (0b01, 0b10) };
    let level = |n: u8, c: bool| (n <= 10).then_some((n * 10, c));
    Some((
        model,
        [
            level(left, charging & cl != 0),
            level(right, charging & cr != 0),
            level(d[7] & 0x0f, charging & 0b100 != 0),
        ],
    ))
}

// ------------------------------------------------------------------ L2CAP socket

#[cfg(target_os = "linux")]
pub use l2cap::Socket;

#[cfg(windows)]
pub use win::Socket;

/// Windows offers applications no L2CAP sockets: the PodLink driver
/// (driver/src/lib.rs) opens the channel when its device is opened, and each
/// read or write carries one packet. Unused until the driver is signed.
#[cfg(windows)]
mod win {
    use std::fs::File;
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
        CR_BUFFER_SMALL, CR_SUCCESS,
    };
    use windows::Win32::Foundation::{ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, HANDLE};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, ReadFile, WriteFile};
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::CreateEventW;
    use windows::core::GUID;

    /// GUID_DEVINTERFACE_PODLINK in driver/src/lib.rs.
    const INTERFACE: GUID = GUID::from_u128(0xc21b7466_ddc8_4f27_8083_bedb14d0c928);

    /// Device paths of the driver: one per paired AirPods it is loaded for.
    fn interfaces() -> Vec<String> {
        loop {
            let mut len = 0;
            let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
            // SAFETY: plain configuration manager calls on buffers we own.
            unsafe {
                if CM_Get_Device_Interface_List_SizeW(&mut len, &INTERFACE, None, flags) != CR_SUCCESS {
                    return Vec::new();
                }
                let mut buf = vec![0u16; len as usize];
                match CM_Get_Device_Interface_ListW(&INTERFACE, None, &mut buf, flags) {
                    CR_SUCCESS => return paths(&buf),
                    CR_BUFFER_SMALL => continue, // an interface appeared meanwhile
                    _ => return Vec::new(),
                }
            }
        }
    }

    /// A NUL-separated, double-NUL-terminated list.
    fn paths(buf: &[u16]) -> Vec<String> {
        String::from_utf16_lossy(buf)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    }

    /// Bluetooth node paths end with `&<address>_c00000000#{interface}`.
    fn path_for(paths: Vec<String>, mac: &str) -> Option<String> {
        let id = format!("&{}_", mac.replace(':', "").to_lowercase());
        paths.into_iter().find(|p| p.to_lowercase().contains(&id))
    }

    pub struct Socket {
        file: File,
        closed: AtomicBool,
    }

    impl Socket {
        /// Opens the AAP channel to an already-connected AirPods. `NotFound`
        /// means the driver is not installed or not loaded.
        pub fn connect(mac: &str) -> io::Result<Self> {
            let path = path_for(interfaces(), mac)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "pilote PodLink absent ou non chargé"))?;
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(FILE_FLAG_OVERLAPPED.0)
                .open(path)?;
            Ok(Self {
                file,
                closed: AtomicBool::new(false),
            })
        }

        fn handle(&self) -> HANDLE {
            HANDLE(self.file.as_raw_handle())
        }

        /// Runs one overlapped read or write and waits for it.
        fn io(&self, op: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>) -> io::Result<usize> {
            let h = self.handle();
            // SAFETY: the event and the OVERLAPPED outlive the operation, since we wait for its end.
            unsafe {
                let event = OwnedHandle::from_raw_handle(CreateEventW(None, true, false, None)?.0);
                let mut ov = OVERLAPPED {
                    hEvent: HANDLE(event.as_raw_handle()),
                    ..Default::default()
                };
                if let Err(e) = op(h, &mut ov)
                    && e.code() != ERROR_IO_PENDING.to_hresult()
                {
                    return Err(e.into());
                }
                // shutdown() may have run just before the read started.
                if self.closed.load(Ordering::SeqCst) {
                    let _ = CancelIoEx(h, Some(&ov));
                }
                let mut n = 0;
                GetOverlappedResult(h, &ov, &mut n, true)?;
                Ok(n as usize)
            }
        }

        pub fn send(&self, data: &[u8]) -> io::Result<()> {
            // SAFETY: `data` stays borrowed until `io` has waited for the write.
            self.io(|h, ov| unsafe { WriteFile(h, Some(data), None, Some(ov)) })
                .map(|_| ())
        }

        /// Blocks until a packet arrives. Returns 0 when the channel is closed.
        pub fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
            if self.closed.load(Ordering::SeqCst) {
                return Ok(0);
            }
            // SAFETY: `buf` stays borrowed until `io` has waited for the read.
            match self.io(|h, ov| unsafe { ReadFile(h, Some(buf), None, Some(ov)) }) {
                Err(e) if e.raw_os_error() == Some(ERROR_OPERATION_ABORTED.0 as i32) => Ok(0),
                r => r,
            }
        }

        /// Wakes up a blocked `recv`; dropping the socket closes the channel.
        pub fn shutdown(&self) {
            self.closed.store(true, Ordering::SeqCst);
            // SAFETY: valid handle; cancels this process's pending reads on it.
            let _ = unsafe { CancelIoEx(self.handle(), None) };
        }
    }

    #[test]
    fn finds_the_path_of_these_airpods() {
        let buf: Vec<u16> = "\\\\?\\BTHENUM#{74ec2172-0bad-4d01-8f77-997b2be0722a}_VID&0001004c_PID&2027#8&3a358462&0&ECE9D28E2D65_C00000000#{c21b7466-ddc8-4f27-8083-bedb14d0c928}\0\\\\?\\BTHENUM#x#8&1&0&112233445566_C00000000#{c}\0\0"
            .encode_utf16()
            .collect();
        let found = paths(&buf);
        assert_eq!(found.len(), 2);
        assert!(
            path_for(found.clone(), "EC:E9:D2:8E:2D:65")
                .unwrap()
                .contains("ECE9D28E2D65")
        );
        assert!(path_for(found, "AA:BB:CC:DD:EE:FF").is_none());
    }
}

#[cfg(target_os = "linux")]
mod l2cap {
    use super::PSM;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    const AF_BLUETOOTH: libc::c_int = 31;
    const BTPROTO_L2CAP: libc::c_int = 0;

    #[repr(C)]
    struct SockaddrL2 {
        family: libc::sa_family_t,
        psm: u16,
        bdaddr: [u8; 6],
        cid: u16,
        bdaddr_type: u8,
    }

    pub struct Socket(OwnedFd);

    impl Socket {
        /// Opens the AAP channel to an already-connected AirPods (BR/EDR).
        pub fn connect(mac: &str) -> io::Result<Self> {
            let mut bdaddr = [0u8; 6];
            let parts: Vec<&str> = mac.split(':').collect();
            if parts.len() != 6 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "adresse MAC invalide"));
            }
            for (i, part) in parts.iter().enumerate() {
                // bdaddr is stored least-significant byte first.
                bdaddr[5 - i] = u8::from_str_radix(part, 16)
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "adresse MAC invalide"))?;
            }
            // SAFETY: plain socket syscalls; the fd is owned right after creation.
            unsafe {
                let fd = libc::socket(AF_BLUETOOTH, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, BTPROTO_L2CAP);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                let sock = Socket(OwnedFd::from_raw_fd(fd));
                let addr = SockaddrL2 {
                    family: AF_BLUETOOTH as libc::sa_family_t,
                    psm: PSM.to_le(),
                    bdaddr,
                    cid: 0,
                    bdaddr_type: 0, // BDADDR_BREDR
                };
                let r = libc::connect(
                    fd,
                    &addr as *const SockaddrL2 as *const libc::sockaddr,
                    std::mem::size_of::<SockaddrL2>() as libc::socklen_t,
                );
                if r < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(sock)
            }
        }

        pub fn send(&self, data: &[u8]) -> io::Result<()> {
            // SAFETY: valid fd and buffer.
            let n = unsafe { libc::send(self.0.as_raw_fd(), data.as_ptr().cast(), data.len(), libc::MSG_NOSIGNAL) };
            if n < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        }

        /// Blocks until a packet arrives. Returns 0 when the channel is closed.
        pub fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
            loop {
                // SAFETY: valid fd and buffer.
                let n = unsafe { libc::recv(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
                if n >= 0 {
                    return Ok(n as usize);
                }
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err);
                }
            }
        }

        /// Wakes up a blocked `recv` and closes the channel.
        pub fn shutdown(&self) {
            // SAFETY: valid fd.
            unsafe { libc::shutdown(self.0.as_raw_fd(), libc::SHUT_RDWR) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proximity_battery_reads_both_orders() {
        // AirPods Pro 3 (0x2027), right bud sending: left 50, right 70, case 80 charging.
        let mut d = [0x07, 0x19, 0x01, 0x27, 0x20, 0x2b, 0x75, 0x48, 0x00];
        let (model, b) = proximity_battery(&d).unwrap();
        assert_eq!(model, 0x2027);
        assert_eq!(b, [Some((50, false)), Some((70, false)), Some((80, true))]);
        // Other bud sending: nibbles swapped; 0xf = unknown; left charging.
        d[5] = 0x0b;
        d[6] = 0x5f;
        d[7] = 0x2a;
        let (_, b) = proximity_battery(&d).unwrap();
        assert_eq!(b, [Some((50, true)), None, Some((100, false))]);
        assert!(proximity_battery(&[0x10, 0x05, 0, 0, 0, 0, 0, 0]).is_none());
    }

    #[test]
    fn battery() {
        let p = [
            0x04, 0x00, 0x04, 0x00, 0x04, 0x00, 0x03, //
            0x02, 0x01, 0x64, 0x02, 0x01, // right 100 discharging
            0x04, 0x01, 0x37, 0x01, 0x01, // left 55 charging
            0x08, 0x01, 0x20, 0x04, 0x01, // case 32 disconnected
        ];
        assert!(parse(&p[..p.len() - 1]).is_none());
        let Some(Event::Battery(b)) = parse(&p) else { panic!() };
        assert_eq!(b.len(), 3);
        assert_eq!(
            b[0],
            BatteryEntry {
                component: Component::Right,
                level: 100,
                charging: false,
                disconnected: false
            }
        );
        assert_eq!(
            b[1],
            BatteryEntry {
                component: Component::Left,
                level: 55,
                charging: true,
                disconnected: false
            }
        );
        assert!(b[2].disconnected);
    }

    #[test]
    fn noise_and_ear() {
        assert_eq!(
            parse(&[4, 0, 4, 0, 9, 0, 0x0d, 3, 0, 0, 0]),
            Some(Event::Control {
                id: ctl::LISTENING_MODE,
                data: [3, 0, 0, 0]
            })
        );
        assert_eq!(
            parse(&[4, 0, 4, 0, 9, 0, 0x1f, 0x55, 0x50, 0, 0]),
            Some(Event::Control {
                id: ctl::CHIME_VOLUME,
                data: [0x55, 0x50, 0, 0]
            })
        );
        assert_eq!(
            parse(&[4, 0, 4, 0, 6, 0, 0, 1]),
            Some(Event::Ear {
                primary: 0,
                secondary: 1
            })
        );
        assert_eq!(parse(&[4, 0, 4, 0, 0x4b, 0, 2, 0, 1, 2]), Some(Event::Conversation(2)));
        assert_eq!(
            control(ctl::LISTENING_MODE, [2, 0, 0, 0]),
            [4, 0, 4, 0, 9, 0, 0x0d, 2, 0, 0, 0]
        );
        assert_eq!(parse(&[0, 0, 4, 0, 1, 0]), None);
    }

    #[test]
    fn metadata() {
        let mut p = vec![4, 0, 4, 0, 0x1d, 0, 2, 0xed, 0, 4, 0];
        p.extend_from_slice(b"AirPods Pro de Camille\0A2931\0Apple Inc.\0");
        let Some(Event::Metadata { name, model }) = parse(&p) else {
            panic!()
        };
        assert_eq!(name, "AirPods Pro de Camille");
        assert_eq!(model, "A2931");
        assert_eq!(model_name(&model), Some("AirPods Pro 2"));
    }

    #[test]
    fn real_airpods_pro_3() {
        let mut p = vec![4, 0, 4, 0, 0x1d, 0, 2, 0xf2, 0, 4, 0];
        p.extend_from_slice(b"AirPods Pro de Sam\0A3063\0Apple Inc.\0XXXXXXXXXX\0");
        let Some(Event::Metadata { name, model }) = parse(&p) else {
            panic!()
        };
        assert_eq!(name, "AirPods Pro de Sam");
        assert_eq!(model_name(&model), Some("AirPods Pro 3"));
        // Battery as sent with both pods in ears and the case away.
        let b = [4, 0, 4, 0, 4, 0, 3, 2, 1, 0x64, 2, 1, 4, 1, 0x61, 2, 1, 8, 1, 0, 4, 1];
        let Some(Event::Battery(b)) = parse(&b) else { panic!() };
        assert_eq!(
            (b[1].component, b[1].level, b[1].charging),
            (Component::Left, 97, false)
        );
        assert!(b[2].disconnected);
    }
}
