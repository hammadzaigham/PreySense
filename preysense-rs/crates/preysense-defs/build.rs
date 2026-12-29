use std::env;
use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;

use flate2::read::GzDecoder;
use serde_json::Value;

fn parse_hex_u64(v: &Value, ctx: &str) -> u64 {
    match v {
        Value::String(s) => {
            let trimmed = s.trim();
            if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u64::from_str_radix(hex, 16)
                    .unwrap_or_else(|e| panic!("Invalid hex value for {ctx} ({trimmed}): {e}"))
            } else {
                trimmed
                    .parse::<u64>()
                    .unwrap_or_else(|e| panic!("Invalid integer string for {ctx} ({trimmed}): {e}"))
            }
        }
        Value::Number(n) => n
            .as_u64()
            .unwrap_or_else(|| panic!("Expected unsigned integer for {ctx}, got {n}")),
        other => panic!("Expected hex string or integer for {ctx}, got {other}"),
    }
}

fn sha256_simple_hex(bytes: &[u8]) -> String {
    // Pure build-time SHA-256 (FIPS 180-4) so we need zero crypto crate dependencies.
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (bytes.len() as u64) * 8;
    let mut data = bytes.to_vec();
    data.push(0x80);
    while (data.len() % 64) != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in data.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = manifest_dir
        .join("..")
        .join("..")
        .join("..")
        .canonicalize()
        .expect("Failed to locate PreySense repository root");
    let resources_dir = repo_root.join("PreySense.Core").join("Resources");

    let hw_defs_path = resources_dir.join("HardwareDefinitions.json");
    let driver_path = resources_dir.join("PreySenseDriver.sys");
    let layouts_gz_path = resources_dir
        .join("Rgb")
        .join("OemUsbKeyboardLayouts.json.gz");

    println!("cargo:rerun-if-changed={}", hw_defs_path.display());
    println!("cargo:rerun-if-changed={}", driver_path.display());
    println!("cargo:rerun-if-changed={}", layouts_gz_path.display());

    let raw_defs = fs::read_to_string(&hw_defs_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", hw_defs_path.display()));
    let defs: Value = serde_json::from_str(&raw_defs).expect("Invalid HardwareDefinitions.json");

    let pci = &defs["pci"];
    let mch = &pci["mchbarLayouts"];
    let platforms = &defs["platforms"]["phn16sI51"];
    let ec_families = defs["ecFamilies"].as_object().expect("ecFamilies object");
    let eram = &defs["registers"]["eram"];
    let xram = &defs["registers"]["xram"];
    let wmi = &defs["wmi"];
    let smbios = &defs["smbiosAndLighting"];
    let usb = &smbios["usbLighting"];

    let mut out = String::new();
    out.push_str("// @generated by preysense-defs/build.rs from PreySense.Core/Resources/HardwareDefinitions.json\n");
    out.push_str(&format!(
        "pub const HARDWARE_DEFINITIONS_SCHEMA_VERSION: u32 = {};\n\n",
        parse_hex_u64(&defs["schemaVersion"], "schemaVersion")
    ));

    out.push_str("pub mod pci {\n");
    out.push_str(&format!(
        "    pub const INTEL_VENDOR_ID: u16 = 0x{:04X};\n",
        parse_hex_u64(&pci["intelVendorId"], "pci.intelVendorId")
    ));
    out.push_str(&format!(
        "    pub const NVIDIA_VENDOR_TOKEN: &str = {:?};\n",
        pci["nvidiaVendorToken"].as_str().unwrap()
    ));
    out.push_str(&format!(
        "    pub const MCHBAR_MASK_BITS_39_TO_15: u64 = 0x{:X};\n",
        parse_hex_u64(&mch["Bits39To15"], "pci.mchbarLayouts.Bits39To15")
    ));
    out.push_str(&format!(
        "    pub const MCHBAR_MASK_BITS_39_TO_17: u64 = 0x{:X};\n",
        parse_hex_u64(&mch["Bits39To17"], "pci.mchbarLayouts.Bits39To17")
    ));
    out.push_str(&format!(
        "    pub const MCHBAR_MASK_BITS_42_TO_17: u64 = 0x{:X};\n",
        parse_hex_u64(&mch["Bits42To17"], "pci.mchbarLayouts.Bits42To17")
    ));
    out.push_str(&format!(
        "    pub const PANTHER_LAKE_HOST_BRIDGE_ID: u16 = 0x{:04X};\n",
        parse_hex_u64(
            &pci["pantherLakeHostBridgeId"],
            "pci.pantherLakeHostBridgeId"
        )
    ));
    out.push_str("}\n\n");

    out.push_str("pub mod platforms {\n");
    out.push_str(&format!(
        "    pub const PHN16S_I51_MODEL_ID: &str = {:?};\n",
        platforms["modelId"].as_str().unwrap()
    ));
    out.push_str(&format!(
        "    pub const PHN16S_I51_BOARD_PRODUCT: &str = {:?};\n",
        platforms["boardProduct"].as_str().unwrap()
    ));
    out.push_str("}\n\n");

    out.push_str("pub mod ec {\n");
    out.push_str("    #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n");
    out.push_str("    pub struct EcFamilySpec {\n");
    out.push_str("        pub id: &'static str,\n");
    out.push_str("        pub model: &'static str,\n");
    out.push_str("        pub ec_version: &'static str,\n");
    out.push_str("        pub architecture: &'static str,\n");
    out.push_str("        pub expected_chip_id: u16,\n");
    out.push_str("        pub stage_count: u8,\n");
    out.push_str("        pub record_size: u8,\n");
    out.push_str("        pub eram_base: u32,\n");
    out.push_str("        pub erm4_base: u32,\n");
    out.push_str("        pub eubc_base: Option<u32>,\n");
    out.push_str("        pub fan_table_base: u16,\n");
    out.push_str("        pub fanm: u16,\n");
    out.push_str("        pub loaded_slot: u16,\n");
    out.push_str("        pub variant_selector: u16,\n");
    out.push_str("        pub actp: u16,\n");
    out.push_str("    }\n\n");
    out.push_str("    pub const EC_FAMILIES: &[EcFamilySpec] = &[\n");
    for (id, fam) in ec_families {
        let eubc = match &fam["eubcBase"] {
            Value::Null => "None".to_string(),
            other => format!(
                "Some(0x{:08X})",
                parse_hex_u64(other, &format!("{id}.eubcBase"))
            ),
        };
        out.push_str("        EcFamilySpec {\n");
        out.push_str(&format!("            id: {:?},\n", id));
        out.push_str(&format!(
            "            model: {:?},\n",
            fam["model"].as_str().unwrap()
        ));
        out.push_str(&format!(
            "            ec_version: {:?},\n",
            fam["ecVersion"].as_str().unwrap()
        ));
        out.push_str(&format!(
            "            architecture: {:?},\n",
            fam["architecture"].as_str().unwrap()
        ));
        out.push_str(&format!(
            "            expected_chip_id: 0x{:04X},\n",
            parse_hex_u64(&fam["expectedChipId"], "expectedChipId")
        ));
        out.push_str(&format!(
            "            stage_count: {},\n",
            parse_hex_u64(&fam["stageCount"], "stageCount")
        ));
        out.push_str(&format!(
            "            record_size: {},\n",
            parse_hex_u64(&fam["recordSize"], "recordSize")
        ));
        out.push_str(&format!(
            "            eram_base: 0x{:08X},\n",
            parse_hex_u64(&fam["eramBase"], "eramBase")
        ));
        out.push_str(&format!(
            "            erm4_base: 0x{:08X},\n",
            parse_hex_u64(&fam["erm4Base"], "erm4Base")
        ));
        out.push_str(&format!("            eubc_base: {eubc},\n"));
        out.push_str(&format!(
            "            fan_table_base: 0x{:04X},\n",
            parse_hex_u64(&fam["fanTableBase"], "fanTableBase")
        ));
        out.push_str(&format!(
            "            fanm: 0x{:04X},\n",
            parse_hex_u64(&fam["fanm"], "fanm")
        ));
        out.push_str(&format!(
            "            loaded_slot: 0x{:04X},\n",
            parse_hex_u64(&fam["loadedSlot"], "loadedSlot")
        ));
        out.push_str(&format!(
            "            variant_selector: 0x{:04X},\n",
            parse_hex_u64(&fam["variantSelector"], "variantSelector")
        ));
        out.push_str(&format!(
            "            actp: 0x{:04X},\n",
            parse_hex_u64(&fam["actp"], "actp")
        ));
        out.push_str("        },\n");
    }
    out.push_str("    ];\n");
    out.push_str("}\n\n");

    out.push_str("pub mod registers {\n");
    out.push_str("    pub mod eram {\n");
    for (name, key) in [
        ("PHN16S_71_BASE", "phn16s71Base"),
        ("PHN16_71_BASE", "phn1671Base"),
        ("PL1_OFFSET", "pl1Offset"),
        ("PL2_OFFSET", "pl2Offset"),
        ("FLAGS_OFFSET", "flagsOffset"),
        ("FAN_STAGE_OFFSET", "fanStageOffset"),
        ("CPU_TEMP_OFFSET", "cpuTempOffset"),
        ("GPU_TEMP_OFFSET", "gpuTempOffset"),
        ("CPU_FAN_RPM_OFFSET", "cpuFanRpmOffset"),
        ("GPU_FAN_RPM_OFFSET", "gpuFanRpmOffset"),
        ("ACTP_OFFSET", "actpOffset"),
        ("EUBC_OFFSET_FROM_ERAM", "eubcOffsetFromEram"),
    ] {
        out.push_str(&format!(
            "        pub const {name}: u32 = 0x{:X};\n",
            parse_hex_u64(&eram[key], key)
        ));
    }
    out.push_str("    }\n");
    out.push_str("    pub mod xram {\n");
    for (name, key) in [
        ("LOADED_SLOT", "loadedSlot"),
        ("EFN1_CPU_PCT", "efn1CpuPct"),
        ("EFN2_GPU_PCT", "efn2GpuPct"),
        ("VARIANT_SELECTOR", "variantSelector"),
        ("FANM", "fanm"),
        ("STAGE", "stage"),
        ("MAX_OVERRIDE_ODST", "maxOverrideOdst"),
        ("CUSTOM_FLAGS_USBC", "customFlagsUsbc"),
        ("ACTP", "actp"),
        ("CHARGER_STAGING", "chargerStaging"),
        ("FAN_TABLE_BASE", "fanTableBase"),
        ("CACHED_MODE", "cachedMode"),
        ("EUBC_INLET", "eubcInlet"),
    ] {
        out.push_str(&format!(
            "        pub const {name}: u16 = 0x{:04X};\n",
            parse_hex_u64(&xram[key], key)
        ));
    }
    out.push_str("    }\n");
    out.push_str("}\n\n");

    out.push_str("pub mod wmi {\n");
    out.push_str(&format!(
        "    pub const NAMESPACE: &str = {:?};\n",
        wmi["namespace"].as_str().unwrap()
    ));
    for (name, key) in [
        ("CLASS_GAMING_FUNCTION", "gamingFunction"),
        ("CLASS_APGE_ACTION", "apgeAction"),
        ("CLASS_BATTERY_CONTROL", "batteryControl"),
    ] {
        out.push_str(&format!(
            "    pub const {name}: &str = {:?};\n",
            wmi["classes"][key].as_str().unwrap()
        ));
    }
    for (name, key) in [
        ("METHOD_GET_MISC_SETTING", "getMiscSetting"),
        ("METHOD_SET_MISC_SETTING", "setMiscSetting"),
        ("METHOD_GET_SYSTEM_INFO", "getSystemInfo"),
        ("METHOD_SET_FAN_SPEED", "setFanSpeed"),
        ("METHOD_SET_FAN_BEHAVIOR", "setFanBehavior"),
        ("METHOD_GET_FAN_TABLE", "getFanTable"),
        ("METHOD_SET_FAN_TABLE", "setFanTable"),
        ("METHOD_SET_PROFILE", "setProfile"),
    ] {
        out.push_str(&format!(
            "    pub const {name}: &str = {:?};\n",
            wmi["gamingMethods"][key].as_str().unwrap()
        ));
    }
    for (name, key) in [
        ("SENSOR_CPU_TEMP", "cpuTemperature"),
        ("SENSOR_CPU_FAN_RPM", "cpuFanRpm"),
        ("SENSOR_GPU_FAN_RPM", "gpuFanRpm"),
        ("SENSOR_GPU_TEMP", "gpuTemperature"),
    ] {
        out.push_str(&format!(
            "    pub const {name}: u32 = {};\n",
            parse_hex_u64(&wmi["sensors"][key], key)
        ));
    }
    for (name, key) in [
        ("MODE_QUIET", "quiet"),
        ("MODE_BALANCED", "balanced"),
        ("MODE_PERFORMANCE", "performance"),
        ("MODE_TURBO", "turbo"),
        ("MODE_ECO", "eco"),
    ] {
        out.push_str(&format!(
            "    pub const {name}: u8 = {};\n",
            parse_hex_u64(&wmi["powerModes"][key], key)
        ));
    }
    for (name, key) in [
        ("GPU_MUX_OPTIMUS", "optimus"),
        ("GPU_MUX_AUTOMATIC", "automatic"),
        ("GPU_MUX_DISCRETE", "discrete"),
    ] {
        out.push_str(&format!(
            "    pub const {name}: u8 = {};\n",
            parse_hex_u64(&wmi["gpuMux"][key], key)
        ));
    }
    out.push_str("}\n\n");

    let mode_pids: Vec<String> = smbios["chiconyModeKeyProductIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| format!("0x{:04X}", parse_hex_u64(v, "chiconyModeKeyProductIds")))
        .collect();
    out.push_str("pub mod smbios_and_lighting {\n");
    out.push_str(&format!(
        "    pub const SMBIOS_TYPE: u8 = {};\n",
        parse_hex_u64(&smbios["smbiosType"], "smbiosType")
    ));
    out.push_str(&format!(
        "    pub const SMBIOS_FIELD_KEYBOARD_ZONES: usize = {};\n",
        parse_hex_u64(
            &smbios["smbiosFieldKeyboardZones"],
            "smbiosFieldKeyboardZones"
        )
    ));
    out.push_str(&format!(
        "    pub const SMBIOS_FIELD_RGB_KEYBOARD: usize = {};\n",
        parse_hex_u64(&smbios["smbiosFieldRgbKeyboard"], "smbiosFieldRgbKeyboard")
    ));
    out.push_str(&format!(
        "    pub const SMBIOS_FIELD_LIGHTBARS: usize = {};\n",
        parse_hex_u64(&smbios["smbiosFieldLightbars"], "smbiosFieldLightbars")
    ));
    out.push_str(&format!(
        "    pub const ACER_EC_HARDWARE_ID: &str = {:?};\n",
        smbios["acerEcHardwareId"].as_str().unwrap()
    ));
    out.push_str(&format!(
        "    pub const ENEK_HARDWARE_ID: &str = {:?};\n",
        smbios["enekHardwareId"].as_str().unwrap()
    ));
    out.push_str(&format!(
        "    pub const ENEK_USAGE_PAGE: u16 = 0x{:04X};\n",
        parse_hex_u64(&smbios["enekUsagePage"], "enekUsagePage")
    ));
    out.push_str(&format!(
        "    pub const CHICONY_VENDOR_ID: u16 = 0x{:04X};\n",
        parse_hex_u64(&smbios["chiconyVendorId"], "chiconyVendorId")
    ));
    out.push_str(&format!(
        "    pub const CHICONY_SPECIAL_KEY_USAGE_PAGE: u16 = 0x{:04X};\n",
        parse_hex_u64(
            &smbios["chiconySpecialKeyUsagePage"],
            "chiconySpecialKeyUsagePage"
        )
    ));
    out.push_str(&format!(
        "    pub const NITRO_SPECIAL_KEY_USAGE: u16 = 0x{:04X};\n",
        parse_hex_u64(&smbios["nitroSpecialKeyUsage"], "nitroSpecialKeyUsage")
    ));
    out.push_str(&format!(
        "    pub const CHICONY_MODE_KEY_PRODUCT_IDS: &[u16] = &[{}];\n",
        mode_pids.join(", ")
    ));
    out.push_str("    pub mod usb {\n");
    out.push_str(&format!(
        "        pub const ACER_VENDOR_ID: u16 = 0x{:04X};\n",
        parse_hex_u64(&usb["acerVendorId"], "acerVendorId")
    ));
    out.push_str(&format!(
        "        pub const ACER_USAGE_PAGE: u16 = 0x{:04X};\n",
        parse_hex_u64(&usb["acerUsagePage"], "acerUsagePage")
    ));
    out.push_str(&format!(
        "        pub const DARFON_VENDOR_ID: u16 = 0x{:04X};\n",
        parse_hex_u64(&usb["darfonVendorId"], "darfonVendorId")
    ));
    out.push_str(&format!(
        "        pub const DARFON_USAGE_PAGE: u16 = 0x{:04X};\n",
        parse_hex_u64(&usb["darfonUsagePage"], "darfonUsagePage")
    ));
    out.push_str(&format!(
        "        pub const SUNREX_VENDOR_ID: u16 = 0x{:04X};\n",
        parse_hex_u64(&usb["sunrexVendorId"], "sunrexVendorId")
    ));
    out.push_str(&format!(
        "        pub const SUNREX_USAGE_PAGE: u16 = 0x{:04X};\n",
        parse_hex_u64(&usb["sunrexUsagePage"], "sunrexUsagePage")
    ));
    out.push_str(&format!(
        "        pub const PH1673_SUNREX_PRODUCT_ID: u16 = 0x{:04X};\n",
        parse_hex_u64(&usb["ph1673SunrexProductId"], "ph1673SunrexProductId")
    ));
    out.push_str(&format!(
        "        pub const ORDINARY_WAVE_MODE_ID: u8 = {};\n",
        parse_hex_u64(&usb["ordinaryWaveModeId"], "ordinaryWaveModeId")
    ));
    out.push_str(&format!(
        "        pub const ROW_WAVE_MODE_ID: u8 = {};\n",
        parse_hex_u64(&usb["rowWaveModeId"], "rowWaveModeId")
    ));
    out.push_str("    }\n");
    out.push_str("}\n\n");

    let driver_bytes = fs::read(&driver_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", driver_path.display()));
    let driver_sha = sha256_simple_hex(&driver_bytes);
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out_dir.join("PreySenseDriver.sys"), &driver_bytes).expect("write driver copy");

    // Decompress OemUsbKeyboardLayouts.json.gz once at build time and emit deduplicated
    // static Rust tables (~5 KB total) instead of embedding 338 KB of raw JSON.
    let gz_file = File::open(&layouts_gz_path)
        .unwrap_or_else(|e| panic!("Failed to open {}: {e}", layouts_gz_path.display()));
    let mut decoder = GzDecoder::new(gz_file);
    let mut layouts_json = String::new();
    decoder
        .read_to_string(&mut layouts_json)
        .expect("Failed to decompress OemUsbKeyboardLayouts.json.gz");
    let layouts_val: Value = serde_json::from_str(&layouts_json)
        .expect("Decompressed OemUsbKeyboardLayouts.json is invalid JSON");

    let mut key_names: Vec<String> = Vec::new();
    let mut key_name_map: std::collections::BTreeMap<String, u16> =
        std::collections::BTreeMap::new();
    let mut intern_name = |name: &str| -> u16 {
        if let Some(&idx) = key_name_map.get(name) {
            return idx;
        }
        let idx = u16::try_from(key_names.len()).expect("OEM key name table exceeds u16");
        key_names.push(name.to_string());
        key_name_map.insert(name.to_string(), idx);
        idx
    };

    let mut key_tables: Vec<Vec<(u8, u16, i16)>> = Vec::new();
    let mut key_table_map: std::collections::BTreeMap<Vec<(u8, u16, i16)>, usize> =
        std::collections::BTreeMap::new();
    let mut intern_table = |arr: &[Value]| -> usize {
        let mut table = Vec::with_capacity(arr.len());
        for k in arr {
            let idx_raw = k.get("index").and_then(Value::as_i64).unwrap_or(0);
            let index = u8::try_from(idx_raw).expect("OEM key index exceeds u8");
            let name = k.get("name").and_then(Value::as_str).unwrap_or("");
            let name_idx = intern_name(name);
            let slot_raw = k.get("slot").and_then(Value::as_i64).unwrap_or(-1);
            let slot = i16::try_from(slot_raw).expect("OEM key slot exceeds i16");
            table.push((index, name_idx, slot));
        }
        if let Some(&tid) = key_table_map.get(&table) {
            return tid;
        }
        let tid = key_tables.len();
        key_table_map.insert(table.clone(), tid);
        key_tables.push(table);
        tid
    };

    let acer_keys = layouts_val
        .get("Acer")
        .and_then(|v| v.get("keys"))
        .and_then(Value::as_array)
        .expect("Acer keys array");
    let acer_table_idx = intern_table(acer_keys);

    let darfon_keys = layouts_val
        .get("Darfon")
        .and_then(|v| v.get("keys"))
        .and_then(Value::as_array)
        .expect("Darfon keys array");
    let darfon_table_idx = intern_table(darfon_keys);

    let mut sunrex_pids: Vec<(u16, usize)> = Vec::new();
    if let Some(sunrex) = layouts_val.get("Sunrex").and_then(Value::as_object) {
        let mut sorted: Vec<(&String, &Value)> = sunrex.iter().collect();
        sorted.sort_by_key(|(pid, _)| u16::from_str_radix(pid, 16).expect("Sunrex PID hex"));
        for (pid_str, val) in sorted {
            let pid = u16::from_str_radix(pid_str, 16).expect("Sunrex PID hex");
            let arr = val.as_array().expect("Sunrex PID keys array");
            let tid = intern_table(arr);
            sunrex_pids.push((pid, tid));
        }
    }

    let emit_modes = |out: &mut String, const_name: &str, items: &[Value]| {
        out.push_str(&format!("    pub const {const_name}: &[OemModeDef] = &[\n"));
        for m in items {
            let num = |k: &str| m.get(k).and_then(Value::as_i64).unwrap_or(0);
            let name = m.get("name").and_then(Value::as_str).unwrap_or("");
            out.push_str(&format!(
                "        OemModeDef {{ id: {}, name: {name:?}, flags: {}, speed_min: {}, speed_max: {}, brightness_min: {}, brightness_max: {}, default_speed: {}, default_brightness: {}, default_direction: {}, color_mode: {} }},\n",
                num("id") as u8,
                num("flags") as u32,
                num("speedMin") as i32,
                num("speedMax") as i32,
                num("brightnessMin") as i32,
                num("brightnessMax") as i32,
                num("defaultSpeed") as i32,
                num("defaultBrightness") as i32,
                num("defaultDirection") as i32,
                num("colorMode") as i32,
            ));
        }
        out.push_str("    ];\n");
    };

    out.push_str("pub mod oem_layouts {\n");
    out.push_str("    #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n");
    out.push_str("    pub struct OemKeyDef { pub index: u8, pub name_idx: u16, pub slot: i16 }\n");
    out.push_str("    #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n");
    out.push_str("    pub struct OemModeDef { pub id: u8, pub name: &'static str, pub flags: u32, pub speed_min: i32, pub speed_max: i32, pub brightness_min: i32, pub brightness_max: i32, pub default_speed: i32, pub default_brightness: i32, pub default_direction: i32, pub color_mode: i32 }\n");
    out.push_str("    pub const KEY_NAMES: &[&str] = &[\n");
    for name in &key_names {
        out.push_str(&format!("        {name:?},\n"));
    }
    out.push_str("    ];\n");
    out.push_str("    pub const KEY_TABLES: &[&[OemKeyDef]] = &[\n");
    for table in &key_tables {
        out.push_str("        &[");
        for &(index, name_idx, slot) in table {
            out.push_str(&format!(
                "OemKeyDef{{index:{index},name_idx:{name_idx},slot:{slot}}},"
            ));
        }
        out.push_str("],\n");
    }
    out.push_str("    ];\n");
    out.push_str(&format!(
        "    pub const ACER_TABLE_IDX: usize = {acer_table_idx};\n"
    ));
    out.push_str(&format!(
        "    pub const DARFON_TABLE_IDX: usize = {darfon_table_idx};\n"
    ));
    out.push_str("    pub const SUNREX_PIDS: &[(u16, usize)] = &[\n");
    for &(pid, tid) in &sunrex_pids {
        out.push_str(&format!("        (0x{pid:04X}, {tid}),\n"));
    }
    out.push_str("    ];\n");
    let modes_obj = layouts_val.get("Modes").and_then(Value::as_object);
    let mode_slice = |key: &str| -> &[Value] {
        modes_obj
            .and_then(|o| o.get(key))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    };
    emit_modes(&mut out, "ACER_MODES", mode_slice("Acer"));
    emit_modes(&mut out, "DARFON_MODES", mode_slice("Darfon"));
    emit_modes(&mut out, "SUNREX_MODES", mode_slice("Sunrex"));
    out.push_str("}\n");

    out.push_str("pub mod assets {\n");
    out.push_str(&format!(
        "    pub const DRIVER_BYTES_LEN: usize = {};\n",
        driver_bytes.len()
    ));
    out.push_str(&format!(
        "    pub const DRIVER_SHA256_HEX: &str = {driver_sha:?};\n"
    ));
    out.push_str("    pub const PREYSENSE_DRIVER_SYS: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/PreySenseDriver.sys\"));\n");
    out.push_str("}\n");

    fs::write(out_dir.join("generated_hardware_defs.rs"), out)
        .expect("Failed to write generated_hardware_defs.rs");
}
