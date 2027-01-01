//! Linux HCI transport for an exclusively assigned, already powered adapter.
use crate::ble::{Advertisement, Radio};
use crate::hardware::{HardwareError, HardwareResult};
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::{
    fs::File,
    io::{self, Read},
    mem,
    os::fd::RawFd,
    time::{Duration, Instant},
};

static OWNERS: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());

pub struct LinuxRadio {
    index: u16,
    socket: Option<HciSocket>,
}

/// Resolve an unambiguous USB controller. Never fall back to the speaker.
pub fn dedicated_usb(audio: u16) -> HardwareResult<u16> {
    let mut devices = Vec::new();
    let error = |_| HardwareError::Driver("cannot inspect Bluetooth adapters".into());
    for item in std::fs::read_dir("/sys/class/bluetooth").map_err(error)? {
        let item = item.map_err(error)?;
        if let Some(index) = item
            .file_name()
            .to_string_lossy()
            .strip_prefix("hci")
            .and_then(|n| n.parse::<u16>().ok())
        {
            let path = item.path().canonicalize().map_err(error)?;
            if path.iter().any(|part| {
                part.to_string_lossy()
                    .strip_prefix("usb")
                    .and_then(|n| n.parse::<u16>().ok())
                    .is_some()
            }) {
                devices.push(index);
            }
        }
    }
    select_usb(&devices, audio)
}

fn select_usb(indices: &[u16], audio: u16) -> HardwareResult<u16> {
    match indices {
        [only] if *only != audio && *only != u16::MAX => Ok(*only),
        _ => Err(HardwareError::Driver(
            "expected one dedicated USB transmitter".into(),
        )),
    }
}

#[test]
fn usb_selection_fails_closed() {
    assert_eq!(select_usb(&[3], 0).unwrap(), 3);
    for ids in [&[][..], &[0], &[1, 2]] {
        assert!(select_usb(ids, 0).is_err());
    }
}

impl LinuxRadio {
    /// Supervisor cleanup after the previous owner has exited.
    /// A disallowed command is not confirmation of a stopped advertisement.
    pub fn emergency_stop(&mut self) -> HardwareResult<()> {
        if self.socket.is_some() {
            return self.stop();
        }
        let socket = HciSocket::open(self.index)?;
        let op = opcode(OGF_LE_CTL, OCF_LE_SET_ADVERTISE_ENABLE);
        let status = socket.command_response(op, &[0])?;
        confirm_shutdown(op, status, || {
            // LE Set Advertising Parameters is disallowed during legacy advertising.
            // Probe only after the former owner exits. Never enable transmission.
            socket.set_advertising_parameters(Duration::from_millis(640), 3, false)
        })
    }

    /// Reserve the dedicated advertising adapter. Never touch the audio controller.
    pub fn new(index: u16, audio_index: Option<u16>) -> HardwareResult<Self> {
        if index == u16::MAX || Some(index) == audio_index {
            return Err(HardwareError::Driver(
                "select a dedicated BLE adapter".into(),
            ));
        }
        if !OWNERS.lock().unwrap().insert(index) {
            return Err(HardwareError::Driver("BLE adapter already reserved".into()));
        }
        Ok(Self {
            index,
            socket: None,
        })
    }
}

impl Radio for LinuxRadio {
    fn start(&mut self, ad: &Advertisement) -> HardwareResult<()> {
        self.stop()?;
        let socket = HciSocket::open(self.index)?;
        self.socket = Some(socket);
        let device = self.socket.as_ref().unwrap();
        device.prepare_advertising()?;
        device.set_random_address(random_static_address()?)?;
        device.set_advertising_parameters(ad.interval(), ad.kind(), true)?;
        device.set_advertising_data(ad.bytes())?;
        device.set_advertising_enable(true)
    }

    fn replace(&mut self, previous: &Advertisement, next: &Advertisement) -> HardwareResult<()> {
        if let Some(device) = &self.socket {
            // Keep the address stable only inside this lease. Disable before
            // updating legacy data, and reconfigure only on a mode change.
            device.set_advertising_enable(false)?;
            let changed = previous.interval() != next.interval() || previous.kind() != next.kind();
            let result = if changed {
                device.set_advertising_parameters(next.interval(), next.kind(), true)
            } else {
                Ok(())
            };
            if result
                .and_then(|_| device.set_advertising_data(next.bytes()))
                .and_then(|_| device.set_advertising_enable(true))
                .is_ok()
            {
                return Ok(());
            }
            // Some controllers require a fresh initialization after a data change.
            // start() first confirms the previous advertisement is disabled.
        }
        self.start(next)
    }

    fn stop(&mut self) -> HardwareResult<()> {
        if let Some(device) = &self.socket {
            device.set_advertising_enable(false)?;
            self.socket = None;
        }
        Ok(())
    }
}

impl Drop for LinuxRadio {
    fn drop(&mut self) {
        let _ = self.stop();
        OWNERS.lock().unwrap().remove(&self.index);
    }
}

const AF_BLUETOOTH: libc::c_int = 31;
const BTPROTO_HCI: libc::c_int = 1;
const HCI_CHANNEL_RAW: u16 = 0;
const SOL_HCI: libc::c_int = 0;
const HCI_FILTER: libc::c_int = 2;
const HCI_COMMAND_PKT: u8 = 0x01;
const HCI_EVENT_PKT: u8 = 0x04;
const EVT_CMD_COMPLETE: u8 = 0x0e;
const EVT_CMD_STATUS: u8 = 0x0f;
const OGF_LE_CTL: u16 = 0x08;
const OCF_LE_SET_RANDOM_ADDRESS: u16 = 0x0005;
const OCF_LE_SET_ADV_PARAMETERS: u16 = 0x0006;
const OCF_LE_SET_ADV_DATA: u16 = 0x0008;
const OCF_LE_SET_ADVERTISE_ENABLE: u16 = 0x000a;

#[repr(C)]
struct SockAddrHci {
    hci_family: libc::sa_family_t,
    hci_dev: u16,
    hci_channel: u16,
}

#[repr(C)]
struct HciFilter {
    type_mask: u32,
    event_mask: [u32; 2],
    opcode: u16,
}

struct HciSocket {
    fd: RawFd,
}

impl HciSocket {
    fn open(adapter_index: u16) -> HardwareResult<Self> {
        let fd = unsafe {
            libc::socket(
                AF_BLUETOOTH,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                BTPROTO_HCI,
            )
        };

        if fd < 0 {
            return Err(last_error("open HCI socket"));
        }

        let socket = Self { fd };
        socket.bind(adapter_index)?;
        socket.set_event_filter()?;
        socket.set_timeout(libc::SO_RCVTIMEO, Duration::from_millis(300))?;
        socket.set_timeout(libc::SO_SNDTIMEO, Duration::from_millis(300))?;
        Ok(socket)
    }

    fn bind(&self, adapter_index: u16) -> HardwareResult<()> {
        let addr = SockAddrHci {
            hci_family: AF_BLUETOOTH as libc::sa_family_t,
            hci_dev: adapter_index,
            hci_channel: HCI_CHANNEL_RAW,
        };

        let result = unsafe {
            libc::bind(
                self.fd,
                &addr as *const SockAddrHci as *const libc::sockaddr,
                mem::size_of::<SockAddrHci>() as libc::socklen_t,
            )
        };

        if result == 0 {
            Ok(())
        } else {
            Err(last_error(&format!(
                "bind HCI socket to hci{adapter_index}"
            )))
        }
    }

    fn set_timeout(&self, option: libc::c_int, timeout: Duration) -> HardwareResult<()> {
        let timeval = libc::timeval {
            tv_sec: timeout.as_secs() as libc::time_t,
            tv_usec: timeout.subsec_micros() as libc::suseconds_t,
        };

        let result = unsafe {
            libc::setsockopt(
                self.fd,
                libc::SOL_SOCKET,
                option,
                &timeval as *const libc::timeval as *const libc::c_void,
                mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        };

        if result == 0 {
            Ok(())
        } else {
            Err(last_error("set HCI socket timeout"))
        }
    }

    fn set_event_filter(&self) -> HardwareResult<()> {
        let filter = HciFilter {
            type_mask: 1_u32 << HCI_EVENT_PKT,
            event_mask: [event_mask(EVT_CMD_COMPLETE) | event_mask(EVT_CMD_STATUS), 0],
            opcode: 0,
        };

        let result = unsafe {
            libc::setsockopt(
                self.fd,
                SOL_HCI,
                HCI_FILTER,
                &filter as *const HciFilter as *const libc::c_void,
                mem::size_of::<HciFilter>() as libc::socklen_t,
            )
        };

        if result == 0 {
            Ok(())
        } else {
            Err(last_error("set HCI event filter"))
        }
    }

    fn set_advertising_parameters(
        &self,
        advertising_interval: Duration,
        advertising_type: u8,
        random_address: bool,
    ) -> HardwareResult<()> {
        let interval_units = advertising_interval_units(advertising_interval).to_le_bytes();
        let params = [
            interval_units[0],
            interval_units[1],
            interval_units[0],
            interval_units[1],
            advertising_type,
            if random_address { 0x01 } else { 0x00 },
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            0x07,
            0x00,
        ];
        self.send_command(opcode(OGF_LE_CTL, OCF_LE_SET_ADV_PARAMETERS), &params)
    }

    fn set_random_address(&self, address: [u8; 6]) -> HardwareResult<()> {
        self.send_command(opcode(OGF_LE_CTL, OCF_LE_SET_RANDOM_ADDRESS), &address)
    }

    fn set_advertising_data(&self, advertising_data: &[u8]) -> HardwareResult<()> {
        let mut params = [0u8; 32];
        params[0] = advertising_data.len() as u8;
        params[1..1 + advertising_data.len()].copy_from_slice(advertising_data);
        self.send_command(opcode(OGF_LE_CTL, OCF_LE_SET_ADV_DATA), &params)
    }

    fn set_advertising_enable(&self, enabled: bool) -> HardwareResult<()> {
        let params = [if enabled { 1 } else { 0 }];
        let opcode = opcode(OGF_LE_CTL, OCF_LE_SET_ADVERTISE_ENABLE);
        self.send_command(opcode, &params)
    }

    fn prepare_advertising(&self) -> HardwareResult<()> {
        // Some controllers reject disable on an already idle adapter. Only
        // tolerate that response before setup, never for an active lease.
        let op = opcode(OGF_LE_CTL, OCF_LE_SET_ADVERTISE_ENABLE);
        check_status(op, self.command_response(op, &[0])?, true)
    }

    fn send_command(&self, opcode: u16, params: &[u8]) -> HardwareResult<()> {
        check_status(opcode, self.command_response(opcode, params)?, false)
    }

    fn command_response(&self, opcode: u16, params: &[u8]) -> HardwareResult<u8> {
        let mut packet = Vec::with_capacity(params.len() + 4);
        packet.push(HCI_COMMAND_PKT);
        packet.extend_from_slice(&opcode.to_le_bytes());
        packet.push(params.len() as u8);
        packet.extend_from_slice(params);

        let written = unsafe {
            libc::write(
                self.fd,
                packet.as_ptr() as *const libc::c_void,
                packet.len(),
            )
        };

        if written < 0 {
            return Err(last_error(&format!("write HCI command 0x{opcode:04x}")));
        }

        if written as usize != packet.len() {
            return Err(HardwareError::Driver(format!(
                "short HCI command write for opcode 0x{opcode:04x}: {written}/{}",
                packet.len()
            )));
        }

        self.read_command_status(opcode)
    }

    fn read_command_status(&self, opcode: u16) -> HardwareResult<u8> {
        let mut buffer = [0u8; 260];

        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            if Instant::now() >= deadline {
                return Err(HardwareError::Driver(
                    "HCI response deadline expired".into(),
                ));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                continue;
            }
            self.set_timeout(
                libc::SO_RCVTIMEO,
                left.min(Duration::from_millis(300))
                    .max(Duration::from_micros(1)),
            )?;
            let read = unsafe {
                libc::read(
                    self.fd,
                    buffer.as_mut_ptr() as *mut libc::c_void,
                    buffer.len(),
                )
            };

            if read <= 0 {
                return Err(last_error(&format!(
                    "read HCI command status for opcode 0x{opcode:04x}"
                )));
            }

            let packet = &buffer[..read as usize];
            if let Some(status) = command_status(packet, opcode) {
                return Ok(status);
            }
        }
    }
}

impl Drop for HciSocket {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.fd);
        }
    }
}

fn opcode(ogf: u16, ocf: u16) -> u16 {
    (ogf << 10) | (ocf & 0x03ff)
}

fn event_mask(event: u8) -> u32 {
    1_u32 << (event as u32)
}

fn advertising_interval_units(advertising_interval: Duration) -> u16 {
    let micros = advertising_interval.as_micros().clamp(20_000, 10_240_000);
    let units = micros.div_ceil(625).clamp(0x0020, 0x4000);
    units as u16
}

fn random_static_address() -> HardwareResult<[u8; 6]> {
    let mut address = [0u8; 6];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut address))
        .map_err(|error| HardwareError::Driver(format!("read random BLE address: {error}")))?;

    address[5] |= 0xc0;
    if address == [255; 6] || address == [0, 0, 0, 0, 0, 192] {
        address[0] ^= 1;
    }
    Ok(address)
}

fn command_status(packet: &[u8], expected_opcode: u16) -> Option<u8> {
    if packet.len() < 7 || packet.len() != 3 + packet[2] as usize || packet[0] != HCI_EVENT_PKT {
        return None;
    }

    match packet[1] {
        EVT_CMD_COMPLETE if packet.len() >= 7 => {
            let opcode = u16::from_le_bytes([packet[4], packet[5]]);
            (opcode == expected_opcode).then_some(packet[6])
        }
        EVT_CMD_STATUS if packet.len() >= 7 => {
            let opcode = u16::from_le_bytes([packet[5], packet[6]]);
            (opcode == expected_opcode).then_some(packet[3])
        }
        _event => None,
    }
}

fn confirm_shutdown(
    op: u16,
    status: u8,
    probe: impl FnOnce() -> HardwareResult<()>,
) -> HardwareResult<()> {
    if op == 0x200a && status == 0x0c {
        return probe();
    }
    check_status(op, status, false)
}

#[test]
fn redundant_shutdown_requires_independent_idle_confirmation() {
    assert!(confirm_shutdown(0x200a, 0, || panic!()).is_ok());
    assert!(confirm_shutdown(0x200a, 0x0c, || Ok(())).is_ok());
    assert!(confirm_shutdown(0x200a, 0x0c, || check_status(0x2006, 0x0c, false)).is_err());
    assert!(confirm_shutdown(0x200a, 1, || panic!()).is_err());
    assert!(confirm_shutdown(0x2006, 0x0c, || panic!()).is_err());
}

fn check_status(op: u16, status: u8, initial_disable: bool) -> HardwareResult<()> {
    if status == 0 || (initial_disable && op == 0x200a && status == 0x0c) {
        Ok(())
    } else {
        Err(HardwareError::Driver(format!(
            "HCI command 0x{op:04x} failed with status 0x{status:02x}"
        )))
    }
}

fn last_error(action: &str) -> HardwareError {
    HardwareError::Driver(format!("{action}: {}", io::Error::last_os_error()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adapter_reservation_is_local_and_exclusive() {
        assert!(LinuxRadio::new(7, Some(7)).is_err());
        let first = LinuxRadio::new(7, Some(0)).unwrap();
        assert!(LinuxRadio::new(7, None).is_err());
        drop(first);
        assert!(LinuxRadio::new(7, None).is_ok());
    }
    #[test]
    fn only_initial_disable_accepts_command_disallowed() {
        assert!(check_status(0x200a, 0x0c, true).is_ok());
        assert!(check_status(0x200a, 0x0c, false).is_err());
        assert!(check_status(0x200a, 0x03, true).is_err());
        assert!(check_status(0x2006, 0x0c, true).is_err());
        assert!(check_status(0x200a, 0, false).is_ok());
    }

    #[test]
    fn controller_responses_must_match() {
        assert_eq!(advertising_interval_units(Duration::from_millis(20)), 32);
        let ok = [4, 14, 4, 1, 10, 32, 0];
        assert_eq!(command_status(&ok, 0x200a), Some(0));
        assert_eq!(command_status(&ok, 0x2008), None);
        assert_eq!(command_status(&ok[..6], 0x200a), None);
        assert_eq!(command_status(&[4, 15, 4, 12, 1, 10, 32], 0x200a), Some(12));
    }
}
