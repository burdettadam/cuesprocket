use crate::hardware::{BandScan, BandScanner, HardwareError, HardwareResult};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::thread;
use std::time::Duration;

const PN532_HOST_TFI: u8 = 0xD4;
const PN532_DEVICE_TFI: u8 = 0xD5;
const PN532_ACK_FRAME: [u8; 6] = [0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00];
const PN532_HSU_AUTOBAUD_RATE: u32 = 9_600;
const PN532_HSU_AUTOBAUD: [u8; 3] = [0x30, 0x61, 0x72];
const PN532_INIT_TIMEOUT_RETRY_LIMIT: u8 = 3;
// The tested Elechouse-style CH340 boards wake reliably when these bytes are
// written immediately before the first PN532 frame.
const PN532_HSU_WAKEUP: [u8; 5] = [0x55, 0x55, 0x00, 0x00, 0x00];

#[derive(Clone, Copy, Debug, Default)]
pub struct ReaderStats {
    pub polls: u64,
    pub timeouts: u64,
    pub corrupt: u64,
    pub stale: u64,
    pub reinitializations: u64,
    pub targets: u64,
}

pub struct Pn532Scanner<P> {
    port: P,
    reader_name: String,
    present_clear_ms: i64,
    same_tag_rescan_ms: i64,
    stats: ReaderStats,
    failures: u8,
    drain_bridge: bool,
    primed: bool,
    missing_reads: u8,
    initialized: bool,
    inline_wakeup_pending: bool,
    init_timeout_count: u8,
    present_uid_hash: Option<String>,
    present_last_seen_mono_ms: Option<i64>,
    present_missing_since_mono_ms: Option<i64>,
}

impl Pn532Scanner<Box<dyn serialport::SerialPort>> {
    pub fn open(
        port_name: &str,
        baud_rate: u32,
        timeout: Duration,
        reader_name: String,
        present_clear_ms: i64,
        same_tag_rescan_ms: i64,
        hsu_autobaud: bool,
    ) -> HardwareResult<Self> {
        let mut port = serialport::new(port_name, baud_rate)
            .timeout(timeout)
            .open()
            .map_err(|error| {
                HardwareError::Driver(format!(
                    "could not open PN532 serial port {port_name}: {error}"
                ))
            })?;
        prepare_hsu_port(port.as_mut(), baud_rate, hsu_autobaud)?;

        Ok(Self::new_with_timing(
            port,
            reader_name,
            present_clear_ms,
            same_tag_rescan_ms,
        ))
    }
}

impl<P> Pn532Scanner<P>
where
    P: Read + Write + Send,
{
    #[cfg(test)]
    fn new(port: P, reader_name: String, scan_debounce_ms: i64) -> Self {
        Self::new_with_timing(port, reader_name, scan_debounce_ms, scan_debounce_ms)
    }

    fn new_with_timing(
        port: P,
        reader_name: String,
        present_clear_ms: i64,
        same_tag_rescan_ms: i64,
    ) -> Self {
        Self {
            port,
            reader_name,
            present_clear_ms: present_clear_ms.max(0),
            same_tag_rescan_ms: same_tag_rescan_ms.max(0),
            stats: ReaderStats::default(),
            failures: 0,
            drain_bridge: false,
            primed: false,
            missing_reads: 0,
            initialized: false,
            inline_wakeup_pending: true,
            init_timeout_count: 0,
            present_uid_hash: None,
            present_last_seen_mono_ms: None,
            present_missing_since_mono_ms: None,
        }
    }

    /// Select the delayed FIFO startup path for a known buffered adapter.
    /// Call immediately after opening. Unbuffered adapters retain auto-detection.
    pub fn with_buffered_start(mut self) -> Self {
        self.drain_bridge = true;
        self
    }

    pub fn stats(&self) -> ReaderStats {
        self.stats
    }

    fn ensure_initialized(&mut self) -> HardwareResult<()> {
        if self.initialized {
            return Ok(());
        }

        self.wake_up()?;
        let response = self.send_command(0x14, &[0x01])?;
        match response.first().copied() {
            None | Some(0x00) => {
                // RFConfiguration MaxRetries. Keep ATR and PSL defaults and
                // perform one passive activation per host poll (no retries).
                self.send_command(0x32, &[0x05, 0xFF, 0x01, 0x00])?;
                self.initialized = true;
                Ok(())
            }
            Some(status) => Err(HardwareError::Driver(format!(
                "PN532 SAMConfiguration failed with status 0x{status:02X}"
            ))),
        }
    }

    fn wake_up(&mut self) -> HardwareResult<()> {
        self.inline_wakeup_pending = true;
        Ok(())
    }

    fn send_command(&mut self, command: u8, params: &[u8]) -> HardwareResult<Vec<u8>> {
        let mut payload = Vec::with_capacity(params.len() + 2);
        payload.push(PN532_HOST_TFI);
        payload.push(command);
        payload.extend_from_slice(params);

        let frame = build_pn532_frame(&payload);
        let mut command_bytes = Vec::with_capacity(frame.len() + PN532_HSU_WAKEUP.len());
        if self.inline_wakeup_pending {
            command_bytes.extend_from_slice(&PN532_HSU_WAKEUP);
            self.inline_wakeup_pending = false;
        }
        command_bytes.extend_from_slice(&frame);

        self.port
            .write_all(&command_bytes)
            .and_then(|_| self.port.flush())
            .map_err(|error| HardwareError::Driver(format!("PN532 write failed: {error}")))?;

        if self.drain_bridge && command != 0x4A {
            // Only setup commands need a read-only FIFO drain.
            thread::sleep(Duration::from_millis(16));
            self.port
                .write_all(&build_pn532_frame(&[PN532_HOST_TFI, 0x02]))
                .and_then(|_| self.port.flush())
                .map_err(|e| HardwareError::Driver(format!("PN532 drain write failed: {e}")))?;
        }
        if self.drain_bridge && command == 0x4A && !self.primed {
            // On delayed USB bridges the last setup drain is the boundary
            // marker. Its tail arrives with the first search response. An
            // ACK alone is insufficient; sending early cancels selection.
            self.read_response(0x02)?;
            self.port
                .write_all(&frame)
                .and_then(|_| self.port.flush())
                .map_err(|e| HardwareError::Driver(format!("PN532 prime failed: {e}")))?;
            self.primed = true;
        }
        // Each subsequent search releases the preceding complete reply.
        self.read_response(command)
    }

    fn read_response(&mut self, command: u8) -> HardwareResult<Vec<u8>> {
        // Per-read timeouts alone never expire on a continuous noise stream.
        let mut input = ResponseBudget {
            port: &mut self.port,
            deadline: std::time::Instant::now() + Duration::from_millis(500),
            remaining: 1024,
        };
        // A slow wake-up can straddle several serial reads. Do not resend
        // SAMConfiguration while its acknowledgement is still in flight.
        let started = std::time::Instant::now();
        let response = loop {
            match read_pn532_frame(&mut input) {
                Ok(Pn532Frame::Ack) => continue,
                Ok(Pn532Frame::Data(bytes))
                    if command != 0x02
                        && self.drain_bridge
                        && bytes.starts_with(&[PN532_DEVICE_TFI, 0x03]) =>
                {
                    continue
                }
                // Drain late replies to other reader commands within the same
                // byte/time budget. Never interpret them as a tag or absence.
                Ok(Pn532Frame::Data(bytes))
                    if bytes.first() == Some(&PN532_DEVICE_TFI)
                        && matches!(bytes.get(1), Some(0x15 | 0x33 | 0x4B))
                        && bytes[1] != command.wrapping_add(1) =>
                {
                    self.stats.stale += 1;
                }
                Ok(Pn532Frame::Data(bytes)) => break bytes,
                Err(e)
                    if command == 0x14
                        && is_pn532_poll_timeout(&e)
                        && started.elapsed() < Duration::from_millis(120) =>
                {
                    thread::sleep(Duration::from_millis(2))
                }
                Err(e) => return Err(e),
            }
        };
        if response.len() < 2 {
            return Err(HardwareError::Driver(
                "PN532 response payload was too short".to_string(),
            ));
        }

        let expected_response_code = command.wrapping_add(1);
        if response[0] != PN532_DEVICE_TFI || response[1] != expected_response_code {
            return Err(HardwareError::Driver(format!(
                "PN532 response header mismatch: expected [0x{PN532_DEVICE_TFI:02X}, 0x{expected_response_code:02X}], got [0x{:02X}, 0x{:02X}]",
                response[0], response[1],
            )));
        }

        Ok(response[2..].to_vec())
    }

    fn poll_target(&mut self) -> HardwareResult<Option<Pn532Target>> {
        self.stats.polls += 1;
        let response = self.send_command(0x4A, &[0x01, 0x00])?;
        parse_in_list_passive_target_response(&response)
    }

    fn recover(&mut self, error: HardwareError) -> HardwareResult<Option<BandScan>> {
        if is_pn532_poll_timeout(&error) {
            self.stats.timeouts += 1;
        } else if is_pn532_transient_poll_error(&error) {
            self.stats.corrupt += 1;
        } else {
            return Err(error);
        }
        self.missing_reads = 0;
        self.present_missing_since_mono_ms = None;
        self.failures += 1;
        if self.failures >= 3 || self.drain_bridge {
            self.primed = false;
            self.initialized = false;
            self.inline_wakeup_pending = true;
            if self.stats.stale > 0 {
                self.drain_bridge = true;
            }
            self.stats.reinitializations += 1;
            self.failures = 0;
        }
        Ok(None)
    }

    fn note_no_target(&mut self, now_mono_ms: i64) {
        if self.present_uid_hash.is_none() {
            self.present_last_seen_mono_ms = None;
            self.missing_reads = 0;
            self.present_missing_since_mono_ms = None;
            return;
        }

        self.missing_reads = self.missing_reads.saturating_add(1);
        if self.present_missing_since_mono_ms.is_none() {
            self.present_missing_since_mono_ms = Some(now_mono_ms);
        }

        if self.missing_reads >= 2
            && self
                .present_missing_since_mono_ms
                .is_some_and(|missing_since| now_mono_ms - missing_since >= self.present_clear_ms)
        {
            self.clear_present_target();
        }
    }

    fn should_emit_scan(&self, now_mono_ms: i64, uid_hash: &str) -> bool {
        let Some(previous_hash) = &self.present_uid_hash else {
            return true;
        };

        if previous_hash != uid_hash {
            return true;
        }

        self.missing_reads >= 2
            && self
                .present_missing_since_mono_ms
                .is_some_and(|missing_since| now_mono_ms - missing_since >= self.same_tag_rescan_ms)
    }

    fn note_target(&mut self, now_mono_ms: i64, uid_hash: String) {
        self.present_uid_hash = Some(uid_hash);
        self.present_last_seen_mono_ms = Some(now_mono_ms);
        self.missing_reads = 0;
        self.present_missing_since_mono_ms = None;
    }

    fn clear_present_target(&mut self) {
        self.present_uid_hash = None;
        self.present_last_seen_mono_ms = None;
        self.missing_reads = 0;
        self.present_missing_since_mono_ms = None;
    }
}

fn prepare_hsu_port(
    port: &mut dyn serialport::SerialPort,
    target_baud_rate: u32,
    hsu_autobaud: bool,
) -> HardwareResult<()> {
    let _ = port.write_data_terminal_ready(true);
    let _ = port.write_request_to_send(true);

    if hsu_autobaud {
        port.set_baud_rate(PN532_HSU_AUTOBAUD_RATE)
            .map_err(|error| {
                HardwareError::Driver(format!(
                    "could not set PN532 autobaud rate {PN532_HSU_AUTOBAUD_RATE}: {error}"
                ))
            })?;
        write_hsu_autobaud(port)?;
        thread::sleep(Duration::from_millis(20));
    }

    port.set_baud_rate(target_baud_rate).map_err(|error| {
        HardwareError::Driver(format!(
            "could not set PN532 serial baud rate {target_baud_rate}: {error}"
        ))
    })?;
    let _ = port.clear(serialport::ClearBuffer::All);

    Ok(())
}

fn write_hsu_autobaud<W>(port: &mut W) -> HardwareResult<()>
where
    W: Write + ?Sized,
{
    port.write_all(&PN532_HSU_AUTOBAUD)
        .and_then(|_| port.flush())
        .map_err(|error| HardwareError::Driver(format!("PN532 autobaud write failed: {error}")))
}

impl<P> BandScanner for Pn532Scanner<P>
where
    P: Read + Write + Send,
{
    fn rearm_after_scene(&mut self) {
        self.clear_present_target();
    }

    fn poll_scan(&mut self, now_mono_ms: i64) -> HardwareResult<Option<BandScan>> {
        if let Err(error) = self.ensure_initialized() {
            if is_pn532_poll_timeout(&error) || is_pn532_transient_poll_error(&error) {
                self.inline_wakeup_pending = true;
                if self.stats.stale > 0 || self.init_timeout_count >= 1 {
                    self.drain_bridge = true;
                }
                if is_pn532_poll_timeout(&error) {
                    self.stats.timeouts += 1;
                } else {
                    self.stats.corrupt += 1;
                }
                self.init_timeout_count = self.init_timeout_count.saturating_add(1);
                if self.init_timeout_count >= PN532_INIT_TIMEOUT_RETRY_LIMIT {
                    self.init_timeout_count = 0;
                    return Err(HardwareError::Driver(format!(
                        "PN532 initialization timed out after {PN532_INIT_TIMEOUT_RETRY_LIMIT} attempts"
                    )));
                }

                return Ok(None);
            }

            return Err(error);
        }
        self.init_timeout_count = 0;

        let result = match self.poll_target() {
            Ok(reply) => reply,
            Err(error) => return self.recover(error),
        };
        self.failures = 0;
        let Some(target) = result else {
            self.note_no_target(now_mono_ms);
            return Ok(None);
        };

        self.stats.targets += 1;
        let uid_hash = sha256_hex_upper(&target.uid);
        if !self.should_emit_scan(now_mono_ms, &uid_hash) {
            self.note_target(now_mono_ms, uid_hash);
            return Ok(None);
        }

        self.note_target(now_mono_ms, uid_hash.clone());

        Ok(Some(BandScan {
            uid_hash,
            uid: Some(target.uid),
            atqa: Some(target.atqa),
            sak: Some(target.sak),
            ats: target.ats,
            raw_target_data: Some(target.raw_data),
            tag_type: "iso14443a".to_string(),
            reader: self.reader_name.clone(),
            scan_mono_ms: now_mono_ms,
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pn532Target {
    uid: Vec<u8>,
    atqa: [u8; 2],
    sak: u8,
    ats: Option<Vec<u8>>,
    raw_data: Vec<u8>,
}

fn parse_in_list_passive_target_response(data: &[u8]) -> HardwareResult<Option<Pn532Target>> {
    if data == [0] {
        return Ok(None);
    }

    if data.len() < 6 {
        return Err(HardwareError::Driver(format!(
            "PN532 InListPassiveTarget response was too short: {} bytes",
            data.len()
        )));
    }

    let uid_len = data[5] as usize;
    let uid_start = 6;
    let uid_end = uid_start + uid_len;
    if data.len() < uid_end {
        return Err(HardwareError::Driver(format!(
            "PN532 target UID length {uid_len} exceeded response size {}",
            data.len()
        )));
    }

    let ats = data
        .get(uid_end..)
        .filter(|bytes| !bytes.is_empty())
        .map(<[u8]>::to_vec);

    Ok(Some(Pn532Target {
        uid: data[uid_start..uid_end].to_vec(),
        atqa: [data[2], data[3]],
        sak: data[4],
        ats,
        raw_data: data.to_vec(),
    }))
}

#[derive(Debug, PartialEq, Eq)]
enum Pn532Frame {
    Ack,
    Data(Vec<u8>),
}

fn build_pn532_frame(payload: &[u8]) -> Vec<u8> {
    let len = payload.len() as u8;
    let lcs = (!len).wrapping_add(1);
    let dcs = (!checksum(payload)).wrapping_add(1);
    let mut frame = Vec::with_capacity(payload.len() + 7);
    frame.extend_from_slice(&[0x00, 0x00, 0xFF, len, lcs]);
    frame.extend_from_slice(payload);
    frame.extend_from_slice(&[dcs, 0x00]);
    frame
}

struct ResponseBudget<'a, R> {
    port: &'a mut R,
    deadline: std::time::Instant,
    remaining: usize,
}

impl<R: Read> Read for ResponseBudget<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Error, ErrorKind};
        if self.remaining == 0 || std::time::Instant::now() >= self.deadline {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "PN532 response budget exceeded",
            ));
        }
        let n = buf.len().min(self.remaining);
        let count = self.port.read(&mut buf[..n])?;
        self.remaining -= count;
        Ok(count)
    }
}

fn read_pn532_frame<R>(reader: &mut R) -> HardwareResult<Pn532Frame>
where
    R: Read,
{
    let mut window = [0_u8; 3];
    let mut filled = 0_usize;

    loop {
        let mut next = [0_u8; 1];
        reader.read_exact(&mut next).map_err(|error| {
            HardwareError::Driver(format!(
                "PN532 read failed while waiting for frame preamble: {error}"
            ))
        })?;

        if filled < window.len() {
            window[filled] = next[0];
            filled += 1;
        } else {
            window[0] = window[1];
            window[1] = window[2];
            window[2] = next[0];
        }

        if filled == window.len() && window == [0x00, 0x00, 0xFF] {
            break;
        }
    }

    let mut header = [0_u8; 2];
    reader.read_exact(&mut header).map_err(|error| {
        HardwareError::Driver(format!(
            "PN532 read failed while reading frame header: {error}"
        ))
    })?;

    let len = header[0];
    let lcs = header[1];
    if len == 0 && lcs == 0xFF {
        let mut ack_tail = [0_u8; 1];
        reader.read_exact(&mut ack_tail).map_err(|error| {
            HardwareError::Driver(format!(
                "PN532 read failed while reading ACK frame: {error}"
            ))
        })?;

        if [0x00, 0x00, 0xFF, len, lcs, ack_tail[0]] != PN532_ACK_FRAME {
            return Err(HardwareError::Driver(
                "PN532 returned an invalid ACK frame".to_string(),
            ));
        }

        return Ok(Pn532Frame::Ack);
    }

    if len.wrapping_add(lcs) != 0 {
        return Err(HardwareError::Driver(format!(
            "PN532 frame length checksum mismatch: len=0x{len:02X} lcs=0x{lcs:02X}"
        )));
    }

    let mut tail = vec![0_u8; len as usize + 2];
    reader.read_exact(&mut tail).map_err(|error| {
        HardwareError::Driver(format!(
            "PN532 read failed while reading frame payload: {error}"
        ))
    })?;

    let payload = &tail[..len as usize];
    let dcs = tail[len as usize];
    let postamble = tail[len as usize + 1];
    if postamble != 0x00 {
        return Err(HardwareError::Driver(format!(
            "PN532 frame had an invalid postamble 0x{postamble:02X}"
        )));
    }

    if checksum(payload).wrapping_add(dcs) != 0 {
        return Err(HardwareError::Driver(
            "PN532 data checksum did not validate".to_string(),
        ));
    }

    Ok(Pn532Frame::Data(payload.to_vec()))
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0_u8, |sum, byte| sum.wrapping_add(*byte))
}

fn sha256_hex_upper(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

fn is_pn532_poll_timeout(error: &HardwareError) -> bool {
    let HardwareError::Driver(message) = error else {
        return false;
    };

    message.contains("waiting for frame preamble")
        && (message.contains("timed out") || message.contains("Operation timed out"))
}

fn is_pn532_transient_poll_error(error: &HardwareError) -> bool {
    let HardwareError::Driver(message) = error else {
        return false;
    };

    message.contains("PN532 response payload was too short")
        || message.contains("PN532 response header mismatch")
        || message.contains("PN532 InListPassiveTarget response was too short")
        || message.contains("PN532 target UID length")
        || message.contains("PN532 returned an invalid ACK frame")
        || message.contains("PN532 frame length checksum mismatch")
        || message.contains("PN532 read failed while reading ACK frame")
        || message.contains("PN532 read failed while reading frame header")
        || message.contains("PN532 read failed while reading frame payload")
        || message.contains("PN532 frame had an invalid postamble")
        || message.contains("PN532 data checksum did not validate")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Error as IoError, ErrorKind, Read, Result as IoResult, Write};

    #[derive(Default)]
    struct FakeSerial {
        reads: Cursor<Vec<u8>>,
        writes: Vec<u8>,
        timeout_when_empty: bool,
    }

    impl FakeSerial {
        fn with_reads(reads: Vec<u8>) -> Self {
            Self {
                reads: Cursor::new(reads),
                writes: Vec::new(),
                timeout_when_empty: false,
            }
        }

        fn with_timeout_after_reads(reads: Vec<u8>) -> Self {
            Self {
                reads: Cursor::new(reads),
                writes: Vec::new(),
                timeout_when_empty: true,
            }
        }
    }

    impl Read for FakeSerial {
        fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
            if self.timeout_when_empty
                && self.reads.position() as usize >= self.reads.get_ref().len()
            {
                return Err(IoError::new(ErrorKind::TimedOut, "operation timed out"));
            }

            self.reads.read(buf)
        }
    }

    impl Write for FakeSerial {
        fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
            self.writes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> IoResult<()> {
            Ok(())
        }
    }

    #[test]
    fn noise_and_repeated_acks_share_one_read_budget() {
        for bytes in [vec![1; 2048], PN532_ACK_FRAME.repeat(200)] {
            let mut scanner =
                Pn532Scanner::new(FakeSerial::with_reads(bytes), "reader".into(), 100);
            let err = scanner.send_command(2, &[]).unwrap_err();
            assert!(err.to_string().contains("budget exceeded"));
            assert_eq!(scanner.port.reads.position(), 1024);
        }
    }

    #[test]
    fn builds_pn532_host_frame_with_valid_checksums() {
        let frame = build_pn532_frame(&[PN532_HOST_TFI, 0x14, 0x01, 0x14, 0x01]);

        assert_eq!(&frame[..5], &[0x00, 0x00, 0xFF, 0x05, 0xFB]);
        assert_eq!(frame.last().copied(), Some(0x00));
        assert_eq!(checksum(&frame[5..10]).wrapping_add(frame[10]), 0);
    }

    #[test]
    fn writes_hsu_autobaud_sequence_used_by_ch340_pn532_boards() {
        let mut serial = FakeSerial::default();

        write_hsu_autobaud(&mut serial).unwrap();

        assert_eq!(serial.writes, PN532_HSU_AUTOBAUD);
    }

    #[test]
    fn short_tap_survives_late_reply_and_transport_loss_does_not_rearm() {
        let tag = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 1, 1, 0x44, 0, 0x20, 4, 1, 2, 3, 4]);
        let idle = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0]);
        let late = build_pn532_frame(&[PN532_DEVICE_TFI, 0x33]);
        let reads = [init_replies(), late, tag.clone(), idle.clone()].concat();
        let mut scanner = Pn532Scanner::new(
            FakeSerial::with_timeout_after_reads(reads),
            "test".into(),
            200,
        );
        assert!(scanner.poll_scan(0).unwrap().is_some());
        assert!(scanner.poll_scan(30).unwrap().is_none());
        assert!(scanner.poll_scan(300).unwrap().is_none());
        scanner
            .port
            .reads
            .get_mut()
            .extend([tag.clone(), idle.clone(), idle, tag].concat());
        assert!(scanner.poll_scan(340).unwrap().is_none());
        assert!(scanner.poll_scan(380).unwrap().is_none());
        assert!(scanner.poll_scan(620).unwrap().is_none());
        assert!(scanner.poll_scan(650).unwrap().is_some());
        assert_eq!(scanner.stats().stale, 1);
        assert_eq!(scanner.stats().timeouts, 1);
        assert_eq!(scanner.stats().targets, 3);
    }
    #[test]
    fn single_miss_and_scheduling_gap_do_not_rearm() {
        let tag = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 1, 1, 0x44, 0, 0x20, 4, 1, 2, 3, 4]);
        let idle = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0]);
        let firmware = build_pn532_frame(&[PN532_DEVICE_TFI, 3, 0x32, 1, 6, 7]);
        let reads = [init_replies(), firmware, tag.clone(), idle, tag].concat();
        let mut reader = Pn532Scanner::new(FakeSerial::with_reads(reads), "test".into(), 120)
            .with_buffered_start();
        assert!(reader.poll_scan(0).unwrap().is_some());
        assert!(reader.poll_scan(20).unwrap().is_none());
        assert!(reader.poll_scan(300).unwrap().is_none());
        assert_eq!(reader.stats().timeouts, 0);
    }
    #[test]
    fn delayed_bridge_pipelines_without_per_poll_probe() {
        let firmware = build_pn532_frame(&[PN532_DEVICE_TFI, 3, 0x32, 1, 6, 7]);
        let stale = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0]);
        let mut scanner = Pn532Scanner::new(
            FakeSerial::with_timeout_after_reads(stale),
            "test".into(),
            200,
        );
        assert!(scanner.poll_scan(0).unwrap().is_none());
        assert!(scanner.drain_bridge);
        let tag = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 1, 1, 0x44, 0, 0x20, 4, 1, 2, 3, 4]);
        scanner
            .port
            .reads
            .get_mut()
            .extend([init_replies(), firmware, tag].concat());
        assert!(scanner.poll_scan(250).unwrap().is_some());
        assert_eq!(scanner.stats().polls, 1);
        assert_eq!(scanner.stats().stale, 1);
        let offset = scanner.port.writes.len();
        scanner
            .port
            .reads
            .get_mut()
            .extend(build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0]));
        assert!(scanner.poll_scan(280).unwrap().is_none());
        assert_eq!(
            &scanner.port.writes[offset..],
            build_pn532_frame(&[PN532_HOST_TFI, 0x4A, 1, 0])
        );
        assert!(scanner.poll_scan(310).unwrap().is_none());
        assert!(!scanner.primed && !scanner.initialized);
    }
    #[test]
    fn bounded_configuration_is_sent_once() {
        let idle = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0]);
        let reads = [init_replies(), idle.clone(), idle].concat();
        let mut scanner = Pn532Scanner::new(
            FakeSerial::with_timeout_after_reads(reads),
            "test".into(),
            200,
        );
        for n in 0..5 {
            assert!(scanner.poll_scan(n * 30).unwrap().is_none());
        }
        assert_eq!(scanner.stats().timeouts, 3);
        assert_eq!(scanner.stats().reinitializations, 1);
        assert_eq!(scanner.stats().polls, 5);
        assert!(!scanner.initialized);
    }
    fn init_replies() -> Vec<u8> {
        [
            build_pn532_frame(&[PN532_DEVICE_TFI, 0x15, 0]),
            build_pn532_frame(&[PN532_DEVICE_TFI, 0x33]),
        ]
        .concat()
    }
    #[test]
    fn scanner_initializes_and_reads_iso14443a_uid_over_pn532_hsu() {
        let sam_response = init_replies();
        let scan_response = build_pn532_frame(&[
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x44,
            0x00,
            0x20,
            0x07,
            0x04,
            0xA1,
            0xB2,
            0xC3,
            0xD4,
            0xE5,
            0xF6,
        ]);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        let scan = scanner.poll_scan(250).unwrap().expect("expected scan");

        assert_eq!(scan.reader, "pn532_usb");
        assert_eq!(scan.tag_type, "iso14443a");
        assert_eq!(scan.scan_mono_ms, 250);
        assert_eq!(
            scan.uid,
            Some(vec![0x04, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6])
        );
        assert_eq!(scan.atqa, Some([0x44, 0x00]));
        assert_eq!(scan.sak, Some(0x20));
        assert_eq!(scan.ats, None);
        assert_eq!(
            scan.raw_target_data,
            Some(vec![
                0x01, 0x01, 0x44, 0x00, 0x20, 0x07, 0x04, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6
            ])
        );
        assert_eq!(
            scan.uid_hash,
            sha256_hex_upper(&[0x04, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6])
        );

        let mut expected_writes = PN532_HSU_WAKEUP.to_vec();
        expected_writes.extend(build_pn532_frame(&[PN532_HOST_TFI, 0x14, 0x01]));
        expected_writes.extend(build_pn532_frame(&[PN532_HOST_TFI, 0x32, 5, 255, 1, 0]));
        expected_writes.extend(build_pn532_frame(&[PN532_HOST_TFI, 0x4A, 0x01, 0x00]));
        assert_eq!(scanner.port.writes, expected_writes);
    }

    #[test]
    fn scanner_treats_timeout_during_idle_poll_as_no_scan() {
        let sam_response = init_replies();
        let serial = FakeSerial::with_timeout_after_reads(
            PN532_ACK_FRAME.into_iter().chain(sam_response).collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        assert_eq!(scanner.poll_scan(250).unwrap(), None);
    }

    #[test]
    fn scanner_recovers_after_corrupted_idle_poll_frame_without_reconnect() {
        let sam_response = init_replies();
        let scan_payload = [
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x44,
            0x00,
            0x20,
            0x04,
            0xDE,
            0xAD,
            0xBE,
            0xEF,
        ];
        let mut corrupted_scan_response = build_pn532_frame(&scan_payload);
        let checksum_index = corrupted_scan_response.len() - 2;
        corrupted_scan_response[checksum_index] =
            corrupted_scan_response[checksum_index].wrapping_add(1);
        let scan_response = build_pn532_frame(&scan_payload);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(corrupted_scan_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        assert_eq!(scanner.poll_scan(250).unwrap(), None);
        assert!(scanner.poll_scan(300).unwrap().is_some());
        assert_eq!(scanner.stats().corrupt, 1);
        assert_eq!(scanner.stats().reinitializations, 0);
    }

    #[test]
    fn scanner_recovers_after_stale_poll_response_during_initialization() {
        let stale_poll_response = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0x00]);
        let sam_response = init_replies();
        let scan_response = build_pn532_frame(&[
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x44,
            0x00,
            0x20,
            0x04,
            0xDE,
            0xAD,
            0xBE,
            0xEF,
        ]);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(stale_poll_response)
                .chain(PN532_ACK_FRAME)
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        assert!(scanner.poll_scan(300).unwrap().is_some());
        assert_eq!(scanner.stats().stale, 1);

        let mut expected_writes = Vec::new();
        expected_writes.extend(PN532_HSU_WAKEUP);
        expected_writes.extend(build_pn532_frame(&[PN532_HOST_TFI, 0x14, 0x01]));
        expected_writes.extend(build_pn532_frame(&[PN532_HOST_TFI, 0x32, 5, 255, 1, 0]));
        expected_writes.extend(build_pn532_frame(&[PN532_HOST_TFI, 0x4A, 0x01, 0x00]));
        assert_eq!(scanner.port.writes, expected_writes);
    }

    #[test]
    fn delayed_wake_does_not_repeat_sam() {
        struct Slow(bool, FakeSerial);
        impl Read for Slow {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                if !self.0 {
                    self.0 = true;
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "timed out",
                    ));
                }
                self.1.read(b)
            }
        }
        impl Write for Slow {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1.write(b)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut scanner = Pn532Scanner::new(
            Slow(false, FakeSerial::with_reads(init_replies())),
            "test".into(),
            100,
        );
        scanner.ensure_initialized().unwrap();
        assert_eq!(
            scanner.port.1.writes.len(),
            PN532_HSU_WAKEUP.len() + build_pn532_frame(&[PN532_HOST_TFI, 0x14, 1]).len() + 13
        );
    }
    #[test]
    fn scanner_reconnects_after_repeated_initialization_timeouts() {
        let serial = FakeSerial::with_timeout_after_reads(Vec::new());
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        assert_eq!(scanner.poll_scan(250).unwrap(), None);
        assert_eq!(scanner.poll_scan(300).unwrap(), None);
        let error = scanner
            .poll_scan(350)
            .expect_err("third initialization timeout should reconnect");
        assert!(error.to_string().contains("initialization timed out"));
        assert!(!scanner.initialized);

        let mut expected_single_write = PN532_HSU_WAKEUP.to_vec();
        expected_single_write.extend(build_pn532_frame(&[PN532_HOST_TFI, 0x14, 0x01]));
        let mut expected_writes = Vec::new();
        expected_writes.extend_from_slice(&expected_single_write);
        expected_writes.extend_from_slice(&expected_single_write);
        expected_writes.extend_from_slice(&expected_single_write);
        expected_writes.extend(build_pn532_frame(&[PN532_HOST_TFI, 2]));
        assert_eq!(scanner.port.writes, expected_writes);
    }

    #[test]
    fn scanner_preserves_iso_dep_ats_bytes_when_present() {
        let sam_response = init_replies();
        let scan_response = build_pn532_frame(&[
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x03,
            0x44,
            0x20,
            0x07,
            0x04,
            0x10,
            0x20,
            0x30,
            0x40,
            0x50,
            0x60,
            0x06,
            0x75,
            0x77,
            0x81,
            0x02,
            0x80,
        ]);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        let scan = scanner.poll_scan(250).unwrap().expect("expected scan");

        assert_eq!(
            scan.uid,
            Some(vec![0x04, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60])
        );
        assert_eq!(scan.atqa, Some([0x03, 0x44]));
        assert_eq!(scan.sak, Some(0x20));
        assert_eq!(scan.ats, Some(vec![0x06, 0x75, 0x77, 0x81, 0x02, 0x80]));
    }

    #[test]
    fn scanner_debounces_repeated_uid_within_window() {
        let sam_response = init_replies();
        let scan_response = build_pn532_frame(&[
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x44,
            0x00,
            0x20,
            0x04,
            0xDE,
            0xAD,
            0xBE,
            0xEF,
        ]);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response.clone())
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        assert!(scanner.poll_scan(1_000).unwrap().is_some());
        assert_eq!(scanner.poll_scan(1_100).unwrap(), None);
    }

    #[test]
    fn scanner_does_not_reemit_held_uid_after_debounce_window() {
        let sam_response = init_replies();
        let scan_response = build_pn532_frame(&[
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x44,
            0x00,
            0x20,
            0x04,
            0xDE,
            0xAD,
            0xBE,
            0xEF,
        ]);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response.clone())
                .chain(PN532_ACK_FRAME)
                .chain(scan_response.clone())
                .chain(PN532_ACK_FRAME)
                .chain(scan_response.clone())
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        assert!(scanner.poll_scan(1_000).unwrap().is_some());
        assert_eq!(scanner.poll_scan(2_500).unwrap(), None);
        scanner.rearm_after_scene();
        assert!(scanner.poll_scan(21_000).unwrap().is_some());
        assert_eq!(scanner.poll_scan(21_100).unwrap(), None);
    }

    #[test]
    fn scanner_rearms_uid_after_absence_and_debounce_window() {
        let sam_response = init_replies();
        let scan_response = build_pn532_frame(&[
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x44,
            0x00,
            0x20,
            0x04,
            0xDE,
            0xAD,
            0xBE,
            0xEF,
        ]);
        let no_target_response = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0x00]);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response.clone())
                .chain(PN532_ACK_FRAME)
                .chain(no_target_response.clone())
                .chain(no_target_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        assert!(scanner.poll_scan(1_000).unwrap().is_some());
        assert_eq!(scanner.poll_scan(1_100).unwrap(), None);
        assert_eq!(scanner.poll_scan(1_120).unwrap(), None);
        assert!(scanner.poll_scan(2_500).unwrap().is_some());
    }

    #[test]
    fn scanner_can_reemit_same_uid_after_short_rescan_window_before_present_clear() {
        let sam_response = init_replies();
        let scan_response = build_pn532_frame(&[
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x44,
            0x00,
            0x20,
            0x04,
            0xDE,
            0xAD,
            0xBE,
            0xEF,
        ]);
        let no_target_response = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0x00]);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response.clone())
                .chain(PN532_ACK_FRAME)
                .chain(no_target_response.clone())
                .chain(no_target_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner =
            Pn532Scanner::new_with_timing(serial, "pn532_usb".to_string(), 1_000, 200);

        assert!(scanner.poll_scan(1_000).unwrap().is_some());
        assert_eq!(scanner.poll_scan(1_100).unwrap(), None);
        assert_eq!(scanner.poll_scan(1_120).unwrap(), None);
        assert!(scanner.poll_scan(1_300).unwrap().is_some());
    }

    #[test]
    fn scanner_does_not_rearm_uid_after_a_brief_missing_read() {
        let sam_response = init_replies();
        let scan_response = build_pn532_frame(&[
            PN532_DEVICE_TFI,
            0x4B,
            0x01,
            0x01,
            0x44,
            0x00,
            0x20,
            0x04,
            0xDE,
            0xAD,
            0xBE,
            0xEF,
        ]);
        let no_target_response = build_pn532_frame(&[PN532_DEVICE_TFI, 0x4B, 0x00]);
        let serial = FakeSerial::with_reads(
            PN532_ACK_FRAME
                .into_iter()
                .chain(sam_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response.clone())
                .chain(PN532_ACK_FRAME)
                .chain(no_target_response)
                .chain(PN532_ACK_FRAME)
                .chain(scan_response)
                .collect(),
        );
        let mut scanner = Pn532Scanner::new(serial, "pn532_usb".to_string(), 1_000);

        assert!(scanner.poll_scan(1_000).unwrap().is_some());
        assert_eq!(scanner.poll_scan(2_500).unwrap(), None);
        assert_eq!(scanner.poll_scan(2_600).unwrap(), None);
    }
}
