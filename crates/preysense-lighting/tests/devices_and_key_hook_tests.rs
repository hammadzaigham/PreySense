// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Deterministic, hardware-free unit tests for `preysense_lighting::devices`
//! and `preysense_lighting::key_hook`. Zero live hardware writes occur here.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use preysense_config::schema::DeviceLightingConfig;
use preysense_contracts::lighting::{LightingRgb, LightingSinkKind};
use preysense_contracts::traits::LightingTransportSink;
use preysense_lighting::devices::{
    ACER_LIGHTING_SERVICE_NAME, AcerEcHidBacklight, AcerEcLightingDevice, AcerEcTransportSink,
    AcerHidLightingDevice, AcerHidTransportSink, AcerLightingPipeClient, AcerPipeLightingSink,
    DarfonCoverLogoDevice, DarfonCoverLogoSink, DeviceTiming, EcDiscoverySnapshot,
    EcDiscoverySource, EcWmiCimType, EcWmiMethodSignature, EcWmiPayload, EcWmiSchema,
    EcWmiTransport, EnekCoverLogoSink, EnekRgbClient, EnekZoneKeyboardSink, HidCollectionMetadata,
    HidReportTransport, HidTransportOpener, LightingControllerBackends, LightingDeviceError,
    LightingDiscoveryState, OemLightingController, OemUsbLightingDevice, OemUsbPerKeySink,
    PhysicalMemoryByteAccess, PipeSession, PipeTransport, WmiSessionEcTransport, hid_path_hash12,
    stable_id_hex16, validate_device_lighting_config, validate_power_mode_colors,
};
use preysense_lighting::effects::{BuiltInEffect, EffectRegistry};
use preysense_lighting::engine::{KeyPressSource, UnifiedLightingEngine};
use preysense_lighting::key_hook::{
    ALTGR_FAKE_CTRL_SCAN_CODE, KEY_EVENT_RING_CAPACITY, KeyEventRing, KeyHookEvent,
    KeyPressDecoder, PreySenseKeyPressSource, SharedKeyPressFeed, WindowsKeyHook,
};
use preysense_lighting::layouts::{FRAME_CELL_COUNT, KeyMap};
use preysense_lighting::transports::{
    AcerEcLightingCapabilities, AcerEcLightingProtocol, AcerHidLightingBaseInfo,
    AcerLightingPipeProtocol, DarfonCoverLogoProtocol, EnekRgbProtocol, OemUsbKeyboardFamily,
};
use preysense_platform::wmi::{MockWmiSession, WmiObject, WmiValue};

// ── Shared Test Fakes ─────────────────────────────────────────────────────────

#[derive(Debug, Default)]
struct FakeTiming {
    now_ms: AtomicU64,
    sleeps: Mutex<Vec<Duration>>,
}

impl FakeTiming {
    fn advance(&self, ms: u64) {
        self.now_ms.fetch_add(ms, Ordering::Relaxed);
    }

    fn sleep_ms_list(&self) -> Vec<u64> {
        self.sleeps
            .lock()
            .unwrap()
            .iter()
            .map(|d| d.as_millis() as u64)
            .collect()
    }
}

impl DeviceTiming for FakeTiming {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::Relaxed)
    }

    fn sleep(&self, duration: Duration) {
        self.sleeps.lock().unwrap().push(duration);
        self.now_ms
            .fetch_add(duration.as_millis() as u64, Ordering::Relaxed);
    }
}

#[derive(Debug, Default)]
struct FakeHidLog {
    set_features: Vec<(String, Vec<u8>)>,
    get_features: Vec<(String, u8)>,
    outputs: Vec<(String, Vec<u8>)>,
    opens: Vec<(String, bool)>,
    closes: usize,
    feature_replies: HashMap<(String, u8), Vec<u8>>,
    fail_next_set: bool,
    fail_next_get: bool,
    fail_next_output: bool,
    short_output: Option<usize>,
    stall_next_output: Option<Arc<FakeTiming>>,
    last_get_query_id: HashMap<String, u8>,
}

#[derive(Debug)]
struct FakeHidTransport {
    path: String,
    closed: bool,
    log: Arc<Mutex<FakeHidLog>>,
}

impl HidReportTransport for FakeHidTransport {
    fn path(&self) -> &str {
        &self.path
    }

    fn get_feature(&mut self, report: &mut [u8]) -> Result<(), LightingDeviceError> {
        if self.closed {
            return Err(LightingDeviceError::Closed("fake"));
        }
        let mut log = self.log.lock().unwrap();
        if log.fail_next_get {
            log.fail_next_get = false;
            return Err(LightingDeviceError::Io("injected get error".into()));
        }
        let requested_id = if report[0] != 0 {
            report[0]
        } else {
            log.last_get_query_id.get(&self.path).copied().unwrap_or(0)
        };
        log.get_features.push((self.path.clone(), requested_id));
        if let Some(reply) = log.feature_replies.get(&(self.path.clone(), requested_id)) {
            let n = reply.len().min(report.len());
            report[..n].copy_from_slice(&reply[..n]);
            Ok(())
        } else {
            Err(LightingDeviceError::NotFound(format!(
                "no reply for report 0x{requested_id:02X}"
            )))
        }
    }

    fn set_feature(&mut self, report: &[u8]) -> Result<(), LightingDeviceError> {
        if self.closed {
            return Err(LightingDeviceError::Closed("fake"));
        }
        let mut log = self.log.lock().unwrap();
        if log.fail_next_set {
            log.fail_next_set = false;
            return Err(LightingDeviceError::Io("injected set error".into()));
        }
        if report.len() >= 2 && report[0] == 0 {
            log.last_get_query_id.insert(self.path.clone(), report[1]);
        }
        log.set_features.push((self.path.clone(), report.to_vec()));
        Ok(())
    }

    fn write_output(&mut self, report: &[u8]) -> Result<usize, LightingDeviceError> {
        if self.closed {
            return Err(LightingDeviceError::Closed("fake"));
        }
        let mut log = self.log.lock().unwrap();
        if log.fail_next_output {
            log.fail_next_output = false;
            return Err(LightingDeviceError::Io("injected output error".into()));
        }
        log.outputs.push((self.path.clone(), report.to_vec()));
        if let Some(clock) = log.stall_next_output.take() {
            clock.advance(
                preysense_contracts::transport_health::TransportHealthThresholds::default()
                    .stall_after_ms,
            );
        }
        Ok(log.short_output.take().unwrap_or(report.len()))
    }

    fn is_closed(&self) -> bool {
        self.closed
    }

    fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            self.log.lock().unwrap().closes += 1;
        }
    }
}

#[derive(Debug, Default)]
struct FakeHidOpener {
    paths: Mutex<Vec<String>>,
    meta: Mutex<HashMap<String, HidCollectionMetadata>>,
    log: Arc<Mutex<FakeHidLog>>,
    mutex_result: Mutex<Option<Result<bool, LightingDeviceError>>>,
    mutex_lookups: AtomicUsize,
}

impl HidTransportOpener for FakeHidOpener {
    fn enumerate_paths(&self) -> Result<Vec<String>, LightingDeviceError> {
        Ok(self.paths.lock().unwrap().clone())
    }

    fn inspect_collection(
        &self,
        path: &str,
    ) -> Result<Option<HidCollectionMetadata>, LightingDeviceError> {
        Ok(self.meta.lock().unwrap().get(path).cloned())
    }

    fn open_collection(
        &self,
        path: &str,
        writable: bool,
    ) -> Result<Box<dyn HidReportTransport>, LightingDeviceError> {
        self.log
            .lock()
            .unwrap()
            .opens
            .push((path.to_string(), writable));
        Ok(Box::new(FakeHidTransport {
            path: path.to_string(),
            closed: false,
            log: Arc::clone(&self.log),
        }))
    }

    fn acquire_vendor_mutex(
        &self,
        _name: &str,
        _timeout: Duration,
    ) -> Result<Option<Box<dyn std::any::Any>>, LightingDeviceError> {
        self.mutex_lookups.fetch_add(1, Ordering::Relaxed);
        match self.mutex_result.lock().unwrap().clone() {
            Some(Ok(true)) => Ok(Some(Box::new(()))),
            Some(Ok(false)) | None => Ok(None),
            Some(Err(e)) => Err(e),
        }
    }
}

#[derive(Debug)]
struct FakePipeSession {
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    responses: Arc<Mutex<VecDeque<Vec<Vec<u8>>>>>,
    active_chunks: VecDeque<(Vec<u8>, bool)>,
}

impl PipeSession for FakePipeSession {
    fn write_all(&mut self, data: &[u8]) -> Result<(), LightingDeviceError> {
        self.requests.lock().unwrap().push(data.to_vec());
        if let Some(chunks) = self.responses.lock().unwrap().pop_front() {
            let total = chunks.len();
            for (i, c) in chunks.into_iter().enumerate() {
                self.active_chunks.push_back((c, i + 1 == total));
            }
        }
        Ok(())
    }

    fn read_chunk(&mut self, buf: &mut [u8]) -> Result<(usize, bool), LightingDeviceError> {
        let Some((chunk, done)) = self.active_chunks.pop_front() else {
            return Ok((0, true));
        };
        if chunk.len() > buf.len() {
            let mut rest = chunk;
            let tail = rest.split_off(buf.len());
            buf.copy_from_slice(&rest);
            self.active_chunks.push_front((tail, done));
            return Ok((buf.len(), false));
        }
        buf[..chunk.len()].copy_from_slice(&chunk);
        Ok((chunk.len(), done))
    }
}

#[derive(Debug)]
struct FakePipeTransport {
    running: AtomicBool,
    block_next: Mutex<
        Option<(
            std::sync::mpsc::SyncSender<()>,
            std::sync::mpsc::Receiver<()>,
        )>,
    >,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    responses: Arc<Mutex<VecDeque<Vec<Vec<u8>>>>>,
}

impl FakePipeTransport {
    fn new(running: bool) -> Self {
        Self {
            running: AtomicBool::new(running),
            block_next: Mutex::new(None),
            requests: Arc::new(Mutex::new(Vec::new())),
            responses: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    fn push_response(&self, args: &[&[u8]]) {
        let mut msg = Vec::new();
        msg.push(args.len() as u8);
        for a in args {
            msg.extend_from_slice(&(a.len() as u32).to_le_bytes());
            msg.extend_from_slice(a);
        }
        self.responses.lock().unwrap().push_back(vec![msg]);
    }

    fn push_chunked_response(&self, args: &[&[u8]], chunk_size: usize) {
        let mut msg = Vec::new();
        msg.push(args.len() as u8);
        for a in args {
            msg.extend_from_slice(&(a.len() as u32).to_le_bytes());
            msg.extend_from_slice(a);
        }
        let chunks: Vec<Vec<u8>> = msg.chunks(chunk_size).map(|c| c.to_vec()).collect();
        self.responses.lock().unwrap().push_back(chunks);
    }
}

impl PipeTransport for FakePipeTransport {
    fn connect(
        &self,
        pipe_name: &str,
        _timeout: Duration,
    ) -> Result<Box<dyn PipeSession>, LightingDeviceError> {
        assert_eq!(pipe_name, AcerLightingPipeProtocol::PIPE_NAME);
        let block = self.block_next.lock().unwrap().take();
        if let Some((entered, release)) = block {
            entered.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        Ok(Box::new(FakePipeSession {
            requests: Arc::clone(&self.requests),
            responses: Arc::clone(&self.responses),
            active_chunks: VecDeque::new(),
        }))
    }

    fn is_service_running(&self, service_name: &str) -> bool {
        service_name == ACER_LIGHTING_SERVICE_NAME && self.running.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Default)]
struct FakePhysMem {
    bytes: Mutex<HashMap<u64, u8>>,
    writes: Mutex<Vec<(u64, u8)>>,
    fail_reads: AtomicBool,
}

impl PhysicalMemoryByteAccess for FakePhysMem {
    fn read_physical_byte(&self, physical_address: u64) -> Option<u8> {
        if self.fail_reads.load(Ordering::Relaxed) {
            return None;
        }
        self.bytes.lock().unwrap().get(&physical_address).copied()
    }

    fn write_physical_byte(&self, physical_address: u64, value: u8) -> bool {
        self.writes.lock().unwrap().push((physical_address, value));
        self.bytes.lock().unwrap().insert(physical_address, value);
        true
    }
}

#[derive(Debug, Default)]
struct FakeEcTransport {
    calls: Mutex<Vec<(String, EcWmiPayload)>>,
    reject_method: Mutex<Option<String>>,
    backlight_reply: Mutex<Option<Vec<u8>>>,
    logo_behavior: Mutex<Option<u64>>,
    logo_color: Mutex<Option<u64>>,
    sys_info_calls: AtomicUsize,
    drop_psee_on_write: Option<Arc<FakePhysMem>>,
    drop_psee_once: AtomicBool,
}

impl EcWmiTransport for FakeEcTransport {
    fn invoke(&self, method: &str, input: EcWmiPayload) -> Result<u64, LightingDeviceError> {
        self.calls.lock().unwrap().push((method.to_string(), input));
        if self
            .reject_method
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|m| m == method)
        {
            return Ok(0x01);
        }
        if method == "SetGamingKBBacklight"
            && self.drop_psee_once.swap(false, Ordering::Relaxed)
            && let Some(mem) = &self.drop_psee_on_write
        {
            mem.bytes
                .lock()
                .unwrap()
                .insert(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS, 0x00);
        }
        Ok(0)
    }

    fn get_backlight(&self, _slot: Option<u32>) -> Result<Option<Vec<u8>>, LightingDeviceError> {
        Ok(self.backlight_reply.lock().unwrap().clone())
    }

    fn invoke_sys_info(&self, _query: u32) -> Result<(), LightingDeviceError> {
        self.sys_info_calls.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn read_logo(&self, method: &str) -> Result<Option<u64>, LightingDeviceError> {
        Ok(match method {
            "GetGamingLEDBehavior" => *self.logo_behavior.lock().unwrap(),
            "GetGamingLEDColor" => *self.logo_color.lock().unwrap(),
            _ => None,
        })
    }
}

#[derive(Debug)]
struct FakeEcDiscoverySource {
    snapshot: Option<EcDiscoverySnapshot>,
}

impl EcDiscoverySource for FakeEcDiscoverySource {
    fn probe(&self) -> Result<Option<EcDiscoverySnapshot>, LightingDeviceError> {
        Ok(self.snapshot.clone())
    }
}

fn make_device_info_blocks(
    name: &str,
    dev_type: i32,
    modes: &[(&str, i32, u32, i32, i32)],
) -> Vec<Vec<u8>> {
    let mut name_buf = vec![0u8; 50];
    name_buf[..name.len()].copy_from_slice(name.as_bytes());
    let mut mode_blob = Vec::with_capacity(modes.len() * 108);
    for &(mname, val, flags, bmin, bmax) in modes {
        let mut rec = vec![0u8; 108];
        rec[..mname.len()].copy_from_slice(mname.as_bytes());
        rec[52..56].copy_from_slice(&(mname.len() as i32).to_le_bytes());
        rec[56..60].copy_from_slice(&val.to_le_bytes());
        rec[60..64].copy_from_slice(&flags.to_le_bytes());
        rec[64..68].copy_from_slice(&1i32.to_le_bytes()); // speedMin
        rec[68..72].copy_from_slice(&9i32.to_le_bytes()); // speedMax
        rec[72..76].copy_from_slice(&bmin.to_le_bytes());
        rec[76..80].copy_from_slice(&bmax.to_le_bytes());
        mode_blob.extend_from_slice(&rec);
    }
    let mut blocks = vec![
        (name.len() as i32).to_le_bytes().to_vec(),
        name_buf,
        dev_type.to_le_bytes().to_vec(),
        (modes.len() as i32).to_le_bytes().to_vec(),
        0i32.to_le_bytes().to_vec(),
        100i32.to_le_bytes().to_vec(),
    ];
    if !modes.is_empty() {
        blocks.push(mode_blob);
    }
    blocks
}

fn acer_hid_widths() -> BTreeMap<u8, HashMap<u16, usize>> {
    let mut map = BTreeMap::new();
    let mut a2 = HashMap::new();
    a2.insert(0x21, 1);
    map.insert(0xA2, a2);
    let mut a3 = HashMap::new();
    a3.insert(0x34, 1);
    a3.insert(0x32, 1);
    a3.insert(0x35, 1);
    a3.insert(0x31, 4);
    map.insert(0xA3, a3);
    let mut a4 = HashMap::new();
    a4.insert(0x21, 1);
    for u in [0x41u16, 0x43, 0x42, 0x44, 0x45, 0x46, 0x47] {
        a4.insert(u, 1);
    }
    a4.insert(0x48, 2);
    map.insert(0xA4, a4);
    map
}

fn standard_ec_signatures() -> BTreeMap<String, EcWmiMethodSignature> {
    let mut sigs = BTreeMap::new();
    sigs.insert(
        "SetGamingKBBacklight".into(),
        EcWmiMethodSignature {
            input_type: Some(EcWmiCimType::UInt8),
            input_is_array: true,
            output_type: Some(EcWmiCimType::UInt32),
            output_is_array: false,
            has_return_status: false,
        },
    );
    sigs.insert(
        "SetGamingRgbKb".into(),
        EcWmiMethodSignature {
            input_type: Some(EcWmiCimType::UInt64),
            input_is_array: false,
            output_type: Some(EcWmiCimType::UInt32),
            output_is_array: false,
            has_return_status: false,
        },
    );
    sigs.insert(
        "SetGamingLED".into(),
        EcWmiMethodSignature {
            input_type: Some(EcWmiCimType::UInt8),
            input_is_array: true,
            output_type: Some(EcWmiCimType::UInt32),
            output_is_array: false,
            has_return_status: false,
        },
    );
    sigs.insert(
        "GetGamingLED".into(),
        EcWmiMethodSignature {
            input_type: Some(EcWmiCimType::UInt32),
            input_is_array: false,
            output_type: Some(EcWmiCimType::UInt8),
            output_is_array: true,
            has_return_status: true,
        },
    );
    sigs
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[test]
fn sha256_stable_id_and_config_validation() {
    assert_eq!(stable_id_hex16("test").len(), 16);
    assert_eq!(hid_path_hash12("PATH"), hid_path_hash12("path"));
    assert_eq!(hid_path_hash12("path").len(), 12);
    // Known FIPS 180-4 SHA-256 prefixes across empty, single-block, and multi-block padding boundaries.
    assert_eq!(stable_id_hex16(""), "E3B0C44298FC1C14");
    assert_eq!(stable_id_hex16("abc"), "BA7816BF8F01CFEA");
    assert_eq!(
        stable_id_hex16("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248D6A61D20638B8"
    );
    assert_eq!(stable_id_hex16(&"a".repeat(55)), "9F4390F8D30C2DD9");
    assert_eq!(stable_id_hex16(&"a".repeat(56)), "B35439A4AC6F0948");
    assert_eq!(stable_id_hex16(&"a".repeat(64)), "FFE054FE7AE0CB6D");
    assert_eq!(stable_id_hex16(&"a".repeat(120)), "2F3D335432C70B58");

    let mut cfg = DeviceLightingConfig::default();
    assert!(validate_device_lighting_config(&cfg).is_ok());
    cfg.brightness = 101;
    assert!(validate_device_lighting_config(&cfg).is_err());
    cfg.brightness = 50;
    cfg.color_hex = "00AEC7".into();
    assert!(validate_device_lighting_config(&cfg).is_err());
    cfg.color_hex = "#00AEC7".into();
    cfg.direction = Some(6);
    assert!(validate_device_lighting_config(&cfg).is_err());

    let mut pm = BTreeMap::new();
    pm.insert("01".into(), "#00AEC7".into());
    assert!(validate_power_mode_colors(&pm).is_ok());
    pm.insert("".into(), "#00AEC7".into());
    assert!(validate_power_mode_colors(&pm).is_err());
}

#[test]
fn pipe_client_handles_chunked_framing_errors_and_sink_identity_guard() {
    let pipe = Arc::new(FakePipeTransport::new(true));
    let client = Arc::new(AcerLightingPipeClient::new(pipe.clone(), None).unwrap());
    assert!(client.is_service_running());

    // Multi-chunk device count response.
    pipe.push_chunked_response(&[&2i32.to_le_bytes()], 2);
    assert_eq!(client.get_device_count().unwrap(), 2);

    // Negative count error.
    pipe.push_response(&[&(-1i32).to_le_bytes()]);
    assert!(client.get_device_count().is_err());

    // Device info with Direct + Static modes.
    let info_blocks = make_device_info_blocks(
        "Predator Bar",
        7,
        &[("Direct", 10, 0x40, 0, 50), ("Static", 2, 0x40, 0, 50)],
    );
    let refs: Vec<&[u8]> = info_blocks.iter().map(Vec::as_slice).collect();
    pipe.push_chunked_response(&refs, 7);
    let info = client.get_device_info(0).unwrap();
    assert_eq!(info.name, "Predator Bar");
    assert_eq!(info.modes.len(), 2);

    // Zero-mode device uses 6 blocks.
    let empty_blocks = make_device_info_blocks("Empty", 1, &[]);
    let empty_refs: Vec<&[u8]> = empty_blocks.iter().map(Vec::as_slice).collect();
    assert_eq!(
        AcerLightingPipeClient::decode_device_info(0, &empty_blocks)
            .unwrap()
            .modes
            .len(),
        0
    );
    pipe.push_response(&empty_refs);
    assert!(client.get_device_info(0).unwrap().modes.is_empty());

    // Set LEDs masks high byte off.
    pipe.push_response(&[&0i32.to_le_bytes()]);
    client.set_device_leds(0, &[0xFF_33_22_11]).unwrap();
    let req = pipe.requests.lock().unwrap().last().unwrap().clone();
    assert_eq!(u16::from_le_bytes([req[0], req[1]]), 3);
    assert!(req.ends_with(&0x00_33_22_11u32.to_le_bytes()));

    // Non-zero write response rejected.
    pipe.push_response(&[&1i32.to_le_bytes()]);
    assert!(matches!(
        client.set_device_mode(0, 2, 0x112233, 0, 100, 0),
        Err(LightingDeviceError::Rejected(_))
    ));

    // Sink rejects writes if live device identity changed after hotplug.
    let mut sink = AcerPipeLightingSink::new(Arc::clone(&client), &info, 2);
    let changed = make_device_info_blocks("Other Device", 7, &[("Direct", 10, 0x40, 0, 50)]);
    let changed_refs: Vec<&[u8]> = changed.iter().map(Vec::as_slice).collect();
    pipe.push_response(&changed_refs);
    let leds_bytes = [0u8; 8];
    pipe.push_response(&[&2i32.to_le_bytes(), &leds_bytes]);
    assert!(!sink.apply_static(&[LightingRgb::PREDATOR_TEAL], 100));
}

#[test]
fn acer_ec_device_psee_recovery_replay_and_lightbar_commits() {
    let mem = Arc::new(FakePhysMem::default());
    mem.bytes
        .lock()
        .unwrap()
        .insert(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS, 0x00);

    let ec_tx = Arc::new(FakeEcTransport {
        drop_psee_on_write: Some(Arc::clone(&mem)),
        ..Default::default()
    });
    let timing = Arc::new(FakeTiming::default());
    let caps = AcerEcLightingCapabilities {
        major: 2,
        minor: 91,
        keyboard: true,
        lightbars: true,
        keyboard_zone_count: 4,
    };

    // PT314-51s keyboard with PSEE ownership and rollback on drop.
    let kb = Arc::new(
        AcerEcLightingDevice::new(
            caps,
            0,
            4,
            EcWmiSchema::default(),
            ec_tx.clone(),
            Some(mem.clone()),
            true,
            false,
            Some(timing.clone()),
        )
        .unwrap(),
    );
    kb.reset_platform_enablement_verification();
    assert!(!kb.verify_psee_readback().verified);

    // Black frame during recovery must NOT trigger visible-frame replay yet.
    kb.apply_frame_colors(&[0, 0, 0, 0], 100).unwrap();
    assert!(timing.sleep_ms_list().is_empty()); // v3.4.8.5: no unconditional 30 ms EC write sleep
    timing.sleeps.lock().unwrap().clear();
    let calls_after_black = ec_tx.calls.lock().unwrap().len();
    assert!(calls_after_black > 0);

    // Simulate firmware dropping PSEE during the first visible frame; device must re-enable and replay once.
    ec_tx.drop_psee_once.store(true, Ordering::Relaxed);
    let red = 0x00_00_00_FF;
    kb.apply_frame_colors(&[red, 0, 0, 0], 100).unwrap();
    assert!(timing.sleep_ms_list().is_empty()); // replay completes without unconditional sleeps
    let total_calls = ec_tx.calls.lock().unwrap().len();
    assert!(
        total_calls - calls_after_black >= 12,
        "expected initial + replayed 4-zone writes, got {}",
        total_calls - calls_after_black
    );
    assert!(kb.verify_psee_readback().verified);

    // Disposal restores bit 4 back to 0 because initial_psee_was_set was false.
    kb.dispose();
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(0x00)
    );

    // Lightbar multi-round commit performs 3 rounds with two 65 ms gaps (v3.4.8.5 PH16-71 workaround);
    // continuous frame updates perform 1 round with zero sleep.
    let bar_tx = Arc::new(FakeEcTransport::default());
    let bar_timing = Arc::new(FakeTiming::default());
    let bar = Arc::new(
        AcerEcLightingDevice::new(
            caps,
            1,
            2,
            EcWmiSchema::default(),
            bar_tx.clone(),
            None,
            false,
            false,
            Some(bar_timing.clone()),
        )
        .unwrap(),
    );
    bar.apply_colors(&[0x00_11_22_33, 0x00_44_55_66], 80)
        .unwrap();
    assert_eq!(bar_timing.sleep_ms_list(), vec![65, 65]);
    assert_eq!(bar_tx.calls.lock().unwrap().len(), 12); // 3 * (mask + bri + 2 colors)

    let mut sink = AcerEcTransportSink::new(Arc::clone(&bar), None);
    bar_timing.sleeps.lock().unwrap().clear();
    let frame = [LightingRgb::PREDATOR_TEAL; FRAME_CELL_COUNT];
    assert!(sink.apply_frame(&frame, 70));
    assert!(bar_timing.sleep_ms_list().is_empty());

    // Rejection from EC surfaces as Rejected error.
    *bar_tx.reject_method.lock().unwrap() = Some("SetGamingLED".into());
    assert!(matches!(
        bar.apply_colors(&[1, 2], 50),
        Err(LightingDeviceError::Rejected(_))
    ));

    // WmiSessionEcTransport adapter works cleanly with MockWmiSession.
    let mut mock_wmi = MockWmiSession::new("root\\wmi");
    let mut ok_out = WmiObject::default();
    ok_out
        .properties
        .insert("gmOutput".into(), WmiValue::U64(0));
    mock_wmi.method_responses.insert(
        (
            r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0""#.into(),
            "SetGamingLED".into(),
        ),
        ok_out,
    );
    let wmi_tx = WmiSessionEcTransport::new(
        r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0""#,
        mock_wmi,
    );
    assert_eq!(
        wmi_tx
            .invoke(
                "SetGamingLED",
                EcWmiPayload::Bytes(vec![8, 0, 0, 0, 0, 1, 0, 0])
            )
            .unwrap(),
        0
    );
}

#[test]
fn acer_hid_batches_matching_zones_and_bakes_hotkey_static_brightness() {
    let opener = Arc::new(FakeHidOpener::default());
    let timing = Arc::new(FakeTiming::default());
    let path = r"\\?\hid#kyd100#col01".to_string();
    opener.paths.lock().unwrap().push(path.clone());
    opener.meta.lock().unwrap().insert(
        path.clone(),
        HidCollectionMetadata {
            path: path.clone(),
            usage_page: 0xFF5A,
            feature_report_len: 11,
            has_report_a1: true,
            has_report_a4: true,
            feature_value_widths: acer_hid_widths(),
            ..Default::default()
        },
    );
    opener.log.lock().unwrap().feature_replies.insert(
        (path.clone(), 0xA1),
        vec![0xA1, 1, 0x21, 0, 0, 0, 0, 0, 0, 0, 0],
    );
    opener.log.lock().unwrap().feature_replies.insert(
        (path.clone(), 0xA3),
        vec![0xA3, 0x21, 1, 10, 4, 0xFF, 0, 0, 0, 0, 0],
    );

    let (devs, _diag) = AcerHidLightingDevice::discover_with_opener(
        opener.as_ref(),
        std::slice::from_ref(&path),
        Some(timing.clone()),
    );
    assert_eq!(devs.len(), 1);
    assert_eq!(timing.sleep_ms_list(), vec![20]);
    let dev = Arc::new(devs.into_iter().next().unwrap());
    assert_eq!(dev.led_count, 4);

    // Clear discovery traffic; apply identical color across all 4 zones -> 1 report with mask 0x0F.
    opener.log.lock().unwrap().set_features.clear();
    dev.apply_colors(&[0x00_33_22_11; 4], 80).unwrap();
    let sets = opener.log.lock().unwrap().set_features.clone();
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].1[9], 0x0F);

    // Two pairs -> 2 reports with masks 0x05 and 0x0A.
    opener.log.lock().unwrap().set_features.clear();
    dev.apply_colors(&[1, 2, 1, 2], 100).unwrap();
    let sets = opener.log.lock().unwrap().set_features.clone();
    assert_eq!(sets.len(), 2);
    assert_eq!(sets[0].1[9], 0x05);
    assert_eq!(sets[1].1[9], 0x0A);

    // Mode Key (0x65) bakes 50% brightness into RGB and sends brightness=100.
    let hotkey = AcerHidLightingDevice::new(
        &path,
        opener.open_collection(&path, false).unwrap(),
        11,
        acer_hid_widths().remove(&0xA4).unwrap(),
        AcerHidLightingBaseInfo {
            target: 0x65,
            version: 1,
            maximum_speed: 10,
            led_count: 1,
            effect_mask: 0x0A,
        },
    )
    .unwrap();
    opener.log.lock().unwrap().set_features.clear();
    hotkey.apply_mode(2, 0, 50, 0, 200, 100, 0).unwrap();
    let sent = opener.log.lock().unwrap().set_features[0].1.clone();
    assert_eq!(sent[3], 100);
    assert_eq!(&sent[6..9], &[100, 50, 0]);

    let mut sink = AcerHidTransportSink::new(dev, None);
    assert!(sink.apply_built_in_hardware_effect(
        BuiltInEffect::Wave,
        LightingRgb::PREDATOR_TEAL,
        50,
        80,
        1
    ));
}

#[test]
fn darfon_cover_logo_caches_header_recovers_on_error_and_resets_on_resume() {
    let opener = Arc::new(FakeHidOpener::default());
    let timing = Arc::new(FakeTiming::default());
    let path = r"\\?\hid#vid_0d62&pid_ba51&col02".to_string();
    opener.paths.lock().unwrap().push(path.clone());
    opener.meta.lock().unwrap().insert(
        path.clone(),
        HidCollectionMetadata {
            path: path.clone(),
            vendor_id: DarfonCoverLogoProtocol::VENDOR_ID,
            product_id: DarfonCoverLogoProtocol::PRODUCT_ID,
            usage_page: DarfonCoverLogoProtocol::USAGE_PAGE,
            feature_report_len: DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH,
            ..Default::default()
        },
    );

    let paths = std::slice::from_ref(&path);
    assert!(DarfonCoverLogoDevice::discover_with_opener(opener.as_ref(), paths).is_empty());
    opener
        .meta
        .lock()
        .unwrap()
        .get_mut(&path)
        .unwrap()
        .output_report_len = 65;
    let logos = DarfonCoverLogoDevice::discover_with_timing(opener.as_ref(), paths, timing.clone());
    assert_eq!(logos.len(), 1);
    let logo = Arc::new(logos.into_iter().next().unwrap());
    assert!(opener.log.lock().unwrap().outputs.is_empty());
    assert!(opener.log.lock().unwrap().set_features.is_empty());
    assert!(timing.sleep_ms_list().is_empty());

    // First write initializes the collection, then sends header + 3 segments.
    logo.apply_uniform_color(10, 20, 30, 80, false).unwrap();
    let mut init = vec![0; 65];
    init[..3].copy_from_slice(&[0, 0x41, 1]);
    assert_eq!(opener.log.lock().unwrap().outputs, [(path.clone(), init)]);
    assert_eq!(timing.sleep_ms_list(), [2]);
    assert_eq!(opener.log.lock().unwrap().set_features.len(), 4);

    // Same brightness with force_header=false skips brightness header (3 reports, zero per-frame sleep).
    timing.sleeps.lock().unwrap().clear();
    opener.log.lock().unwrap().set_features.clear();
    logo.apply_uniform_color(40, 50, 60, 80, false).unwrap();
    assert!(timing.sleep_ms_list().is_empty());
    assert_eq!(opener.log.lock().unwrap().outputs.len(), 1);
    assert_eq!(opener.log.lock().unwrap().set_features.len(), 3);

    // Resume reset forces header resend on next write.
    logo.reset_session_state();
    timing.sleeps.lock().unwrap().clear();
    assert_eq!(opener.log.lock().unwrap().outputs.len(), 1);
    opener.log.lock().unwrap().set_features.clear();
    opener.log.lock().unwrap().short_output = Some(64);
    assert!(logo.apply_uniform_color(40, 50, 60, 80, false).is_err());
    assert!(opener.log.lock().unwrap().set_features.is_empty());
    assert!(timing.sleep_ms_list().is_empty());
    logo.apply_uniform_color(40, 50, 60, 80, false).unwrap();
    assert_eq!(timing.sleep_ms_list(), [2]);
    assert_eq!(opener.log.lock().unwrap().outputs.len(), 3);
    assert_eq!(opener.log.lock().unwrap().set_features.len(), 4);

    // Error clears cached header so next call resends it.
    timing.sleeps.lock().unwrap().clear();
    opener.log.lock().unwrap().fail_next_set = true;
    assert!(logo.apply_uniform_color(1, 2, 3, 80, false).is_err());
    assert!(timing.sleep_ms_list().is_empty());
    opener.log.lock().unwrap().set_features.clear();
    logo.apply_uniform_color(1, 2, 3, 80, false).unwrap();
    assert_eq!(opener.log.lock().unwrap().set_features.len(), 4);

    // If a HID keyboard collection exists for 0D62:BA51, Darfon logo discovery skips it.
    let kb_path = r"\\?\hid#vid_0d62&pid_ba51&col01\kbd".to_string();
    opener.meta.lock().unwrap().insert(
        kb_path.clone(),
        HidCollectionMetadata {
            path: kb_path.clone(),
            vendor_id: 0x0D62,
            product_id: 0xBA51,
            usage_page: 0x0001,
            usage: 0x0006,
            ..Default::default()
        },
    );
    assert!(
        DarfonCoverLogoDevice::discover_with_opener(opener.as_ref(), &[path, kb_path]).is_empty()
    );

    logo.reset_session_state();
    timing.sleeps.lock().unwrap().clear();
    let mut sink = DarfonCoverLogoSink::new(logo);
    assert!(sink.apply_hardware_effect(
        DarfonCoverLogoProtocol::MODE_NEON as i32,
        LightingRgb::BLACK,
        50,
        100,
        0,
        false
    ));
    assert_eq!(timing.sleep_ms_list(), [2, 50]);
    assert_eq!(opener.log.lock().unwrap().outputs.len(), 4);
}

#[test]
fn oem_usb_device_handles_init_batch_mutex_backoff_and_resume() {
    let opener = Arc::new(FakeHidOpener::default());
    let timing = Arc::new(FakeTiming::default());
    let path = r"\\?\hid#vid_04f2&pid_0117&col02".to_string();
    opener.paths.lock().unwrap().push(path.clone());
    opener.meta.lock().unwrap().insert(
        path.clone(),
        HidCollectionMetadata {
            path: path.clone(),
            vendor_id: 0x04F2,
            product_id: 0x0117,
            usage_page: 0xFF02,
            usage: 0x0001,
            output_report_len: 65,
            feature_report_len: 9,
            ..Default::default()
        },
    );
    // Brightness readback checksummed response: brightness native 25 -> 50%.
    let mut bri_reply = vec![0x00, 0x88, 0, 0, 0, 25, 0, 0, 0];
    let sum: u32 = bri_reply[1..=7].iter().map(|&b| b as u32).sum();
    bri_reply[8] = 0xFFu8.wrapping_sub((sum & 0xFF) as u8);
    opener
        .log
        .lock()
        .unwrap()
        .feature_replies
        .insert((path.clone(), 0x88), bri_reply);

    let devs = OemUsbLightingDevice::discover_with_opener(
        Arc::clone(&opener) as Arc<dyn HidTransportOpener>,
        &[path],
        Some(timing.clone()),
    );
    assert_eq!(devs.len(), 1);
    let dev = Arc::new(devs.into_iter().next().unwrap());
    assert_eq!(dev.try_read_brightness(), Some(50));
    assert_eq!(timing.sleep_ms_list(), [20]);
    timing.sleeps.lock().unwrap().clear();

    // Missing vendor mutex applies 2000 ms retry backoff.
    assert_eq!(opener.mutex_lookups.load(Ordering::Relaxed), 1);
    dev.apply_colors(&[LightingRgb::PREDATOR_TEAL], 100)
        .unwrap();
    assert_eq!(timing.sleep_ms_list(), [2]); // one-time 2 ms USB init only (v3.4.8.5)
    assert_eq!(opener.mutex_lookups.load(Ordering::Relaxed), 1);
    // First apply sent 1 init output + 8 body output chunks = 9 outputs, plus begin + commit features = 2 features.
    assert_eq!(opener.log.lock().unwrap().outputs.len(), 9);
    assert_eq!(opener.log.lock().unwrap().set_features.len(), 3); // 0x88 query + begin + commit
    timing.sleeps.lock().unwrap().clear();
    dev.apply_packed_rgb_colors(&[0x123456], 80).unwrap();
    assert!(timing.sleep_ms_list().is_empty()); // zero per-frame inter-report sleep

    // Resume reset re-sends initialization output report on next frame.
    opener.log.lock().unwrap().outputs.clear();
    dev.reset_session_state();
    let mut sink = OemUsbPerKeySink::new(Arc::clone(&dev));
    let frame = [LightingRgb::new(10, 20, 30); FRAME_CELL_COUNT];
    assert!(sink.apply_frame(&frame, 80));
    assert_eq!(opener.log.lock().unwrap().outputs.len(), 9);

    // Short output write surfaces as I/O error.
    timing.sleeps.lock().unwrap().clear();
    opener.log.lock().unwrap().short_output = Some(10);
    assert!(dev.apply_colors(&[LightingRgb::BLACK], 0).is_err());
    assert!(timing.sleep_ms_list().is_empty());

    // A denied mutex must not silently disable coordination on later frames.
    timing.advance(2500);
    *opener.mutex_result.lock().unwrap() =
        Some(Err(LightingDeviceError::Io("access denied".into())));
    opener.log.lock().unwrap().outputs.clear();
    assert!(dev.apply_colors(&[LightingRgb::BLACK], 0).is_err());
    *opener.mutex_result.lock().unwrap() = Some(Ok(true));
    assert!(dev.apply_colors(&[LightingRgb::BLACK], 0).is_err());
    assert_eq!(dev.try_read_brightness(), None);
    assert_eq!(opener.mutex_lookups.load(Ordering::Relaxed), 3);
    assert!(opener.log.lock().unwrap().outputs.is_empty());
    timing.advance(2000);
    dev.apply_colors(&[LightingRgb::BLACK], 0).unwrap();
    assert_eq!(opener.log.lock().unwrap().outputs.len(), 9);

    // Advance past mutex cooldown -> mutex queried again; Busy error aborts apply.
    timing.advance(2500);
    *opener.mutex_result.lock().unwrap() = Some(Err(LightingDeviceError::Busy("busy".into())));
    assert!(matches!(
        dev.apply_colors(&[LightingRgb::BLACK], 0),
        Err(LightingDeviceError::Busy(_))
    ));

    timing.advance(2000);
    *opener.mutex_result.lock().unwrap() = Some(Ok(true));
    dev.apply_colors(&[LightingRgb::BLACK], 0).unwrap();
    timing.sleeps.lock().unwrap().clear();
    opener.log.lock().unwrap().fail_next_get = true;
    assert_eq!(dev.try_read_brightness(), None);
    assert_eq!(timing.sleep_ms_list(), [20]);
    assert_eq!(opener.log.lock().unwrap().closes, 1);
    assert_eq!(opener.log.lock().unwrap().opens.len(), 1);
    opener.log.lock().unwrap().outputs.clear();
    assert_eq!(dev.try_read_brightness(), Some(50));
    assert_eq!(opener.log.lock().unwrap().opens.len(), 2);
    assert!(opener.log.lock().unwrap().outputs.is_empty());
    dev.apply_colors(&[LightingRgb::BLACK], 0).unwrap();
    assert_eq!(opener.log.lock().unwrap().outputs.len(), 9);
    assert_eq!(opener.log.lock().unwrap().opens.len(), 2);
}

#[test]
fn stalled_0117_chunk_stops_before_delay_next_chunk_or_commit() {
    let opener = FakeHidOpener::default();
    let timing = Arc::new(FakeTiming::default());
    let dev = OemUsbLightingDevice::new(
        "0117",
        opener.open_collection("0117", true).unwrap(),
        OemUsbKeyboardFamily::Acer,
        0x0117,
        None,
        Some(timing.clone()),
    )
    .unwrap();
    dev.apply_colors(&[], 0).unwrap();
    {
        let mut log = opener.log.lock().unwrap();
        log.outputs.clear();
        log.set_features.clear();
        log.stall_next_output = Some(timing.clone());
    }
    timing.sleeps.lock().unwrap().clear();
    assert!(matches!(
        dev.apply_colors(&[], 0),
        Err(LightingDeviceError::Busy(_))
    ));
    let log = opener.log.lock().unwrap();
    assert_eq!(log.outputs.len(), 1);
    assert_eq!(log.set_features.len(), 1);
    assert_eq!(log.set_features[0].1[1], 0x12);
    assert!(timing.sleep_ms_list().is_empty());
}

#[test]
fn other_acer_layouts_use_completion_driven_streaming_and_brightness_recovery() {
    for pid in [0x0119, 0x011A] {
        let opener = FakeHidOpener::default();
        let timing = Arc::new(FakeTiming::default());
        let dev = OemUsbLightingDevice::new(
            "other",
            opener.open_collection("other", true).unwrap(),
            OemUsbKeyboardFamily::Acer,
            pid,
            None,
            Some(timing.clone()),
        )
        .unwrap();
        dev.apply_colors(&[], 0).unwrap();
        assert_eq!(dev.try_read_brightness(), None);
        assert_eq!(timing.sleep_ms_list(), [2, 20]); // 2 ms one-time init + 20 ms 0x88 readback
        assert_eq!(opener.log.lock().unwrap().closes, 1);
    }
}

#[test]
fn enek_client_and_ec_hid_backlight_backoff_and_reconnect() {
    let opener = Arc::new(FakeHidOpener::default());
    let timing = Arc::new(FakeTiming::default());
    let enek_path = r"\\?\hid#enek5130#col01".to_string();
    opener.paths.lock().unwrap().push(enek_path.clone());
    opener.meta.lock().unwrap().insert(
        enek_path.clone(),
        HidCollectionMetadata {
            path: enek_path.clone(),
            usage_page: EnekRgbProtocol::EXPECTED_USAGE_PAGE,
            feature_report_len: EnekRgbProtocol::REPORT_LENGTH,
            has_report_a1: true,
            has_report_a4: true,
            ..Default::default()
        },
    );
    opener.log.lock().unwrap().feature_replies.insert(
        (enek_path.clone(), EnekRgbProtocol::ATTRIBUTE_REPORT_ID),
        vec![0xA1, 2, 0x21, 0x83, 0, 0, 0, 0, 0, 0, 0],
    );

    let enek = Arc::new(EnekRgbClient::new(opener.clone(), Some(timing.clone())));
    assert!(enek.is_keyboard_available());
    assert!(enek.is_logo_available());

    // Uniform 4 zones collapse to 1 feature report with mask 0x0F.
    opener.log.lock().unwrap().set_features.clear();
    assert!(enek.set_zone_colors(&[LightingRgb::PREDATOR_TEAL; 4], 90));
    assert_eq!(opener.log.lock().unwrap().set_features.len(), 1);
    assert_eq!(opener.log.lock().unwrap().set_features[0].1[9], 0x0F);

    // Failed write closes handles; next write reopens cleanly.
    opener.log.lock().unwrap().fail_next_set = true;
    assert!(!enek.set_zone_colors(&[LightingRgb::new(1, 2, 3); 4], 100));
    assert!(opener.log.lock().unwrap().closes >= 1);
    assert!(enek.set_logo_lighting(1, LightingRgb::PREDATOR_TEAL, 80, 3));

    let mut kb_sink = EnekZoneKeyboardSink::new(Arc::clone(&enek), None);
    let mut logo_sink = EnekCoverLogoSink::new(Arc::clone(&enek));
    let frame = [LightingRgb::new(20, 40, 60); FRAME_CELL_COUNT];
    assert!(kb_sink.apply_frame(&frame, 100));
    assert!(logo_sink.apply_frame(&frame, 100));

    // AcerEcHidBacklight skips Windows-exclusive \kbd path and succeeds on FF05 collection.
    let bl_bad = r"\\?\hid#1025174b&col01\kbd".to_string();
    let bl_good = r"\\?\hid#1025174b&col03".to_string();
    opener.paths.lock().unwrap().push(bl_bad);
    opener.paths.lock().unwrap().push(bl_good.clone());
    opener.meta.lock().unwrap().insert(
        bl_good.clone(),
        HidCollectionMetadata {
            path: bl_good.clone(),
            usage_page: AcerEcHidBacklight::COMMAND_USAGE_PAGE,
            feature_report_len: 65,
            ..Default::default()
        },
    );
    let mut get_reply = vec![0u8; 65];
    get_reply[0] = 0xA0;
    get_reply[1..3].copy_from_slice(&0xE000u16.to_le_bytes());
    get_reply[3..5].copy_from_slice(&0x000Au16.to_le_bytes());
    get_reply[6] = 0x02; // keyboard backlight device
    get_reply[7..9].copy_from_slice(&1u16.to_le_bytes());
    get_reply[9..11].copy_from_slice(&75u16.to_le_bytes());
    get_reply[11..13].copy_from_slice(&30u16.to_le_bytes());
    opener
        .log
        .lock()
        .unwrap()
        .feature_replies
        .insert((bl_good, 0xA0), get_reply);

    let bl = AcerEcHidBacklight::new(opener.clone(), Some(timing.clone()));
    assert!(bl.try_set(75, 30));
    let status = bl.try_get().unwrap();
    assert!(status.enabled);
    assert_eq!(status.brightness, 75);
    assert_eq!(status.timeout_seconds, 30);

    // Failed get enters 5-second backoff.
    opener.log.lock().unwrap().fail_next_get = true;
    assert!(bl.try_get().is_none());
    assert!(!bl.is_available());
    timing.advance(5001);
    assert!(bl.is_available());
}

#[test]
fn static_red_at_default_brightness_reaches_all_four_ec_keyboard_zones() {
    let ec = Arc::new(FakeEcTransport::default());
    let source = FakeEcDiscoverySource {
        snapshot: Some(EcDiscoverySnapshot {
            smbios_tables: vec![172, 15, 0, 0, 2, 91, 8, 4, 0, 10, 2, 0, 23, 1, 0, 0, 0],
            product_name: Some("Predator PHN16-71".into()),
            board_product: None,
            signatures: standard_ec_signatures(),
            lightbar_capability_reply: None,
            logo_behavior_present: false,
            logo_color_present: false,
            transport: ec.clone(),
            physical_memory: None,
        }),
    };
    let controller = OemLightingController::new(LightingControllerBackends {
        ec_source: Some(Arc::new(source)),
        ..Default::default()
    });
    let devices = controller.discover(false).unwrap();
    let keyboard = devices.iter().find(|d| d.kind == "Keyboard").unwrap();
    assert_eq!(keyboard.leds.len(), 4);
    let profile = DeviceLightingConfig {
        mode: -1,
        individual_colors: true,
        led_colors: (0..4).map(|i| (i, "#FF0000".to_owned())).collect(),
        ..Default::default()
    };
    ec.calls.lock().unwrap().clear();
    assert!(controller.apply(&keyboard.id, &profile).unwrap());
    let calls = ec.calls.lock().unwrap();
    assert_eq!(calls.len(), 6);
    assert!(matches!(&calls[0].1, EcWmiPayload::Bytes(mask) if mask[5] == 0x0f));
    assert!(matches!(&calls[1].1, EcWmiPayload::Bytes(mode) if mode[2] == 100));
    for (i, (method, payload)) in calls[2..].iter().enumerate() {
        assert_eq!(method, "SetGamingRgbKb");
        assert_eq!(*payload, EcWmiPayload::U64(0xff00 | (1 << i)));
    }
}

#[test]
fn oem_lighting_controller_discovers_deduplicates_applies_and_reasserts() {
    let opener = Arc::new(FakeHidOpener::default());
    let timing = Arc::new(FakeTiming::default());
    let hid_path = r"\\?\hid#kyd100#col01".to_string();
    opener.paths.lock().unwrap().push(hid_path.clone());
    opener.meta.lock().unwrap().insert(
        hid_path.clone(),
        HidCollectionMetadata {
            path: hid_path.clone(),
            usage_page: 0xFF5A,
            feature_report_len: 11,
            has_report_a1: true,
            has_report_a4: true,
            feature_value_widths: acer_hid_widths(),
            ..Default::default()
        },
    );
    opener.log.lock().unwrap().feature_replies.insert(
        (hid_path.clone(), 0xA1),
        vec![0xA1, 1, 0x21, 0, 0, 0, 0, 0, 0, 0, 0],
    );
    opener.log.lock().unwrap().feature_replies.insert(
        (hid_path, 0xA3),
        vec![0xA3, 0x21, 1, 10, 4, 0xFF, 0, 0, 0, 0, 0],
    );

    let ec_tx = Arc::new(FakeEcTransport::default());
    let smbios = vec![172u8, 15, 0, 0, 2, 91, 8, 4, 0, 10, 2, 0, 23, 1, 0, 0, 0];
    let ec_source = Arc::new(FakeEcDiscoverySource {
        snapshot: Some(EcDiscoverySnapshot {
            smbios_tables: smbios,
            product_name: Some("Predator PH16-71".into()),
            board_product: None,
            signatures: standard_ec_signatures(),
            lightbar_capability_reply: Some((0, vec![0, 0, 0, 0, 0, 0x05, 0xFF])),
            logo_behavior_present: false,
            logo_color_present: false,
            transport: ec_tx.clone(),
            physical_memory: None,
        }),
    });

    let pipe = Arc::new(FakePipeTransport::new(false));
    let controller = OemLightingController::new(LightingControllerBackends {
        hid_opener: Some(opener.clone()),
        ec_source: Some(ec_source),
        pipe_transport: Some(pipe),
        timing: Some(timing),
    });

    assert_eq!(
        controller.discovery_state(),
        LightingDiscoveryState::Unknown
    );
    assert_eq!(
        controller.describe_active_keyboard_transport(),
        "undiscovered"
    );

    let devices = controller.discover(false).unwrap();
    assert_eq!(
        controller.discovery_state(),
        LightingDiscoveryState::Supported
    );
    // HID keyboard wins over EC keyboard (EC kept only for fallback).
    assert_eq!(devices.iter().filter(|d| d.kind == "Keyboard").count(), 1);
    assert!(controller.has_cached_keyboard());
    assert!(
        controller
            .describe_active_keyboard_transport()
            .starts_with("Acer HID")
    );
    let kb_id = devices
        .iter()
        .find(|d| d.kind == "Keyboard")
        .unwrap()
        .id
        .clone();

    // Apply off and valid hardware effect.
    let mut cfg = DeviceLightingConfig {
        enabled: false,
        ..Default::default()
    };
    assert!(controller.apply(&kb_id, &cfg).unwrap());
    cfg.enabled = true;
    cfg.mode = 4; // Breathing
    cfg.brightness = 75;
    cfg.speed = 50;
    assert!(controller.apply(&kb_id, &cfg).unwrap());

    // Unsupported random colors rejected.
    cfg.random_colors = true;
    assert!(matches!(
        controller.apply(&kb_id, &cfg),
        Err(LightingDeviceError::Unsupported(_))
    ));

    // Create sinks without duplicate handles: 1 HID keyboard + 1 EC lightbar.
    let sinks = controller.create_lighting_sinks(None, None).unwrap();
    assert_eq!(sinks.len(), 2);
    assert!(
        sinks
            .iter()
            .any(|s| s.kind() == LightingSinkKind::ZoneKeyboard)
    );
    assert!(sinks.iter().any(|s| s.kind() == LightingSinkKind::LightBar));

    // Reassert clears volatile state without panicking or writing hardware.
    let before_calls = ec_tx.calls.lock().unwrap().len();
    controller.reassert_platform_enablement();
    assert_eq!(ec_tx.calls.lock().unwrap().len(), before_calls);

    // Fallback writes still route to the EC keyboard even though HID won UI selection.
    assert!(
        controller
            .apply_keyboard_fallback(&[LightingRgb::PREDATOR_TEAL; 4], 90)
            .unwrap()
    );
    assert!(ec_tx.calls.lock().unwrap().len() > before_calls);
}

#[test]
fn key_event_ring_decoder_and_lazy_reactive_source() {
    let ring = KeyEventRing::new();
    assert!(ring.is_empty());
    for i in 0..KEY_EVENT_RING_CAPACITY {
        assert!(ring.try_push(KeyHookEvent {
            scan_code: (i as u16) + 1,
            vk_code: i as u32,
            extended: false,
            is_up: false,
        }));
    }
    assert_eq!(ring.len(), KEY_EVENT_RING_CAPACITY);
    assert!(!ring.try_push(KeyHookEvent {
        scan_code: 0x1E,
        vk_code: 0x41,
        extended: false,
        is_up: false,
    }));
    assert_eq!(ring.dropped_count(), 1);
    let first = ring.try_pop().unwrap();
    assert_eq!(first.scan_code, 1);
    ring.clear();
    assert!(ring.is_empty());
    assert_eq!(ring.dropped_count(), 0);

    // Decoder filters AltGr fake Ctrl and suppresses auto-repeat until key-up.
    let mut decoder = KeyPressDecoder::new();
    let w_cell = KeyMap::find("W").unwrap().cell;
    assert_eq!(
        decoder.process(KeyHookEvent {
            scan_code: ALTGR_FAKE_CTRL_SCAN_CODE as u16,
            vk_code: 0x11,
            extended: false,
            is_up: false,
        }),
        None
    );
    assert_eq!(
        decoder.process(KeyHookEvent {
            scan_code: 0x11,
            vk_code: b'W' as u32,
            extended: false,
            is_up: false,
        }),
        Some(w_cell)
    );
    // Repeat while held is ignored.
    assert_eq!(
        decoder.process(KeyHookEvent {
            scan_code: 0x11,
            vk_code: b'W' as u32,
            extended: false,
            is_up: false,
        }),
        None
    );
    // Key up clears held bit so next down fires again.
    assert_eq!(
        decoder.process(KeyHookEvent {
            scan_code: 0x11,
            vk_code: b'W' as u32,
            extended: false,
            is_up: true,
        }),
        None
    );
    assert_eq!(
        decoder.process(KeyHookEvent {
            scan_code: 0x11,
            vk_code: b'W' as u32,
            extended: false,
            is_up: false,
        }),
        Some(w_cell)
    );

    // External feed avoids installing fallback hook.
    let feed = Arc::new(SharedKeyPressFeed::new());
    feed.set_active(true);
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let fc = Arc::clone(&fallback_calls);
    let mut source =
        PreySenseKeyPressSource::open_with_fallback(Some(Arc::clone(&feed)), move || {
            fc.fetch_add(1, Ordering::Relaxed);
            Err(LightingDeviceError::Unsupported("unused".into()))
                .map_err(|_| preysense_lighting::key_hook::KeyHookError::UnsupportedPlatform)
        })
        .unwrap();
    assert!(source.uses_external_feed());
    assert_eq!(fallback_calls.load(Ordering::Relaxed), 0);
    assert!(feed.push_physical_key(0x11, false, b'W' as u32, false));
    assert!(!feed.push_physical_key(ALTGR_FAKE_CTRL_SCAN_CODE, false, 0x11, false));
    let mut pressed = Vec::new();
    source.drain_presses(&mut pressed);
    assert_eq!(pressed, vec![w_cell]);

    // Dormant startup: engine on Static never invokes the key-hook factory.
    let mut engine = UnifiedLightingEngine::new();
    let hook_creates = Arc::new(AtomicUsize::new(0));
    let hc = Arc::clone(&hook_creates);
    let feed_for_engine = Arc::clone(&feed);
    engine.set_key_source_factory(move || {
        hc.fetch_add(1, Ordering::Relaxed);
        PreySenseKeyPressSource::open(Some(Arc::clone(&feed_for_engine)))
            .map(|s| Box::new(s) as Box<dyn preysense_lighting::engine::KeyPressSource>)
            .map_err(|e| e.to_string())
    });
    engine.start();
    assert!(!engine.has_active_key_source());
    assert_eq!(hook_creates.load(Ordering::Relaxed), 0);

    // Activating a typing-reactive effect starts the source lazily; switching back releases it.
    engine.set_effect(EffectRegistry::create("reactive").unwrap());
    assert!(engine.has_active_key_source());
    assert_eq!(hook_creates.load(Ordering::Relaxed), 1);
    engine.set_effect(EffectRegistry::create("static").unwrap());
    assert!(!engine.has_active_key_source());

    // Reference check: WindowsKeyHook::lazy_factory itself does not start any thread until invoked.
    let _lazy = WindowsKeyHook::lazy_factory();
}

#[test]
fn pipe_client_rejects_truncation_eof_and_trailing_data() {
    let mut blocks = make_device_info_blocks("fake", 5, &[("Direct", 1, 0, 0, 100)]);
    for count in [-1i32, i32::MIN, i32::MAX] {
        blocks[3] = count.to_le_bytes().to_vec();
        assert!(matches!(
            AcerLightingPipeClient::decode_device_info(0, &blocks),
            Err(LightingDeviceError::Protocol(_))
        ));
    }
    let pipe = Arc::new(FakePipeTransport::new(true));
    let client = AcerLightingPipeClient::new(pipe.clone(), None).unwrap();

    // Empty response stream triggers EOF error.
    assert!(matches!(
        client.get_device_count(),
        Err(LightingDeviceError::Io(_))
    ));

    // Malformed device info (wrong name buffer length) triggers Protocol error.
    pipe.push_response(&[
        &4i32.to_le_bytes(),
        b"abc",
        &1i32.to_le_bytes(),
        &0i32.to_le_bytes(),
        &0i32.to_le_bytes(),
        &0i32.to_le_bytes(),
    ]);
    assert!(matches!(
        client.get_device_info(0),
        Err(LightingDeviceError::Protocol(_))
    ));

    // Invalid timeout rejected.
    assert!(matches!(
        AcerLightingPipeClient::new(pipe, Some(Duration::ZERO)),
        Err(LightingDeviceError::InvalidArgument(_))
    ));
}

#[test]
fn enek_client_respects_backoff_and_arrival_bypass_and_disposal() {
    let opener = Arc::new(FakeHidOpener::default());
    let timing = Arc::new(FakeTiming::default());
    let enek = EnekRgbClient::new(opener.clone(), Some(timing.clone()));

    // No ENEK device present -> first check probes once, second within 1000 ms backs off.
    assert!(!enek.is_keyboard_available());
    assert!(!enek.is_keyboard_available());
    let enek_path = r"\\?\hid#enek5130#col01".to_string();
    opener.paths.lock().unwrap().push(enek_path.clone());
    opener.meta.lock().unwrap().insert(
        enek_path.clone(),
        HidCollectionMetadata {
            path: enek_path.clone(),
            usage_page: EnekRgbProtocol::EXPECTED_USAGE_PAGE,
            feature_report_len: EnekRgbProtocol::REPORT_LENGTH,
            has_report_a1: true,
            has_report_a4: true,
            ..Default::default()
        },
    );
    opener.log.lock().unwrap().feature_replies.insert(
        (enek_path.clone(), EnekRgbProtocol::ATTRIBUTE_REPORT_ID),
        vec![0xA1, 1, 0x21, 0, 0, 0, 0, 0, 0, 0, 0],
    );
    // Still inside 1 s backoff window -> stays unavailable until HID arrival or clock advance.
    assert!(!enek.is_keyboard_available());
    enek.notify_hid_arrived();
    assert!(enek.is_keyboard_available());
    // Logo target 0x83 was NOT advertised in A1 -> logo writes rejected.
    assert!(!enek.set_logo_lighting(1, LightingRgb::PREDATOR_TEAL, 80, 1));

    // Disposal closes handle and prevents subsequent opens.
    enek.dispose();
    assert!(!enek.is_keyboard_available());
    assert!(!enek.turn_off_backlight());
}

#[test]
fn acer_ec_logo_verifies_readback_and_restores_psee_on_failure() {
    let mem = Arc::new(FakePhysMem::default());
    mem.bytes
        .lock()
        .unwrap()
        .insert(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS, 0x00);
    let ec_tx = Arc::new(FakeEcTransport::default());
    // Mismatched readback triggers retry failure and rolls back PSEE ownership.
    *ec_tx.logo_behavior.lock().unwrap() = Some(1);
    *ec_tx.logo_color.lock().unwrap() = Some(0xDEAD_BEEF);

    let caps = AcerEcLightingCapabilities {
        major: 2,
        minor: 91,
        keyboard: false,
        lightbars: false,
        keyboard_zone_count: 0,
    };
    let timing = Arc::new(FakeTiming::default());
    let logo = AcerEcLightingDevice::new(
        caps,
        AcerEcLightingDevice::COVER_LOGO_SIDE_SELECTOR,
        1,
        EcWmiSchema::default(),
        ec_tx.clone(),
        Some(mem.clone()),
        true,
        true,
        Some(timing.clone()),
    )
    .unwrap();
    assert!(logo.apply_mode(1, 0, 100, 0, 10, 20, 30).is_err());
    assert!(timing.sleep_ms_list().is_empty());
    timing.sleeps.lock().unwrap().clear();
    // PSEE must have been restored to 0x00 since we owned it before failure.
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(0x00)
    );
    // Unsupported EC logo mode rejected.
    assert!(matches!(
        logo.apply_mode(2, 0, 100, 0, 10, 20, 30),
        Err(LightingDeviceError::InvalidArgument(_))
    ));

    // Matching readback succeeds and keeps PSEE set until disposal.
    let expected = AcerEcLightingProtocol::create_logo_led_color_payload(0, 0, 0, 80, 5, 1) >> 8;
    *ec_tx.logo_behavior.lock().unwrap() = Some(4); // Neon zeroes RGB
    *ec_tx.logo_color.lock().unwrap() = Some(expected);
    logo.apply_mode(4, 5, 80, 0, 255, 255, 255).unwrap();
    assert!(timing.sleep_ms_list().is_empty());
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK)
    );
    logo.dispose();
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(0x00)
    );
}

#[cfg(windows)]
#[test]
fn windows_hid_cap_struct_layouts_match_72_byte_abi() {
    use preysense_platform::windows::Win32::Devices::HumanInterfaceDevice::{
        HIDP_BUTTON_CAPS, HIDP_VALUE_CAPS,
    };
    assert_eq!(std::mem::size_of::<HIDP_VALUE_CAPS>(), 72);
    assert_eq!(std::mem::size_of::<HIDP_BUTTON_CAPS>(), 72);
    assert_eq!(std::mem::offset_of!(HIDP_VALUE_CAPS, UsagePage), 0);
    assert_eq!(std::mem::offset_of!(HIDP_VALUE_CAPS, ReportID), 2);
    assert_eq!(std::mem::offset_of!(HIDP_BUTTON_CAPS, UsagePage), 0);
    assert_eq!(std::mem::offset_of!(HIDP_BUTTON_CAPS, ReportID), 2);
}

#[test]
fn acer_ec_keyboard_rolls_back_psee_on_partial_write_failure() {
    let mem = Arc::new(FakePhysMem::default());
    mem.bytes
        .lock()
        .unwrap()
        .insert(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS, 0x00);
    let ec_tx = Arc::new(FakeEcTransport::default());
    // Reject SetGamingRgbKb after SetGamingLED and SetGamingKBBacklight already succeeded.
    *ec_tx.reject_method.lock().unwrap() = Some("SetGamingRgbKb".into());

    let caps = AcerEcLightingCapabilities {
        major: 2,
        minor: 91,
        keyboard: true,
        lightbars: false,
        keyboard_zone_count: 4,
    };
    let timing = Arc::new(FakeTiming::default());
    let kb = AcerEcLightingDevice::new(
        caps,
        0,
        4,
        EcWmiSchema::default(),
        ec_tx.clone(),
        Some(mem.clone()),
        true,
        false,
        Some(timing.clone()),
    )
    .unwrap();
    kb.reset_platform_enablement_verification();

    // First failed apply_colors did not previously own PSEE -> bit 4 must roll back to 0x00.
    assert!(matches!(
        kb.apply_colors(&[0xFF, 0, 0, 0], 100),
        Err(LightingDeviceError::Rejected(_))
    ));
    assert!(timing.sleep_ms_list().is_empty()); // no unconditional EC write delay
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(0x00)
    );
    assert!(!kb.verify_psee_readback().verified);

    // First failed apply_mode also rolls back PSEE when not previously owned.
    *ec_tx.reject_method.lock().unwrap() = Some("SetGamingKBBacklight".into());
    assert!(matches!(
        kb.apply_mode(1, 5, 100, 0, 10, 20, 30),
        Err(LightingDeviceError::Rejected(_))
    ));
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(0x00)
    );

    // Once a write succeeds and establishes ownership, a later transient failure keeps bit 4 until dispose.
    *ec_tx.reject_method.lock().unwrap() = None;
    kb.apply_colors(&[0xFF, 0, 0, 0], 100).unwrap();
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK)
    );
    *ec_tx.reject_method.lock().unwrap() = Some("SetGamingRgbKb".into());
    assert!(kb.apply_colors(&[0x00FF00, 0, 0, 0], 100).is_err());
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK)
    );
    kb.dispose();
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(0x00)
    );
}

#[test]
fn pipe_client_guards_oversized_chunk_and_controller_off_identity_mismatch() {
    #[derive(Debug)]
    struct OversizedChunkSession;
    impl PipeSession for OversizedChunkSession {
        fn write_all(&mut self, _data: &[u8]) -> Result<(), LightingDeviceError> {
            Ok(())
        }
        fn read_chunk(&mut self, buf: &mut [u8]) -> Result<(usize, bool), LightingDeviceError> {
            Ok((buf.len() + 1, true))
        }
    }
    #[derive(Debug)]
    struct OversizedChunkTransport;
    impl PipeTransport for OversizedChunkTransport {
        fn connect(
            &self,
            _pipe_name: &str,
            _timeout: Duration,
        ) -> Result<Box<dyn PipeSession>, LightingDeviceError> {
            Ok(Box::new(OversizedChunkSession))
        }
        fn is_service_running(&self, _service_name: &str) -> bool {
            true
        }
    }

    let bad_client = AcerLightingPipeClient::new(Arc::new(OversizedChunkTransport), None).unwrap();
    assert!(matches!(
        bad_client.get_device_count(),
        Err(LightingDeviceError::Io(_))
    ));

    // Controller pipe apply_off rejects same-name device with mismatched device_type or LED count.
    let pipe = Arc::new(FakePipeTransport::new(true));
    pipe.push_response(&[&1i32.to_le_bytes()]);
    let initial = make_device_info_blocks("Predator Bar", 7, &[("Static", 2, 0x40, 0, 50)]);
    let initial_refs: Vec<&[u8]> = initial.iter().map(Vec::as_slice).collect();
    pipe.push_response(&initial_refs);
    pipe.push_response(&[&2i32.to_le_bytes(), &[0u8; 8]]);

    let controller = OemLightingController::new(LightingControllerBackends {
        pipe_transport: Some(pipe.clone()),
        ..Default::default()
    });
    let devs = controller.discover(false).unwrap();
    assert_eq!(devs.len(), 1);
    let dev_id = devs[0].id.clone();

    // Hotplug swap: same name, different device_type (5 instead of 7).
    let wrong_type = make_device_info_blocks("Predator Bar", 5, &[("Static", 2, 0x40, 0, 50)]);
    let wrong_type_refs: Vec<&[u8]> = wrong_type.iter().map(Vec::as_slice).collect();
    pipe.push_response(&wrong_type_refs);
    pipe.push_response(&[&2i32.to_le_bytes(), &[0u8; 8]]);
    let off_cfg = DeviceLightingConfig {
        enabled: false,
        ..Default::default()
    };
    assert!(matches!(
        controller.apply(&dev_id, &off_cfg),
        Err(LightingDeviceError::Io(_))
    ));

    // Valid Static-only device off call sends SetDeviceMode(0) and does NOT send SetDeviceLeds.
    pipe.requests.lock().unwrap().clear();
    pipe.push_response(&initial_refs);
    pipe.push_response(&[&2i32.to_le_bytes(), &[0u8; 8]]);
    pipe.push_response(&[&0i32.to_le_bytes()]);
    assert!(!controller.apply(&dev_id, &off_cfg).unwrap());
    let reqs = pipe.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 3); // GetDeviceInfo + GetDeviceLeds + SetDeviceMode only
    assert_eq!(u16::from_le_bytes([reqs[2][0], reqs[2][1]]), 2);
}

#[test]
fn blocked_pipe_transaction_keeps_controller_snapshot_available_and_rejects_competing_apply() {
    let pipe = Arc::new(FakePipeTransport::new(true));
    pipe.push_response(&[&1i32.to_le_bytes()]);
    let info = make_device_info_blocks("Test Bar", 7, &[("Static", 2, 0x40, 0, 50)]);
    let fields: Vec<_> = info.iter().map(Vec::as_slice).collect();
    for _ in 0..2 {
        pipe.push_response(&fields);
        pipe.push_response(&[&2i32.to_le_bytes(), &[0u8; 8]]);
    }
    pipe.push_response(&[&0i32.to_le_bytes()]);
    let controller = Arc::new(OemLightingController::new(LightingControllerBackends {
        pipe_transport: Some(pipe.clone()),
        ..Default::default()
    }));
    let id = controller.discover(false).unwrap()[0].id.clone();
    let mut sinks = controller.create_lighting_sinks(None, None).unwrap();
    let (entered, started) = std::sync::mpsc::sync_channel(1);
    let (unblock, release) = std::sync::mpsc::sync_channel(1);
    *pipe.block_next.lock().unwrap() = Some((entered, release));
    let runner = controller.clone();
    let worker = std::thread::spawn(move || {
        runner.apply(
            &id,
            &DeviceLightingConfig {
                enabled: false,
                ..Default::default()
            },
        )
    });
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(controller.cached_devices().len(), 1);
    assert_eq!(
        controller.discovery_state(),
        LightingDiscoveryState::Supported
    );
    assert!(!sinks[0].apply_static(&[LightingRgb::BLACK], 0));
    assert_eq!(pipe.requests.lock().unwrap().len(), 3);
    unblock.send(()).unwrap();
    assert!(!worker.join().unwrap().unwrap());
    assert_eq!(pipe.requests.lock().unwrap().len(), 6);
}

#[test]
fn enek_client_backs_off_missing_split_logo_without_re_enumerating() {
    #[derive(Debug)]
    struct CountingOpener {
        inner: FakeHidOpener,
        enums: AtomicUsize,
    }
    impl HidTransportOpener for CountingOpener {
        fn enumerate_paths(&self) -> Result<Vec<String>, LightingDeviceError> {
            self.enums.fetch_add(1, Ordering::Relaxed);
            self.inner.enumerate_paths()
        }
        fn inspect_collection(
            &self,
            path: &str,
        ) -> Result<Option<HidCollectionMetadata>, LightingDeviceError> {
            self.inner.inspect_collection(path)
        }
        fn open_collection(
            &self,
            path: &str,
            writable: bool,
        ) -> Result<Box<dyn HidReportTransport>, LightingDeviceError> {
            self.inner.open_collection(path, writable)
        }
    }

    let kb_path = r"\\?\hid#enek5130#col01".to_string();
    let opener = Arc::new(CountingOpener {
        inner: FakeHidOpener::default(),
        enums: AtomicUsize::new(0),
    });
    opener.inner.paths.lock().unwrap().push(kb_path.clone());
    opener.inner.meta.lock().unwrap().insert(
        kb_path.clone(),
        HidCollectionMetadata {
            path: kb_path.clone(),
            usage_page: EnekRgbProtocol::EXPECTED_USAGE_PAGE,
            feature_report_len: EnekRgbProtocol::REPORT_LENGTH,
            has_report_a1: true,
            has_report_a4: true,
            ..Default::default()
        },
    );
    opener.inner.log.lock().unwrap().feature_replies.insert(
        (kb_path, EnekRgbProtocol::ATTRIBUTE_REPORT_ID),
        vec![0xA1, 1, 0x21, 0, 0, 0, 0, 0, 0, 0, 0],
    );

    let timing = Arc::new(FakeTiming::default());
    let enek = EnekRgbClient::new(opener.clone(), Some(timing.clone()));
    assert!(enek.is_keyboard_available());
    let after_kb = opener.enums.load(Ordering::Relaxed);

    // Logo is absent while keyboard is open: must return false and back off for 1000 ms.
    assert!(!enek.is_logo_available());
    assert_eq!(opener.enums.load(Ordering::Relaxed), after_kb + 1);
    assert!(!enek.is_logo_available());
    assert_eq!(opener.enums.load(Ordering::Relaxed), after_kb + 1);

    timing.advance(1000);
    assert!(!enek.is_logo_available());
    assert_eq!(opener.enums.load(Ordering::Relaxed), after_kb + 2);
}

#[test]
fn acer_hid_rejects_out_of_range_led_count() {
    let opener = FakeHidOpener::default();
    let widths = acer_hid_widths().remove(&0xA4).unwrap();
    for bad_count in [0usize, 17usize] {
        let res = AcerHidLightingDevice::new(
            r"\\?\hid#kyd100#col01",
            opener
                .open_collection(r"\\?\hid#kyd100#col01", false)
                .unwrap(),
            11,
            widths.clone(),
            AcerHidLightingBaseInfo {
                target: 0x21,
                version: 1,
                maximum_speed: 10,
                led_count: bad_count,
                effect_mask: 0x02,
            },
        );
        assert!(matches!(res, Err(LightingDeviceError::InvalidArgument(_))));
    }
}

#[test]
fn key_event_ring_concurrent_spsc_preserves_order_and_bounded_len() {
    const TOTAL: usize = 2000;
    let ring = Arc::new(KeyEventRing::new());
    let producer_ring = Arc::clone(&ring);
    let producer = std::thread::spawn(move || {
        let mut pushed = 0usize;
        while pushed < TOTAL {
            let ev = KeyHookEvent {
                scan_code: (pushed & 0xFFFF) as u16,
                vk_code: pushed as u32,
                extended: (pushed & 1) != 0,
                is_up: (pushed & 2) != 0,
            };
            if producer_ring.try_push(ev) {
                pushed += 1;
            } else {
                std::thread::yield_now();
            }
        }
    });

    let mut received = 0usize;
    while received < TOTAL {
        assert!(ring.len() <= KEY_EVENT_RING_CAPACITY);
        if let Some(ev) = ring.try_pop() {
            assert_eq!(ev.vk_code, received as u32);
            assert_eq!(ev.scan_code, (received & 0xFFFF) as u16);
            assert_eq!(ev.extended, (received & 1) != 0);
            assert_eq!(ev.is_up, (received & 2) != 0);
            received += 1;
        } else {
            std::thread::yield_now();
        }
    }
    producer.join().unwrap();
    assert!(ring.is_empty());
}

#[cfg(windows)]
#[test]
fn windows_key_hook_lifecycle_enforces_single_owner_and_clean_teardown() {
    let mut hook = WindowsKeyHook::start().expect("install WH_KEYBOARD_LL");
    assert!(hook.is_active());
    assert_ne!(hook.thread_id(), 0);
    assert!(matches!(
        WindowsKeyHook::start(),
        Err(preysense_lighting::key_hook::KeyHookError::AlreadyActive)
    ));
    let mut out = Vec::new();
    hook.drain_presses(&mut out);
    drop(hook);

    // Re-installing after drop proves slot release and clean thread join.
    let hook2 = WindowsKeyHook::start().expect("re-install WH_KEYBOARD_LL");
    assert!(hook2.is_active());
    drop(hook2);
}

#[test]
fn acer_ec_sink_reverifies_psee_after_post_wake_drop_and_power_toggle() {
    // Regression test for issue #184 (PT314-51s Clubman_TLM 3-zone EC WMI):
    // firmware may drop PSEE bit 4 a few seconds after wake, after a power toggle,
    // or during effect reselection.
    let mem = Arc::new(FakePhysMem::default());
    mem.bytes
        .lock()
        .unwrap()
        .insert(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS, 0x00);
    let ec_tx = Arc::new(FakeEcTransport {
        drop_psee_on_write: Some(Arc::clone(&mem)),
        ..Default::default()
    });
    let timing = Arc::new(FakeTiming::default());
    let caps = AcerEcLightingCapabilities {
        major: 2,
        minor: 91,
        keyboard: true,
        lightbars: false,
        keyboard_zone_count: 3,
    };
    let kb = Arc::new(
        AcerEcLightingDevice::new(
            caps,
            0,
            3,
            EcWmiSchema::default(),
            ec_tx.clone(),
            Some(mem.clone()),
            true,
            false,
            Some(timing.clone()),
        )
        .unwrap(),
    );
    let frame = [LightingRgb::new(0x00, 0xAE, 0xC7); FRAME_CELL_COUNT];

    // 1. Wake + first visible frame succeeds and verifies PSEE bit 4.
    kb.reset_platform_enablement_verification();
    let mut sink1 = AcerEcTransportSink::new(Arc::clone(&kb), None);
    assert!(sink1.apply_frame(&frame, 100));
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK)
    );
    assert!(kb.verify_psee_readback().verified);

    // A typing burst can fade to black at nonzero brightness. Firmware drops
    // PSEE during the next keypress, still inside the periodic check interval.
    assert!(sink1.apply_frame(&[LightingRgb::new(0, 0, 0); FRAME_CELL_COUNT], 100));
    let before_key = ec_tx.calls.lock().unwrap().len();
    ec_tx.drop_psee_once.store(true, Ordering::Relaxed);
    assert!(sink1.apply_frame(&frame, 100));
    assert!(ec_tx.calls.lock().unwrap().len() - before_key >= 10);
    assert!(kb.verify_psee_readback().verified);

    // 2. Simulate firmware clearing PSEE bit 4 a few seconds after wake while the
    // typing effect is still running; the next visible frame after the cooldown
    // must re-enable PSEE before writing the zone colors.
    mem.bytes
        .lock()
        .unwrap()
        .insert(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS, 0x00);
    timing.advance(2500);
    let calls_before = ec_tx.calls.lock().unwrap().len();
    assert!(sink1.apply_frame(&frame, 100));
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK)
    );
    assert!(
        ec_tx.calls.lock().unwrap().len() - calls_before >= 5,
        "expected full 3-zone write after re-enabling PSEE on post-wake drop"
    );

    // A failed periodic check must not let an immediate retry report success
    // while physical readback is still unavailable.
    timing.advance(2500);
    mem.fail_reads.store(true, Ordering::Relaxed);
    assert!(!sink1.apply_frame(&frame, 100));
    assert!(!sink1.apply_frame(&frame, 100));
    mem.fail_reads.store(false, Ordering::Relaxed);
    timing.advance(2500);
    assert!(sink1.apply_frame(&frame, 100));

    // 3. Explicit power-off re-arms visible-frame verification; turning back on with
    // a fresh sink (e.g. Rainbow Typing or reselecting another typing effect) must
    // immediately re-enable PSEE even without waiting for the 2s cooldown.
    kb.apply_colors(&[0, 0, 0], 0).unwrap();
    mem.bytes
        .lock()
        .unwrap()
        .insert(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS, 0x00);
    let mut sink2 = AcerEcTransportSink::new(Arc::clone(&kb), None);
    let calls_before_on = ec_tx.calls.lock().unwrap().len();
    ec_tx.drop_psee_once.store(true, Ordering::Relaxed);
    assert!(sink2.apply_frame(&frame, 100));
    assert_eq!(
        mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS),
        Some(AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK)
    );
    assert!(
        ec_tx.calls.lock().unwrap().len() - calls_before_on >= 10,
        "expected initial + replayed 3-zone write when toggling back on"
    );

    // 4. Transient physical-memory read failure on a new sink returns false so
    // UnifiedLightingEngine retries instead of caching a dark frame.
    let mut sink3 = AcerEcTransportSink::new(Arc::clone(&kb), None);
    mem.fail_reads.store(true, Ordering::Relaxed);
    assert!(!sink3.apply_frame(&frame, 100));
    mem.fail_reads.store(false, Ordering::Relaxed);
    timing.advance(2500);
    assert!(sink3.apply_frame(&frame, 100));
    assert!(kb.verify_psee_readback().verified);
    kb.dispose();
}
