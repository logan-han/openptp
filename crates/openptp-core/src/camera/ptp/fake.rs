//! A scripted camera on the far side of a fake USB transport, so `PtpCamera` is tested end to
//! end: real PTP containers go through `mtp-rs`'s session and this answers them the way a
//! camera does. It has the quirks from the device notes in `ptp.rs`: one flat listing for
//! parent 0, ParentObject 0xFFFFFFFF for objects in the root (both as on the Ricoh GR IV) and
//! a read-only licence store that holds no photos. GetObjectPropList (MTP) answers one
//! property at a time when the scripted operations list it (`State::with_operation(0x9805)`).
//!
//! By default each read hands over whole containers. With `State::usb_packet` set it behaves
//! like a USB bulk endpoint instead: containers go out in packets of that size, one that fills
//! its last packet is followed by a zero-length packet, and a read ends when the host's buffer
//! is full or a short packet arrives.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use mtp_rs::ptp::PtpError;
use mtp_rs::transport::Transport;

pub(crate) const SD_CARD: u32 = 0x0001_0001;
pub(crate) const INTERNAL: u32 = 0x0008_0001;
pub(crate) const LICENCE: u32 = 0x0003_0001;
pub(crate) const DCIM: u32 = 0x0100_0001;
pub(crate) const MEDIA_100: u32 = 0x0100_0002;
pub(crate) const JPG: u32 = 0x0200_0001;
pub(crate) const DNG: u32 = 0x0200_0002;
pub(crate) const PROTECTED: u32 = 0x0200_0003;
pub(crate) const LICENCE_FILE: u32 = 0x0300_0001;

const ROOT_SENTINEL: u32 = 0xFFFF_FFFF;

const OK: u16 = 0x2001;
const GENERAL_ERROR: u16 = 0x2002;
const OPERATION_NOT_SUPPORTED: u16 = 0x2005;
const INVALID_STORAGE_ID: u16 = 0x2008;
const INVALID_OBJECT_HANDLE: u16 = 0x2009;
const OBJECT_WRITE_PROTECTED: u16 = 0x200D;
const NO_THUMBNAIL_PRESENT: u16 = 0x2010;
const TRANSACTION_CANCELLED: u16 = 0x201F;
const DEVICE_PROP_NOT_SUPPORTED: u16 = 0x200A;
const INVALID_OBJECT_PROP_CODE: u16 = 0xA801;

#[derive(Debug, Clone)]
pub(crate) struct FakeObject {
    pub storage: u32,
    /// As the camera reports it: 0xFFFFFFFF for objects in the root.
    pub parent: u32,
    pub name: String,
    pub folder: bool,
    pub data: Vec<u8>,
    pub thumb: Option<Vec<u8>>,
    pub protected: bool,
    /// ObjectCompressedSize in ObjectInfo when it isn't the data's length (0xFFFFFFFF for an
    /// object of 4 GiB or more).
    pub reported_size: Option<u32>,
}

impl FakeObject {
    /// A file on internal memory in DCIM/100MEDIA.
    pub fn file(name: &str, data: Vec<u8>) -> FakeObject {
        FakeObject {
            storage: INTERNAL,
            parent: MEDIA_100,
            name: name.into(),
            folder: false,
            data,
            thumb: None,
            protected: false,
            reported_size: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FakeStorage {
    pub id: u32,
    pub storage_type: u16,
    pub filesystem: u16,
    pub access: u16,
    pub description: String,
}

#[derive(Debug)]
pub(crate) struct State {
    pub operations: Vec<u16>,
    pub battery: Option<u8>,
    pub storages: Vec<FakeStorage>,
    pub objects: BTreeMap<u32, FakeObject>,
    /// Objects whose GetObjectInfo answers GeneralError.
    pub undescribable: Vec<u32>,
    /// Objects whose downloads the camera calls off (TransactionCancelled).
    pub cancelled_by_camera: Vec<u32>,
    /// Every USB transfer fails as if the cable was pulled.
    pub unplugged: bool,
    /// Operation codes received, in order.
    pub log: Vec<u16>,
    /// Handles GetObjectInfo was asked about, in order.
    pub info_reads: Vec<u32>,
    /// Object properties GetObjectPropList refuses (InvalidObjectPropCode).
    pub prop_list_refused: Vec<u16>,
    /// (handle, property) values GetObjectPropList leaves out of its answers.
    pub prop_list_left_out: Vec<(u32, u16)>,
    /// Transfers cancelled with the Still Image class request.
    pub cancels: u32,
    /// Behave like a USB bulk endpoint with this packet size (see the module docs).
    pub usb_packet: Option<usize>,
    /// Send each data container's 12-byte header as a transfer of its own, as some cameras
    /// do.
    pub split_header: bool,
    /// Every bulk read takes this long, like data on the wire.
    pub read_delay: Option<Duration>,
    /// What the camera has sent and the host hasn't read: whole containers, or packets with
    /// `usb_packet`.
    queue: VecDeque<Vec<u8>>,
    /// Bytes of the front container already read (without `usb_packet`).
    read_offset: usize,
}

pub(crate) fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

impl State {
    /// A camera with a card in: internal memory with DCIM/100MEDIA, the SD card empty, and a
    /// read-only "Software License" store.
    pub fn camera() -> State {
        let mut objects = BTreeMap::new();
        let folder = |parent: u32, name: &str| FakeObject {
            parent,
            folder: true,
            ..FakeObject::file(name, Vec::new())
        };
        objects.insert(DCIM, folder(ROOT_SENTINEL, "DCIM"));
        objects.insert(MEDIA_100, folder(DCIM, "100MEDIA"));
        let file = |name: &str, len: usize, seed: u8| FakeObject {
            thumb: Some(vec![0xFF, 0xD8, 0xFF, 0xDB, seed]),
            ..FakeObject::file(name, pattern(len, seed))
        };
        objects.insert(JPG, file("IMG_0001.JPG", 150_000, 1));
        let mut dng = file("IMG_0001.DNG", 90_000, 2);
        dng.thumb = None;
        objects.insert(DNG, dng);
        let mut protected = file("IMG_0002.JPG", 1_000, 3);
        protected.protected = true;
        objects.insert(PROTECTED, protected);
        objects.insert(
            LICENCE_FILE,
            FakeObject {
                storage: LICENCE,
                parent: ROOT_SENTINEL,
                protected: true,
                ..FakeObject::file("LICENSE.TXT", b"licence".to_vec())
            },
        );
        State {
            operations: vec![
                0x1001, 0x1002, 0x1003, 0x1004, 0x1005, 0x1007, 0x1008, 0x1009, 0x100A, 0x100B,
                0x1014, 0x101B,
            ],
            battery: Some(76),
            storages: vec![
                FakeStorage {
                    id: SD_CARD,
                    storage_type: 4,
                    filesystem: 3,
                    access: 0,
                    description: "SD".into(),
                },
                FakeStorage {
                    id: INTERNAL,
                    storage_type: 3,
                    filesystem: 3,
                    access: 0,
                    description: "Internal Memory".into(),
                },
                FakeStorage {
                    id: LICENCE,
                    storage_type: 1,
                    filesystem: 2,
                    access: 1,
                    description: "Software License".into(),
                },
            ],
            objects,
            undescribable: Vec::new(),
            cancelled_by_camera: Vec::new(),
            unplugged: false,
            log: Vec::new(),
            info_reads: Vec::new(),
            prop_list_refused: Vec::new(),
            prop_list_left_out: Vec::new(),
            cancels: 0,
            usb_packet: None,
            split_header: false,
            read_delay: None,
            queue: VecDeque::new(),
            read_offset: 0,
        }
    }

    pub fn without_operation(mut self, code: u16) -> State {
        self.operations.retain(|op| *op != code);
        self
    }

    pub fn with_operation(mut self, code: u16) -> State {
        if !self.operations.contains(&code) {
            self.operations.push(code);
        }
        self
    }

    /// Send what the camera answers as USB packets of `size` bytes (see the module docs).
    pub fn with_usb_packets(mut self, size: usize) -> State {
        self.usb_packet = Some(size);
        self
    }

    /// Queue one container the camera sends.
    fn send(&mut self, container: Vec<u8>) {
        let Some(size) = self.usb_packet else {
            self.queue.push_back(container);
            return;
        };
        let full = !container.is_empty() && container.len().is_multiple_of(size);
        for packet in container.chunks(size) {
            self.queue.push_back(packet.to_vec());
        }
        // A transfer that ends on a packet boundary is ended by a zero-length packet.
        if full {
            self.queue.push_back(Vec::new());
        }
    }

    /// One bulk read of at most `max` bytes.
    fn read(&mut self, max: usize) -> Option<Vec<u8>> {
        let Some(size) = self.usb_packet else {
            let container = self.queue.front()?;
            let end = self.read_offset.saturating_add(max).min(container.len());
            let out = container[self.read_offset..end].to_vec();
            if end == container.len() {
                self.queue.pop_front();
                self.read_offset = 0;
            } else {
                self.read_offset = end;
            }
            return Some(out);
        };
        // A read takes whole packets until its buffer is full or a short packet ends it; a
        // zero-length packet at the front ends a read that got nothing else.
        self.queue.front()?;
        let max = max.div_ceil(size) * size;
        let mut out = Vec::new();
        while let Some(front) = self.queue.front() {
            if out.len() + front.len() > max {
                break;
            }
            let packet = self.queue.pop_front().unwrap_or_default();
            let short = packet.len() < size;
            out.extend_from_slice(&packet);
            if short || out.len() == max {
                break;
            }
        }
        Some(out)
    }

    fn supports(&self, code: u16) -> bool {
        self.operations.contains(&code)
    }

    /// Answer one command: an optional data phase, a response code and response parameters.
    fn answer(&mut self, code: u16, params: &[u32]) -> (Option<Vec<u8>>, u16, Vec<u32>) {
        let param = |i: usize| params.get(i).copied().unwrap_or(0);
        if !self.supports(code) {
            return (None, OPERATION_NOT_SUPPORTED, Vec::new());
        }
        if matches!(code, 0x1009 | 0x101B | 0x95C1) && self.cancelled_by_camera.contains(&param(0))
        {
            return (None, TRANSACTION_CANCELLED, Vec::new());
        }
        match code {
            // GetDeviceInfo
            0x1001 => (Some(self.device_info()), OK, Vec::new()),
            // OpenSession, CloseSession
            0x1002 | 0x1003 => (None, OK, Vec::new()),
            // GetStorageIDs
            0x1004 => {
                let ids: Vec<u32> = self.storages.iter().map(|s| s.id).collect();
                (Some(u32_array(&ids)), OK, Vec::new())
            }
            // GetStorageInfo
            0x1005 => match self.storages.iter().find(|s| s.id == param(0)) {
                Some(storage) => (Some(storage_info(storage)), OK, Vec::new()),
                None => (None, INVALID_STORAGE_ID, Vec::new()),
            },
            // GetObjectHandles(storage, format, parent)
            0x1007 => {
                let (storage, parent) = (param(0), param(2));
                if !self.storages.iter().any(|s| s.id == storage) {
                    return (None, INVALID_STORAGE_ID, Vec::new());
                }
                if parent != 0 && parent != ROOT_SENTINEL && !self.objects.contains_key(&parent) {
                    return (None, INVALID_OBJECT_HANDLE, Vec::new());
                }
                let handles: Vec<u32> = self
                    .objects
                    .iter()
                    .filter(|(_, o)| o.storage == storage)
                    // Parent 0 is "everything in the store", per the PTP spec.
                    .filter(|(_, o)| parent == 0 || o.parent == parent)
                    .map(|(h, _)| *h)
                    .collect();
                (Some(u32_array(&handles)), OK, Vec::new())
            }
            // GetObjectInfo
            0x1008 => {
                self.info_reads.push(param(0));
                if self.undescribable.contains(&param(0)) {
                    return (None, GENERAL_ERROR, Vec::new());
                }
                match self.objects.get(&param(0)) {
                    Some(object) => (Some(object_info(object)), OK, Vec::new()),
                    None => (None, INVALID_OBJECT_HANDLE, Vec::new()),
                }
            }
            // GetObject
            0x1009 => match self.objects.get(&param(0)) {
                Some(object) => (Some(object.data.clone()), OK, Vec::new()),
                None => (None, INVALID_OBJECT_HANDLE, Vec::new()),
            },
            // GetThumb
            0x100A => match self.objects.get(&param(0)) {
                Some(FakeObject {
                    thumb: Some(thumb), ..
                }) => (Some(thumb.clone()), OK, Vec::new()),
                Some(_) => (None, NO_THUMBNAIL_PRESENT, Vec::new()),
                None => (None, INVALID_OBJECT_HANDLE, Vec::new()),
            },
            // DeleteObject
            0x100B => match self.objects.get(&param(0)) {
                Some(object) if object.protected => (None, OBJECT_WRITE_PROTECTED, Vec::new()),
                Some(_) => {
                    self.objects.remove(&param(0));
                    (None, OK, Vec::new())
                }
                None => (None, INVALID_OBJECT_HANDLE, Vec::new()),
            },
            // GetDevicePropDesc
            0x1014 => match (param(0), self.battery) {
                (0x5001, Some(level)) => (Some(battery_desc(level)), OK, Vec::new()),
                _ => (None, DEVICE_PROP_NOT_SUPPORTED, Vec::new()),
            },
            // GetPartialObject(handle, offset, max)
            0x101B => self.partial(param(0), u64::from(param(1)), param(2)),
            // GetPartialObject64(handle, offset low, offset high, max)
            0x95C1 => self.partial(
                param(0),
                u64::from(param(1)) | u64::from(param(2)) << 32,
                param(3),
            ),
            // GetObjectPropList(handle, format, property, group, depth): one property of one
            // object, or of every object for handle 0xFFFFFFFF.
            0x9805 => {
                let (handle, property) = (param(0), param(2) as u16);
                if self.prop_list_refused.contains(&property) {
                    return (None, INVALID_OBJECT_PROP_CODE, Vec::new());
                }
                let handles: Vec<u32> = if handle == ROOT_SENTINEL {
                    self.objects.keys().copied().collect()
                } else if self.objects.contains_key(&handle) {
                    vec![handle]
                } else {
                    return (None, INVALID_OBJECT_HANDLE, Vec::new());
                };
                let elements: Vec<Vec<u8>> = handles
                    .into_iter()
                    .filter(|h| !self.prop_list_left_out.contains(&(*h, property)))
                    .map(|h| prop_element(h, &self.objects[&h], property))
                    .collect();
                let mut buf = (elements.len() as u32).to_le_bytes().to_vec();
                for element in elements {
                    buf.extend(element);
                }
                (Some(buf), OK, Vec::new())
            }
            _ => (None, OPERATION_NOT_SUPPORTED, Vec::new()),
        }
    }

    fn partial(&self, handle: u32, offset: u64, max: u32) -> (Option<Vec<u8>>, u16, Vec<u32>) {
        match self.objects.get(&handle) {
            Some(object) => {
                let start = usize::try_from(offset)
                    .unwrap_or(usize::MAX)
                    .min(object.data.len());
                let end = start.saturating_add(max as usize).min(object.data.len());
                let slice = object.data[start..end].to_vec();
                let sent = slice.len() as u32;
                (Some(slice), OK, vec![sent])
            }
            None => (None, INVALID_OBJECT_HANDLE, Vec::new()),
        }
    }

    fn device_info(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend(100u16.to_le_bytes());
        buf.extend(6u32.to_le_bytes());
        buf.extend(100u16.to_le_bytes());
        buf.extend(ptp_string("microsoft.com: 1.0;"));
        buf.extend(0u16.to_le_bytes());
        buf.extend(u16_array(&self.operations));
        buf.extend(u16_array(&[0x4002, 0x4003]));
        let props: &[u16] = if self.battery.is_some() {
            &[0x5001]
        } else {
            &[]
        };
        buf.extend(u16_array(props));
        buf.extend(u16_array(&[0x3801, 0x3811]));
        buf.extend(u16_array(&[0x3001, 0x3801, 0x3811, 0x300D]));
        buf.extend(ptp_string("Camera Maker Ltd."));
        buf.extend(ptp_string("Test Camera"));
        buf.extend(ptp_string("1.11"));
        buf.extend(ptp_string("00123456"));
        buf
    }
}

fn ptp_string(text: &str) -> Vec<u8> {
    if text.is_empty() {
        return vec![0];
    }
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = vec![units.len() as u8];
    for unit in units {
        buf.extend(unit.to_le_bytes());
    }
    buf
}

fn u16_array(values: &[u16]) -> Vec<u8> {
    let mut buf = (values.len() as u32).to_le_bytes().to_vec();
    for value in values {
        buf.extend(value.to_le_bytes());
    }
    buf
}

fn u32_array(values: &[u32]) -> Vec<u8> {
    let mut buf = (values.len() as u32).to_le_bytes().to_vec();
    for value in values {
        buf.extend(value.to_le_bytes());
    }
    buf
}

fn storage_info(storage: &FakeStorage) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend(storage.storage_type.to_le_bytes());
    buf.extend(storage.filesystem.to_le_bytes());
    buf.extend(storage.access.to_le_bytes());
    buf.extend(64_000_000_000u64.to_le_bytes());
    buf.extend(48_000_000_000u64.to_le_bytes());
    buf.extend(u32::MAX.to_le_bytes());
    buf.extend(ptp_string(&storage.description));
    buf.extend(ptp_string(""));
    buf
}

/// The object's format code: an association, EXIF/JPEG, or undefined.
fn format_code(object: &FakeObject) -> u16 {
    if object.folder {
        0x3001
    } else if object.name.ends_with(".JPG") {
        0x3801
    } else {
        0x3000
    }
}

/// One GetObjectPropList element: `property` of the object `handle`, typed as MTP says. A
/// property the camera doesn't know is data type Undefined with no value.
fn prop_element(handle: u32, object: &FakeObject, property: u16) -> Vec<u8> {
    const UINT16: u16 = 0x0004;
    const UINT32: u16 = 0x0006;
    const UINT64: u16 = 0x0008;
    const STRING: u16 = 0xFFFF;
    let (data_type, value) = match property {
        0xDC01 => (UINT32, object.storage.to_le_bytes().to_vec()),
        0xDC02 => (UINT16, format_code(object).to_le_bytes().to_vec()),
        0xDC03 => (UINT16, u16::from(object.protected).to_le_bytes().to_vec()),
        0xDC04 => (UINT64, (object.data.len() as u64).to_le_bytes().to_vec()),
        0xDC07 => (STRING, ptp_string(&object.name)),
        0xDC08 => (STRING, ptp_string("20261104T101530")),
        0xDC09 => (STRING, ptp_string("20261104T101531")),
        0xDC0B => (UINT32, object.parent.to_le_bytes().to_vec()),
        _ => (0x0000, Vec::new()),
    };
    let mut buf = handle.to_le_bytes().to_vec();
    buf.extend(property.to_le_bytes());
    buf.extend(data_type.to_le_bytes());
    buf.extend(value);
    buf
}

fn object_info(object: &FakeObject) -> Vec<u8> {
    let format = format_code(object);
    let thumb_len = object.thumb.as_ref().map_or(0, |t| t.len() as u32);
    let size = object
        .reported_size
        .unwrap_or(u32::try_from(object.data.len()).unwrap_or(u32::MAX));
    let mut buf = Vec::new();
    buf.extend(object.storage.to_le_bytes());
    buf.extend(format.to_le_bytes());
    buf.extend(u16::from(object.protected).to_le_bytes());
    buf.extend(size.to_le_bytes());
    buf.extend(if thumb_len > 0 { 0x3801u16 } else { 0 }.to_le_bytes());
    buf.extend(thumb_len.to_le_bytes());
    buf.extend(160u32.to_le_bytes());
    buf.extend(120u32.to_le_bytes());
    let (width, height) = if object.folder {
        (0u32, 0u32)
    } else {
        (7_008, 4_672)
    };
    buf.extend(width.to_le_bytes());
    buf.extend(height.to_le_bytes());
    buf.extend(24u32.to_le_bytes());
    buf.extend(object.parent.to_le_bytes());
    buf.extend(u16::from(object.folder).to_le_bytes());
    buf.extend(0u32.to_le_bytes());
    buf.extend(0u32.to_le_bytes());
    buf.extend(ptp_string(&object.name));
    buf.extend(ptp_string("20261104T101530"));
    buf.extend(ptp_string("20261104T101531"));
    buf.extend(ptp_string(""));
    buf
}

fn battery_desc(level: u8) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend(0x5001u16.to_le_bytes());
    buf.extend(0x0002u16.to_le_bytes());
    buf.extend([0u8, 100, level, 0x01, 0, 100, 1]);
    buf
}

fn container(kind: u16, code: u16, tx_id: u32, payload: &[u8]) -> Vec<u8> {
    let mut buf = ((12 + payload.len()) as u32).to_le_bytes().to_vec();
    buf.extend(kind.to_le_bytes());
    buf.extend(code.to_le_bytes());
    buf.extend(tx_id.to_le_bytes());
    buf.extend(payload);
    buf
}

/// The USB side of the fake camera. Clone the state handle to inspect or change the camera.
pub(crate) struct FakeTransport(pub Arc<Mutex<State>>);

impl FakeTransport {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }
}

#[async_trait]
impl Transport for FakeTransport {
    async fn send_bulk(&self, data: &[u8]) -> Result<(), PtpError> {
        let mut state = self.state();
        if state.unplugged {
            return Err(PtpError::Disconnected);
        }
        let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        if data.len() < 12 || word(4) != 1 {
            return Err(PtpError::invalid_data(
                "the fake camera only takes command containers",
            ));
        }
        let code = word(6);
        let tx_id = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
        let params: Vec<u32> = data[12..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .collect();
        state.log.push(code);
        let (payload, response, response_params) = state.answer(code, &params);
        if let Some(payload) = payload {
            let data = container(2, code, tx_id, &payload);
            if state.split_header && !payload.is_empty() {
                state.send(data[..12].to_vec());
                state.send(data[12..].to_vec());
            } else {
                state.send(data);
            }
        }
        let response_payload: Vec<u8> = response_params
            .iter()
            .flat_map(|p| p.to_le_bytes())
            .collect();
        state.send(container(3, response, tx_id, &response_payload));
        Ok(())
    }

    async fn receive_bulk(&self, max_size: usize) -> Result<Vec<u8>, PtpError> {
        let delay = self.state().read_delay;
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        let mut state = self.state();
        if state.unplugged {
            return Err(PtpError::Disconnected);
        }
        state.read(max_size).ok_or(PtpError::Timeout)
    }

    async fn receive_interrupt(&self) -> Result<Vec<u8>, PtpError> {
        futures::future::pending().await
    }

    async fn cancel_transfer(&self, _transaction_id: u32, _idle: Duration) -> Result<(), PtpError> {
        let mut state = self.state();
        state.cancels += 1;
        state.queue.clear();
        state.read_offset = 0;
        Ok(())
    }
}
