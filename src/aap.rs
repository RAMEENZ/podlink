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

// ------------------------------------------------------------------ L2CAP socket

#[cfg(target_os = "linux")]
pub use l2cap::Socket;

/// Windows offers applications no L2CAP channels: the daemon never opens one there.
#[cfg(not(target_os = "linux"))]
pub struct Socket;

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
impl Socket {
    pub fn connect(_mac: &str) -> std::io::Result<Self> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    pub fn send(&self, _data: &[u8]) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    pub fn recv(&self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Ok(0)
    }
    pub fn shutdown(&self) {}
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
    fn battery() {
        let p = [
            0x04, 0x00, 0x04, 0x00, 0x04, 0x00, 0x03, //
            0x02, 0x01, 0x64, 0x02, 0x01, // right 100 discharging
            0x04, 0x01, 0x37, 0x01, 0x01, // left 55 charging
            0x08, 0x01, 0x20, 0x04, 0x01, // case 32 disconnected
        ];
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
