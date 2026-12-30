//! Exact ROM factory fan tables decoded from the verified Acer EC images:
//! Neo16S (PHN16S-71 ZBJ-KQ EC 1.08), Macan (PHN16-73 Macan_ARX EC 1.08),
//! Compass (PHN16-71 ZGRJ EC 1.05), Discovery/EQS (PH16-71/PH18-71 ZGRB-E EC 1.06),
//! ZPC (PH16-73 Emira_ARX EC 1.05), ZPD (PH18-73 Vantage_ARX EC 1.09),
//! Etron (PH16-72 eTron_RTX ZGWB-E EC 1.05), PHN16-72 (Compal JH63T/JH83T EC 1.15),
//! and Clubman (PT314-51s Compal GH47H EC 1.08).

use crate::fans::quanta::{
    Compal8051ReferenceHelper, NativeFanTableBinaryCodec, QUANTA_TABLE_BASE, QuantaFanSlotMapping,
    SNAPSHOT_SIZE_BYTES, format_wmi_mode_name, hex_decode,
};
use crate::fans::types::{
    DISABLED_TRIP_CELSIUS, FactoryFanStage, FactoryFanTable, FanBoostReference,
    FanReferenceIdentity, NativeEcStageConfig, NativeFanTableLayout, SoftwareCoolingPoint,
};

/// PHN16S-71 ZBJ-KQ EC 1.08 factory reference (12x11 coupled, 10 tables @ 0x10190).
#[derive(Debug, Default)]
pub struct FactoryFanReference;

impl FactoryFanReference {
    pub const MODEL: &'static str = "Predator PHN16S-71";
    pub const EC_VERSION: &'static str = "1.08";
    pub const DISABLED_TRANSITION_CELSIUS: i32 = DISABLED_TRIP_CELSIUS;

    const RAW_TABLES: [&'static str; 10] = [
        "00ff37003400000000000101053c2837280866086601020541383a35092e092e010305463d3d3809f609f60104054a42403b0c6c0c620105ff4e47433e0f6e0f3c0106ff5f4b5641135613560107ff7f557f4e157c157c0108ff7f7f7f7f157c157c0009ff7f7f7f7f157c157c000aff7f7f7f7f157c157c000bff7f7f7f7f1a90190000",
        "00ff32003200000000000101053628382807b207bc0102053c333d33092e092e0103054137423909f609f6010405463d473e0c6c0c620105ff4b424c430f3c0f3c0106ff7f477f4810fe10fe0107ff7f7f7f7f10fe10fe0008ff7f7f7f7f10fe10fe0009ff7f7f7f7f10fe10fe000aff7f7f7f7f10fe10fe000bff7f7f7f7f1a90190000",
        "00ff3800320000000000010105412838280708073a01020548373e3307b207bc0103054e404439092e092e0104055447493f09f609f60105ff594d4d450c6c0c620106ff7f537f4a0e100e100107ff7f7f7f7f0e100e100008ff7f7f7f7f0e100e100009ff7f7f7f7f0e100e10000aff7f7f7f7f0e100e10000bff7f7f7f7f1a90190000",
        "00ff390039000000000001010540283e280708073a0102054638423807b207bc0103054c41473d0866086601040551474b41092e092e0105ff7f4d504609f609f60106ff7f7f7f4a0b220b220107ff7f7f7f7f0b220b220008ff7f7f7f7f0b220b220009ff7f7f7f7f0b220b22000aff7f7f7f7f0b220b22000bff7f7f7f7f1a90190000",
        "00ff390039000000000001010540283e280708073a0102054638423807b207bc0103054c41473d0866086601040551474b41092e092e0105ff7f4d504609f609f60106ff7f7f7f4a0b220b220107ff7f7f7f7f0b220b220008ff7f7f7f7f0b220b220009ff7f7f7f7f0b220b22000aff7f7f7f7f0b220b22000bff7f7f7f7f1a90190000",
        "00ff37003400000000000101053c32372f0780076201020541383a350848085c010305463d3d3808de08f20104054a42403b0ac80af00105ff4e47433e0dac0e100106ff5f4b5641119411e40107ff7f557f5212f213240108ff7f7f7f7f12f213240009ff7f7f7f7f12f21324000aff7f7f7f7f12f21324000bff7f7f7f7f12f2132400",
        "00ff3000370000000000010105342d3a3506e006cc01020538313d38078007620103053d35403b0848085c0104054139433e08de08f20105ff463e46410ac80af00106ff4b424a440dac0e100107ff55475647102210400108ff7f4c7f4c119411e40109ff7f7f7f7f119411e4000aff7f7f7f7f119411e4000bff7f7f7f7f12f2132400",
        "00ff3800320000000000010105402d352f0668066801020547373b3106e006cc0103054c3f41340848085c0104055146473a08de08f20105ff564b4e400ac80af00106ff7f507f460c580c6c0107ff7f7f7f7f0c580c6c0008ff7f7f7f7f0c580c6c0009ff7f7f7f7f0c580c6c000aff7f7f7f7f0c580c6c000bff7f7f7f7f12f2132400",
        "00ff390039000000000001010540283e28066806680102054638423806e006cc0103054c41473d0780076201040551474b410848085c0105ff7f4d504608de08f20106ff7f7f7f4a09f609d80107ff7f7f7f7f09f609d80008ff7f7f7f7f09f609d80009ff7f7f7f7f09f609d8000aff7f7f7f7f09f609d8000bff7f7f7f7f12f2132400",
        "00ff390039000000000001010540283e28066806680102054638423806e006cc0103054c41473d0780076201040551474b410848085c0105ff7f4d504608de08f20106ff7f7f7f4a09f609d80107ff7f7f7f7f09f609d80008ff7f7f7f7f09f609d80009ff7f7f7f7f09f609d8000aff7f7f7f7f09f609d8000bff7f7f7f7f12f2132400",
    ];

    pub fn get_table(wmi_mode: u8, variant_bit: i32) -> Option<FactoryFanTable> {
        if !(0..=1).contains(&variant_bit) {
            return None;
        }
        let slot = QuantaFanSlotMapping::standard().slot_for_mode(wmi_mode)? as usize;
        let idx = (variant_bit as usize) * 5 + slot;
        let bytes = hex_decode(Self::RAW_TABLES[idx]).ok()?;
        let stages = NativeFanTableBinaryCodec::decode_stages(&bytes, 12, 11, true, true);
        Some(FactoryFanTable {
            mode_name: format_wmi_mode_name(wmi_mode),
            wmi_mode,
            variant_bit,
            ec_mode_code: slot as i32,
            ec_image_offset: 0x10190 + idx * 132,
            stages,
            layout: NativeFanTableLayout::neo16s(),
        })
    }

    pub fn try_decode_live_xram_table(
        raw132: &[u8],
        wmi_mode: u8,
        variant_bit: i32,
        allow_custom_terminal_ceiling: bool,
    ) -> Result<FactoryFanTable, String> {
        if raw132.len() != 132 {
            return Err(format!("Expected 132 bytes, got {}.", raw132.len()));
        }
        let mut stages = Vec::with_capacity(12);
        for i in 0..12 {
            let p = i * 11;
            if raw132[p] != i as u8 {
                return Err(format!(
                    "Stage {i} index mismatch: got 0x{:02X}.",
                    raw132[p]
                ));
            }
            if raw132[p + 10] > 1 {
                return Err(format!(
                    "Stage {i} filter flag invalid: 0x{:02X}.",
                    raw132[p + 10]
                ));
            }
            let (cpu_rise, cpu_fall, gpu_rise, gpu_fall) = (
                raw132[p + 2] as i32,
                raw132[p + 3] as i32,
                raw132[p + 4] as i32,
                raw132[p + 5] as i32,
            );
            if cpu_rise.max(cpu_fall).max(gpu_rise.max(gpu_fall)) > DISABLED_TRIP_CELSIUS {
                return Err(format!("Stage {i} temperature out of range."));
            }
            let cpu_rpm = u16::from_be_bytes([raw132[p + 6], raw132[p + 7]]) as i32;
            let gpu_rpm = u16::from_be_bytes([raw132[p + 8], raw132[p + 9]]) as i32;
            if cpu_rpm > 12_000 || gpu_rpm > 12_000 {
                return Err(format!("Stage {i} RPM out of range ({cpu_rpm}/{gpu_rpm})."));
            }
            stages.push(FactoryFanStage {
                index: i,
                transition_counter_raw: raw132[p + 1] as i32,
                cpu_rise_c: cpu_rise,
                cpu_fall_c: cpu_fall,
                gpu_rise_c: gpu_rise,
                gpu_fall_c: gpu_fall,
                cpu_target_rpm: cpu_rpm,
                gpu_target_rpm: gpu_rpm,
                filter_flag_raw: raw132[p + 10] as i32,
                raw_hex: String::new(),
            });
        }
        let max_cpu = stages[11].cpu_target_rpm;
        let max_gpu = stages[11].gpu_target_rpm;
        if !allow_custom_terminal_ceiling && (max_cpu <= 0 || max_gpu <= 0) {
            return Err("Terminal max-RPM slot is zero.".into());
        }
        let (mut prev_cpu_rpm, mut prev_gpu_rpm) = (0, 0);
        let (mut prev_cpu_rise, mut prev_gpu_rise) = (0, 0);
        for s in &stages[..11] {
            if s.cpu_target_rpm < prev_cpu_rpm
                || s.gpu_target_rpm < prev_gpu_rpm
                || s.cpu_target_rpm > max_cpu
                || s.gpu_target_rpm > max_gpu
            {
                return Err(format!(
                    "Stage {} RPM ordering inconsistent ({}/{} vs max {max_cpu}/{max_gpu}).",
                    s.index, s.cpu_target_rpm, s.gpu_target_rpm
                ));
            }
            if s.cpu_rise_c < prev_cpu_rise || s.gpu_rise_c < prev_gpu_rise {
                return Err(format!(
                    "Stage {} rising temperature ordering inconsistent.",
                    s.index
                ));
            }
            prev_cpu_rpm = s.cpu_target_rpm;
            prev_gpu_rpm = s.gpu_target_rpm;
            prev_cpu_rise = s.cpu_rise_c;
            prev_gpu_rise = s.gpu_rise_c;
        }
        if stages[11].cpu_rise_c != DISABLED_TRIP_CELSIUS
            || stages[11].gpu_rise_c != DISABLED_TRIP_CELSIUS
        {
            return Err("Terminal stage 11 must use 127°C sentinel.".into());
        }
        Ok(FactoryFanTable {
            mode_name: format_wmi_mode_name(wmi_mode),
            wmi_mode,
            variant_bit,
            ec_mode_code: 0,
            ec_image_offset: QUANTA_TABLE_BASE as usize,
            stages,
            layout: NativeFanTableLayout::neo16s(),
        })
    }

    pub fn create_compass_table(
        wmi_mode: u8,
        override_stages: Option<&[CompassFanStage]>,
    ) -> Option<FactoryFanTable> {
        let slot = CompassFanReference::factory_slot_for_mode(wmi_mode)?;
        let src = match override_stages {
            Some(s) => s.to_vec(),
            None => CompassFanReference::load_table(slot).ok()?,
        };
        let stages = src
            .into_iter()
            .map(|s| FactoryFanStage {
                index: s.index,
                transition_counter_raw: s.transition_counter,
                cpu_rise_c: s.cpu_rise,
                cpu_fall_c: s.cpu_fall,
                gpu_rise_c: s.gpu_rise,
                gpu_fall_c: s.gpu_fall,
                cpu_target_rpm: s.cpu_target_rpm,
                gpu_target_rpm: s.gpu_target_rpm,
                filter_flag_raw: 0,
                raw_hex: String::new(),
            })
            .collect();
        Some(FactoryFanTable {
            mode_name: format_wmi_mode_name(wmi_mode),
            wmi_mode,
            variant_bit: 0,
            ec_mode_code: slot as i32,
            ec_image_offset: QUANTA_TABLE_BASE as usize,
            stages,
            layout: NativeFanTableLayout::compass(),
        })
    }
}

/// PHN16-73 Macan_ARX V1.28 EC 1.08 factory reference (20 tables @ 0x10160, 4 cooling groups).
#[derive(Debug, Default)]
pub struct MacanFanReference;

impl MacanFanReference {
    const SLOT_COUNT_PER_GROUP: usize = 5;
    const GROUP_COUNT: usize = 4;

    const FACTORY_RECORDS: [&'static str; 20] = [
        "00ff37003700000000000101053c203c26083408660102054136413609f609f60103ff463b453b0bea0bea0004ff4b4049400ed80ed80005ff50454f4412c012c00006ff7f4a5648157c157c0007ff7f7f7f5218ce18060008ff7f7f7f7f18ce18060009ff7f7f7f7f18ce1806000aff7f7f7f7f18ce1806000bff7f7f7f7f18ce180600",
        "00ff2d0037000000000001010533203a26073a073a010205382c3d36083408660103053b324239092e092e0104053e37443c09f609f6010505423a47410abe0abe0106ff463d4a430bea0bea0007ff4b414c460d480d480008ff7f454e490ed80ed80009ff7f7f7f4b10cc10cc000aff7f7f7f7f10cc10cc000bff7f7f7f7f18ce180600",
        "00ff2d003500000000000101053b203a2607080708010205402c3f34073a073a010305443a443908340866010405483f483e092e092e0105054b434c4309f609f60106054e474f470abe0abe0007057f4a7f4b0bea0bea0008057f7f7f7f0bea0bea0009ff7f7f7f7f0bea0bea000aff7f7f7f7f0bea0bea000bff7f7f7f7f18ce180600",
        "00ff2d003800000000000101053d203d2607080708010205422c4037073a073a010305473c443c083408660104057f41483f092e092e0105057f7f504309f609f60106057f7f7f470abe0abe0007ff7f7f7f7f0abe0abe0008ff7f7f7f7f0abe0abe0009ff7f7f7f7f0abe0abe000aff7f7f7f7f0abe0abe000bff7f7f7f7f18ce180600",
        "00ff2d003800000000000101053d203d2607080708010205422c4037073a073a010305473c443c083408660104057f41483f092e092e0105057f7f504309f609f60106057f7f7f470abe0abe0007ff7f7f7f7f0abe0abe0008ff7f7f7f7f0abe0abe0009ff7f7f7f7f0abe0abe000aff7f7f7f7f0abe0abe000bff7f7f7f7f18ce180600",
        "00ff37003700000000000101053c263c2607d007d001020541364136092e092e0103ff463b463b0b220b540004ff4b404b400e100e100005ff50455245122a122a0006ff7f4a554a151815180007ff7f7f7f4f190018060008ff7f7f7f7f190018060009ff7f7f7f7f19001806000aff7f7f7f7f19001806000bff7f7f7f7f1900180600",
        "00ff2e0037000000000001010533263a26073a073a010205382d3d3607d007d00103053b324039086608980104053e37433c092e092e010505423a463f09f60a280106ff463d4b420b220b540007ff4b414e450c800c800008ff7f45514a0e100e100009ff7f7f7f4d109a109a000aff7f7f7f7f109a109a000bff7f7f7f7f1900180600",
        "00ff36003500000000000101053b263a2606d606d601020540353f34073a073a010305443a443907d007d0010405483f483e086608980105054b434c43092e092e0106054e474f4709f60a280007057f4a524b0b220b540008057f7f7f4e0bb80bb80009ff7f7f7f7f0bb80bb8000aff7f7f7f7f0bb80bb8000bff7f7f7f7f1900180600",
        "00ff3c003c00000000000101054126412606d606d6010205463b463b073a073a0103054b404a4007d007d00104057f454e43086608980105057f7f5146092e092e0106057f7f7f4909f60a280007ff7f7f7f7f09f60a280008ff7f7f7f7f09f60a280009ff7f7f7f7f09f60a28000aff7f7f7f7f09f60a28000bff7f7f7f7f1900180600",
        "00ff3c003c00000000000101054126412606d606d6010205463b463b073a073a0103054b404a4007d007d00104057f454e43086608980105057f7f5146092e092e0106057f7f7f4909f60a280007ff7f7f7f7f09f60a280008ff7f7f7f7f09f60a280009ff7f7f7f7f09f60a28000aff7f7f7f7f09f60a28000bff7f7f7f7f1900180600",
        "00ff32002c00000000000101053c283029073007620102054037342d07e40816010305443d383108b608e801040548413c350ab40af00005ff4c4540390d700da20006ff7f49443d111c114e0007ff7f7f7f4113b013b00008ff7f7f7f7f13b013b00009ff7f7f7f7f13b013b0000aff7f7f7f7f13b013b0000bff7f7f7f7f13ec141e00",
        "00ff32002c00000000000101053c283029067206ae0102054037342d07300762010305443d383107e4081601040548413c3508b608e80105ff4c454039099c09d80106ff5049443d0ab40af00007ff7f4d48410bc20bfe0008ff7f7f56450d700da20009ff7f7f7f510f320f64000aff7f7f7f7f0f320f64000bff7f7f7f7f13ec141e00",
        "00ff32002c00000000000101053c28302905d2060e0102054037342d067206ae010305443d38310730076201040548413c3507e408160105ff4c45403908b608e80106ff7f49443d099c09d80007ff7f7f7f410ab40af00008ff7f7f7f7f0b680b7c0009ff7f7f7f7f0b680b7c000aff7f7f7f7f0b680b7c000bff7f7f7f7f13ec141e00",
        "00ff3c003000000000000101054032342d05d2060e010205443d3831067206ae01030548413c35073007620104057f45443907e408160105ff7f7f7f4108b608e80106ff7f7f7f7f08b608e80007ff7f7f7f7f08b608e80008ff7f7f7f7f08b608e80009ff7f7f7f7f08b608e8000aff7f7f7f7f08b608e8000bff7f7f7f7f13ec141e00",
        "00ff3c003000000000000101054032342d05d2060e010205443d3831067206ae01030548413c35073007620104057f45443907e408160105ff7f7f7f4108b608e80106ff7f7f7f7f08b608e80007ff7f7f7f7f08b608e80008ff7f7f7f7f08b608e80009ff7f7f7f7f08b608e8000aff7f7f7f7f08b608e8000bff7f7f7f7f13ec141e00",
        "00ff32002c00000000000101053c283029071207440102054037342d07da0802010305443d383108a208d401040548413c350abe0af00005ff4c4540390d660da20006ff7f49443d1112114e0007ff7f7f7f411360137e0008ff7f7f7f7f1360137e0009ff7f7f7f7f1360137e000aff7f7f7f7f1360137e000bff7f7f7f7f13ce140000",
        "00ff32002c00000000000101053c283029067206ae0102054037342d07120744010305443d383107da080201040548413c3508a208d40105ff4c45403909a609e20106ff5049443d0abe0af00007ff7f4d48410bea0c1c0008ff7f7f56450d660da20009ff7f7f7f510f280f6e000aff7f7f7f7f0f280f6e000bff7f7f7f7f13ce140000",
        "00ff32002c00000000000101053c28302905f006180102054037342d067206ae010305443d38310712074401040548413c3507da08020105ff4c45403908a208d40106ff7f49443d09a609e20007ff7f7f7f410abe0af00008ff7f7f7f7f0abe0af00009ff7f7f7f7f0abe0af0000aff7f7f7f7f0abe0af0000bff7f7f7f7f13ce140000",
        "00ff3c003000000000000101054032342d05f00618010205443d3831067206ae01030548413c35071207440104057f45443907da08020105ff7f7f484108a208d40106ff7f7f7f4509a609e20007ff7f7f7f7f09a609e20008ff7f7f7f7f09a609e20009ff7f7f7f7f09a609e2000aff7f7f7f7f09a609e2000bff7f7f7f7f13ce140000",
        "00ff3c003000000000000101054032342d05f00618010205443d3831067206ae01030548413c35071207440104057f45443907da08020105ff7f7f484108a208d40106ff7f7f7f4509a609e20007ff7f7f7f7f09a609e20008ff7f7f7f7f09a609e20009ff7f7f7f7f09a609e2000aff7f7f7f7f09a609e2000bff7f7f7f7f13ce140000",
    ];

    pub fn is_model(model: Option<&str>) -> bool {
        let Some(m) = model.map(str::trim) else {
            return false;
        };
        m.eq_ignore_ascii_case("Predator PHN16-73") || m.eq_ignore_ascii_case("PHN16-73")
    }

    pub fn matches(identity: Option<&FanReferenceIdentity>) -> bool {
        let Some(id) = identity else {
            return false;
        };
        Self::is_model(id.model.as_deref())
            && id
                .board_product
                .as_deref()
                .is_some_and(|b| b.trim().eq_ignore_ascii_case("Macan_ARX"))
            && id
                .bios_version
                .as_deref()
                .is_some_and(|b| b.trim().eq_ignore_ascii_case("V1.28"))
            && matches!(
                id.ec_version.as_deref().map(str::trim),
                Some("1.08" | "1.8")
            )
    }

    pub const fn decode_cooling_group(selector: u8) -> i32 {
        match selector & 7 {
            0 => 0,
            1 => 1,
            2 | 4 | 6 => 2,
            _ => 3,
        }
    }

    pub fn get_factory_table(wmi_mode: u8, group: i32) -> Option<FactoryFanTable> {
        let slot = QuantaFanSlotMapping::standard().slot_for_mode(wmi_mode)? as usize;
        if !(0..Self::GROUP_COUNT as i32).contains(&group) {
            return None;
        }
        let records =
            hex_decode(Self::FACTORY_RECORDS[(group as usize) * Self::SLOT_COUNT_PER_GROUP + slot])
                .ok()?;
        let mut table =
            FactoryFanReference::try_decode_live_xram_table(&records, wmi_mode, group, false)
                .ok()?;
        table.ec_mode_code = slot as i32;
        table.layout = NativeFanTableLayout::macan();
        Some(table)
    }

    pub fn matches_factory_records(loaded_slot: usize, records: &[u8]) -> bool {
        loaded_slot < Self::FACTORY_RECORDS.len()
            && hex_decode(Self::FACTORY_RECORDS[loaded_slot]).is_ok_and(|raw| raw == records)
    }
}

/// Decoded row from PHN16-71 ZGRJ EC 1.05 11x10 table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompassFanStage {
    pub index: usize,
    pub transition_counter: i32,
    pub cpu_rise: i32,
    pub cpu_fall: i32,
    pub gpu_rise: i32,
    pub gpu_fall: i32,
    pub cpu_target_rpm: i32,
    pub gpu_target_rpm: i32,
}

/// PHN16-71 ZGRJ EC 1.05 reference (11x10 independent, 5 tables @ 0x1017C).
#[derive(Debug, Default)]
pub struct CompassFanReference;

impl CompassFanReference {
    pub const RECORD_SIZE: usize = 10;
    pub const STAGE_COUNT: usize = 11;
    pub const TABLE_SIZE_BYTES: usize = Self::RECORD_SIZE * Self::STAGE_COUNT;
    pub const MAX_DEFENSIBLE_CPU_RPM: i32 = 6436;
    pub const MAX_DEFENSIBLE_GPU_RPM: i32 = 6100;

    const RAW_TABLES: [&'static str; 5] = [
        "00ff0f003a00000006d6010a37013d3506d606d6020a3c324038076c076c030a4037433b07d00802040a443b463e08ca08ca050a483f494109f609f606057f434c440a8c0abe07057f7f4f470bea0bea08ff7f7f7f4a0d160d4809ff7f7f7f7f0d160d480aff7f7f7f7f0d160d48",
        "00ff0f004000000006d6010a3701443b06d606d6020a3c32483f076c076c030a7f374b4307d00802040a7f7f4e4608ca08ca050a7f7f7f4909f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f6",
        "00ff0f003700000006d6010a2f013a3206d606d6020a332b3d35076c076c030a362f403807d00802040a3933433b08ca08ca050a3c36463e099209c406053f3949410a8c0a8c0705423c4c440bea0bea08ff453f4f470d160d4809ff7f42524a0ed80ed80aff7f7f7f4d11621194",
        "00ff0f003400000006d6010a2e01392f06d606d6020a342b3e3407d00802030a3a2e433909f609f6040a3f34483e0bea0bea050a433a4d430ed80ed80605473f7f4a1162119407057f437f7f17a217d408ff7f7f7f7f17a217d409ff7f7f7f7f17a217d40aff7f7f7f7f17a217d4",
        "00ff0f004000000006d6010a3701443b06d606d6020a3c32483f076c076c030a7f374b4307d00802040a7f7f4e4608ca08ca050a7f7f7f4909f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f6",
    ];

    pub fn matches(identity: Option<&FanReferenceIdentity>) -> bool {
        let Some(id) = identity else {
            return false;
        };
        let Some(model) = id.model.as_deref().map(str::trim) else {
            return false;
        };
        let model_ok = model.eq_ignore_ascii_case("Predator PHN16-71")
            || model.eq_ignore_ascii_case("PHN16-71");
        let ec_ok = matches!(
            id.ec_version.as_deref().map(str::trim),
            Some("1.05" | "1.5")
        );
        model_ok && ec_ok
    }

    pub const fn factory_slot_for_mode(wmi_mode: u8) -> Option<usize> {
        match QuantaFanSlotMapping::balanced_first().slot_for_mode(wmi_mode) {
            Some(s) => Some(s as usize),
            None => None,
        }
    }

    pub fn load_table(slot: usize) -> Result<Vec<CompassFanStage>, String> {
        let hex = Self::RAW_TABLES
            .get(slot)
            .ok_or_else(|| format!("invalid ZGRJ slot {slot}"))?;
        let raw = hex_decode(hex)?;
        Self::try_decode_table(&raw)
    }

    pub fn try_decode_table(source: &[u8]) -> Result<Vec<CompassFanStage>, String> {
        if source.len() != Self::TABLE_SIZE_BYTES {
            return Err(format!(
                "Expected {} bytes for eleven 10-byte ZGRJ stages, got {}.",
                Self::TABLE_SIZE_BYTES,
                source.len()
            ));
        }
        let mut decoded = Vec::with_capacity(Self::STAGE_COUNT);
        for index in 0..Self::STAGE_COUNT {
            let row = &source[index * Self::RECORD_SIZE..(index + 1) * Self::RECORD_SIZE];
            if row[0] != index as u8 || row[2] > 127 || row[3] > 127 || row[4] > 127 || row[5] > 127
            {
                return Err(format!("Invalid ZGRJ stage {index}."));
            }
            decoded.push(CompassFanStage {
                index,
                transition_counter: row[1] as i32,
                cpu_rise: row[2] as i32,
                cpu_fall: row[3] as i32,
                gpu_rise: row[4] as i32,
                gpu_fall: row[5] as i32,
                cpu_target_rpm: u16::from_be_bytes([row[6], row[7]]) as i32,
                gpu_target_rpm: u16::from_be_bytes([row[8], row[9]]) as i32,
            });
        }
        Ok(decoded)
    }

    pub fn try_decode_snapshot(snapshot132: &[u8]) -> Result<Vec<CompassFanStage>, String> {
        if snapshot132.len() != SNAPSHOT_SIZE_BYTES {
            return Err(format!(
                "Expected {SNAPSHOT_SIZE_BYTES}-byte ZGRJ snapshot, got {}.",
                snapshot132.len()
            ));
        }
        Self::try_decode_table(&snapshot132[..Self::TABLE_SIZE_BYTES])
    }

    pub fn get_rising_curve(slot: usize, gpu: bool) -> (Vec<i32>, Vec<i32>, i32) {
        let Ok(stages) = Self::load_table(slot) else {
            return (Vec::new(), Vec::new(), 0);
        };
        let mut temps = Vec::with_capacity(stages.len().saturating_sub(1));
        let mut targets = Vec::with_capacity(stages.len().saturating_sub(1));
        for i in 0..stages.len().saturating_sub(1) {
            let threshold = if gpu {
                stages[i].gpu_rise
            } else {
                stages[i].cpu_rise
            };
            if threshold >= DISABLED_TRIP_CELSIUS {
                break;
            }
            temps.push(threshold);
            targets.push(if gpu {
                stages[i + 1].gpu_target_rpm
            } else {
                stages[i + 1].cpu_target_rpm
            });
        }
        let lead_in = stages.first().map_or(0, |s| {
            if gpu {
                s.gpu_target_rpm
            } else {
                s.cpu_target_rpm
            }
        });
        (temps, targets, lead_in)
    }
}

/// Discovery_RTX / EQS_RTX ZGRB-E EC 1.06 reference (12x10 coupled, 20 ROM slots @ 0x1017C).
#[derive(Debug, Default)]
pub struct DiscoveryFanReference;

impl DiscoveryFanReference {
    pub const RECORD_SIZE: usize = 10;
    pub const STAGE_COUNT: usize = 12;
    pub const TABLE_SIZE_BYTES: usize = Self::RECORD_SIZE * Self::STAGE_COUNT;
    pub const MAX_CPU_RPM: i32 = 5900;
    pub const MAX_GPU_RPM: i32 = 6100;

    const SLOT_TO_TABLE: [usize; 20] = [
        0, 1, 2, 3, 1, 4, 5, 6, 7, 5, 8, 9, 10, 11, 9, 12, 13, 14, 15, 13,
    ];
    const ROM_TABLES: [&'static str; 16] = [
        "00ff31003100000000000105362c362c06d606d602053b313b31076c076c030540364036080208020405453b453b0898089805ff4a404a4009c409c406ff4f454f450a5a0a8c07ff7f4a544a0b860b8608ff7f7f7f4f0ce40ce409ff7f7f7f7f0ce40ce40aff7f7f7f7f0ce40ce40bff7f7f7f7f0ce40ce4",
        "00ff3c003b000000000001054236413506d606d60205483c473b076c076c03057f424d410802080204057f7f53470898089805ff7f7f7f4d09c409c406ff7f7f7f7f09c409c407ff7f7f7f7f09c409c408ff7f7f7f7f09c409c409ff7f7f7f7f09c409c40aff7f7f7f7f09c409c40bff7f7f7f7f09c409c4",
        "00ff2d002c000000000001053128302706d606d60205352c342b076c076c03053930382f0802080204053d343c330898089805ff4138403709c409c406ff453c443b0a5a0a8c07ff4940483f0b860b8608ff4d444c430ce40ce409ff7f4850470e420e740aff7f7f534b10cc10cc0bff7f7f7f4e122a128e",
        "00ff32003300000000000105372d382e0802080202053c323d330898089803054137423809c409c40405463c473d0b860b8605ff4b414c420e420e7406ff50465147122a128e07ff7f4b7f4c170c17d408ff7f7f7f7f170c17d409ff7f7f7f7f170c17d40aff7f7f7f7f170c17d40bff7f7f7f7f170c17d4",
        "00ff370033000000000001053c32382e06d606d6020541373d33076c076c0305463c42380802080204054b41473d0898089805ff50464c4209c409c406ff554b51470a5a0a8c07ff7f50564c0b860b8608ff7f7f7f510ce40ce409ff7f7f7f7f0ce40ce40aff7f7f7f7f0ce40ce40bff7f7f7f7f0ce40ce4",
        "00ff41003d000000000001054939433706d606d602055141493d076c073a03057f494f430802080204057f7f55490898089805ff7f7f7f4f09c409c406ff7f7f7f7f09c409c407ff7f7f7f7f09c409c408ff7f7f7f7f09c409c409ff7f7f7f7f09c409c40aff7f7f7f7f09c409c40bff7f7f7f7f09c409c4",
        "00ff3400380000000000010538303b3506d606d602053c343e38076c076c03054038413b080208020405443c443e0898089805ff4840474109c409c406ff4c444a440a5a0a8c07ff50484d470b860b8608ff544c504a0ce40ce409ff7f50534d0e420e740aff7f7f565010cc10cc0bff7f7f7f53122a128e",
        "00ff3c0032000000000001054137382c080208020205463c3e320898089803054b41443809c409c4040550464a3e0b860b8605ff554b50440e420e7406ff5a50564a122a128e07ff7f557f50170c17d408ff7f7f7f7f170c17d409ff7f7f7f7f170c17d40aff7f7f7f7f170c17d40bff7f7f7f7f170c17d4",
        "00ff2f003000000000000105342a352b06d606d60205392f3a30079e076c03053e343f350802083404054339443a08ca08ca05ff483e493f09f609f606ff4d434e440a8c0a8c07ff7f4853490bb80bb808ff7f7f7f4e0d160ce409ff7f7f7f7f0d160ce40aff7f7f7f7f0d160ce40bff7f7f7f7f0d160ce4",
        "00ff38003b000000000001053e32413506d606d602054438473b079e076c03057f3e4d410802083404057f7f534708ca08ca05ff7f7f7f4d09f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f60bff7f7f7f7f09f609f6",
        "00ff2b002c000000000001052f26302706d606d60205332a342b079e076c0305372e382f0802083404053b323c3308ca08ca05ff3f36403709f609f606ff433a443b0a8c0a8c07ff473e483f0bb80bb808ff4b424c430d160ce409ff7f4650470e740e740aff7f7f534b109a109a0bff7f7f7f4e12c012c0",
        "00ff32003700000000000105372d3c320802083402053c32413708ca08ca03054137463c09f609f60405463c4b410bb80bb805ff4b4150460e740e7406ff5046554b12c012c007ff7f4b7f50170c17d408ff7f7f7f7f170c17d409ff7f7f7f7f170c17d40aff7f7f7f7f170c17d40bff7f7f7f7f170c17d4",
        "00ff390030000000000001053e34352b06d606d6020543393a30079e076c0305483e3f350802083404054d43443a08ca08ca05ff5248493f09f609f606ff574d4e440a8c0a8c07ff7f5253490bb80bb808ff7f7f7f4e0d160ce409ff7f7f7f7f0d160ce40aff7f7f7f7f0d160ce40bff7f7f7f7f0d160ce4",
        "00ff3e00390000000000010548343f3306d606d60205523e4539079e076c03057f484b3f0802083404057f7f514508ca08ca05ff7f7f7f4b09f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f60bff7f7f7f7f09f609f6",
        "00ff370032000000000001053b33352f06d606d602053f373832079e076c0305433b3b35080208340405473f3e3808ca08ca05ff4b43413b09f609f606ff4f47443e0a8c0a8c07ff534b47410bb80bb808ff574f4a440d160ce409ff7f534d470e740e740aff7f7f504a109a109a0bff7f7f7f4d12c012c0",
        "00ff3c00350000000000010541373a30080208340205463c3f3508ca08ca03054b41443a09f609f604055046493f0bb80bb805ff554b4e440e740e7406ff5a50534912c012c007ff7f557f4e170c17d408ff7f7f7f7f170c17d409ff7f7f7f7f170c17d40aff7f7f7f7f170c17d40bff7f7f7f7f170c17d4",
    ];

    fn is_exact_model(value: Option<&str>, model_id: &str) -> bool {
        let Some(m) = value.map(str::trim) else {
            return false;
        };
        let full = format!("Predator {model_id}");
        m.eq_ignore_ascii_case(&full) || m.eq_ignore_ascii_case(model_id)
    }

    pub fn matches(identity: Option<&FanReferenceIdentity>) -> bool {
        let Some(id) = identity else {
            return false;
        };
        if !matches!(
            id.ec_version.as_deref().map(str::trim),
            Some("1.06" | "1.6")
        ) {
            return false;
        }
        (Self::is_exact_model(id.model.as_deref(), "PH16-71")
            && id
                .board_product
                .as_deref()
                .is_some_and(|b| b.trim().eq_ignore_ascii_case("Discovery_RTX")))
            || (Self::is_exact_model(id.model.as_deref(), "PH18-71")
                && id
                    .board_product
                    .as_deref()
                    .is_some_and(|b| b.trim().eq_ignore_ascii_case("EQS_RTX")))
    }

    pub fn get_raw_slot(slot: usize) -> Option<Vec<u8>> {
        let idx = *Self::SLOT_TO_TABLE.get(slot)?;
        hex_decode(Self::ROM_TABLES[idx]).ok()
    }

    pub fn get_factory_table(wmi_mode: u8, group: i32) -> Option<FactoryFanTable> {
        let fanm = QuantaFanSlotMapping::balanced_first().slot_for_mode(wmi_mode)? as usize;
        if !(0..=3).contains(&group) {
            return None;
        }
        let slot = (group as usize) * 5 + fanm;
        let raw = Self::get_raw_slot(slot)?;
        let stages = NativeFanTableBinaryCodec::decode_stages(
            &raw,
            Self::STAGE_COUNT,
            Self::RECORD_SIZE,
            false,
            true,
        );
        Some(FactoryFanTable {
            mode_name: format_wmi_mode_name(wmi_mode),
            wmi_mode,
            variant_bit: group,
            ec_mode_code: fanm as i32,
            ec_image_offset: 0x1017C + slot * Self::TABLE_SIZE_BYTES,
            stages,
            layout: NativeFanTableLayout::discovery(),
        })
    }

    /// Encodes uniform Software targets (`DiscoveryFanReference.BuildSoftwareTargets`).
    pub fn build_software_targets(
        factory: &FactoryFanTable,
        cpu_rpm: i32,
        gpu_rpm: i32,
    ) -> Result<Vec<u8>, String> {
        if factory.layout != NativeFanTableLayout::discovery() {
            return Err("Expected Discovery table.".into());
        }
        let slot = usize::try_from(factory.variant_bit * 5 + factory.ec_mode_code)
            .map_err(|_| "Invalid Discovery slot.".to_string())?;
        let mut bytes = Self::get_raw_slot(slot).ok_or("Invalid Discovery slot.")?;
        let cpu = (cpu_rpm.clamp(0, Self::MAX_CPU_RPM) as u16).to_be_bytes();
        let gpu = (gpu_rpm.clamp(0, Self::MAX_GPU_RPM) as u16).to_be_bytes();
        for stage in 0..Self::STAGE_COUNT {
            let off = stage * Self::RECORD_SIZE;
            bytes[off + 6..off + 8].copy_from_slice(&cpu);
            bytes[off + 8..off + 10].copy_from_slice(&gpu);
        }
        Ok(bytes)
    }

    pub fn matches_factory(mode: u8, fanm: u8, loaded_slot: u8, snapshot: &[u8]) -> bool {
        if loaded_slot >= 20
            || QuantaFanSlotMapping::balanced_first().slot_for_mode(mode) != Some(fanm)
            || loaded_slot % 5 != fanm
            || snapshot.len() != SNAPSHOT_SIZE_BYTES
        {
            return false;
        }
        Self::get_raw_slot(loaded_slot as usize)
            .is_some_and(|raw| snapshot[..Self::TABLE_SIZE_BYTES] == raw[..])
    }

    pub fn is_valid_candidate(bytes: &[u8]) -> bool {
        if bytes.len() != Self::TABLE_SIZE_BYTES {
            return false;
        }
        for i in 0..Self::STAGE_COUNT {
            let row = &bytes[i * Self::RECORD_SIZE..(i + 1) * Self::RECORD_SIZE];
            let cpu_rpm = u16::from_be_bytes([row[6], row[7]]) as i32;
            let gpu_rpm = u16::from_be_bytes([row[8], row[9]]) as i32;
            if row[0] != i as u8
                || row[1] == 0
                || row[2] > 127
                || row[3] > row[2]
                || row[4] > 127
                || row[5] > row[4]
                || cpu_rpm > Self::MAX_CPU_RPM
                || gpu_rpm > Self::MAX_GPU_RPM
                || (i == Self::STAGE_COUNT - 1 && (row[2] != 127 || row[4] != 127))
            {
                return false;
            }
        }
        true
    }

    pub fn try_compile(stages: &[NativeEcStageConfig]) -> Result<Vec<u8>, String> {
        if stages.len() != Self::STAGE_COUNT {
            return Err(format!(
                "Discovery firmware requires twelve ten-byte records (received {}).",
                stages.len()
            ));
        }
        let mut out = vec![0u8; Self::TABLE_SIZE_BYTES];
        for (i, s) in stages.iter().enumerate() {
            if s.cpu_fall_c > s.cpu_rise_c || s.gpu_fall_c > s.gpu_rise_c {
                return Err(format!(
                    "Invalid Discovery fan stage {i}: fall temperature must not exceed rise."
                ));
            }
            if !(1..=255).contains(&s.transition_counter)
                || !(0..=127).contains(&s.cpu_rise_c)
                || !(0..=127).contains(&s.cpu_fall_c)
                || !(0..=127).contains(&s.gpu_rise_c)
                || !(0..=127).contains(&s.gpu_fall_c)
                || !(0..=Self::MAX_CPU_RPM).contains(&s.cpu_target_rpm)
                || !(0..=Self::MAX_GPU_RPM).contains(&s.gpu_target_rpm)
                || (i == Self::STAGE_COUNT - 1 && (s.cpu_rise_c != 127 || s.gpu_rise_c != 127))
            {
                return Err(format!("Invalid Discovery fan stage {i}."));
            }
            let row = &mut out[i * Self::RECORD_SIZE..(i + 1) * Self::RECORD_SIZE];
            row[0] = i as u8;
            row[1] = s.transition_counter as u8;
            row[2] = s.cpu_rise_c as u8;
            row[3] = s.cpu_fall_c as u8;
            row[4] = s.gpu_rise_c as u8;
            row[5] = s.gpu_fall_c as u8;
            row[6..8].copy_from_slice(&(s.cpu_target_rpm as u16).to_be_bytes());
            row[8..10].copy_from_slice(&(s.gpu_target_rpm as u16).to_be_bytes());
        }
        Ok(out)
    }
}

/// Decoded 11x11 ZPC/ZPD table wrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcFanTable {
    pub stages: Vec<FactoryFanStage>,
}

impl ZpcFanTable {
    pub fn cpu_custom_ceiling_rpm(&self) -> i32 {
        self.stages.last().map_or(0, |s| s.cpu_target_rpm)
    }

    pub fn gpu_custom_ceiling_rpm(&self) -> i32 {
        self.stages.last().map_or(0, |s| s.gpu_target_rpm)
    }

    pub fn get_rising_curve(&self, gpu: bool) -> (Vec<i32>, Vec<i32>, i32) {
        NativeFanTableBinaryCodec::build_rising_curve(&self.stages, gpu)
    }

    pub fn to_factory_fan_table(
        &self,
        wmi_mode: u8,
        variant_bit: i32,
        fanm: u8,
    ) -> FactoryFanTable {
        let slot = fanm as usize + (variant_bit.max(0) as usize) * 5;
        FactoryFanTable {
            mode_name: format_wmi_mode_name(wmi_mode),
            wmi_mode,
            variant_bit,
            ec_mode_code: fanm as i32,
            ec_image_offset: 0x10148 + slot * ZpcFanReference::TABLE_SIZE_BYTES,
            stages: self.stages.clone(),
            layout: NativeFanTableLayout::emira(),
        }
    }
}

/// PH16-73 Emira_ARX ZPC EC 1.05 factory reference (11x11 independent, 10 slots @ 0x10148).
#[derive(Debug, Default)]
pub struct ZpcFanReference;

impl ZpcFanReference {
    pub const RECORD_SIZE: usize = 11;
    pub const STAGE_COUNT: usize = 11;
    pub const TABLE_SIZE_BYTES: usize = Self::RECORD_SIZE * Self::STAGE_COUNT;
    pub const VERIFIED_TERMINAL_CPU_RPM: i32 = 6000;
    pub const VERIFIED_TERMINAL_GPU_RPM: i32 = 6100;

    const SLOT_TO_DISTINCT: [usize; 10] = [0, 1, 2, 3, 3, 0, 4, 2, 3, 3];
    const DISTINCT_TABLES: [&'static str; 5] = [
        "00ff37003700000000000101053c263c26083408340102054136413609c409c40103ff463b463b0c1c0c1c0004ff4b404b400f0a0f0a0005ff50454e45132413240006ff7f4a524a157c157c0007ff7f7f7f4d177017d40008ff7f7f7f7f177017d40009ff7f7f7f7f177017d4000aff7f7f7f7f177017d400",
        "00ff2e0037000000000001010533263a26079e079e010205382d3d36083408340103053b32403908fc08fc0104053e37433c09c409c4010505423a463f0af00af00106ff463d4b420c1c0c1c0007ff4b414e450d7a0d7a0008ff7f457f4a0f0a0f0a0009ff7f7f7f7f0f0a0f0a000aff7f7f7f7f177017d400",
        "00ff2d0035000000000001010534263a26070807080102053f2c3f34079e079e0103054433443908340834010405483e483e08fc08fc0105054b434c4309c409c4010605504756470af00af00007057f4a7f4b0c1c0c1c0008ff7f7f7f7f0c1c0c1c0009ff7f7f7f7f0c1c0c1c000aff7f7f7f7f177017d400",
        "00ff3c0037000000000001010541263c2607080708010205463b4136079e079e0103054b40463b083408340104057f454a3f08fc08fc0105057f7f504409c409c40106057f7f7f490af00af00007ff7f7f7f7f0af00af00008ff7f7f7f7f0af00af00009ff7f7f7f7f0af00af0000aff7f7f7f7f177017d400",
        "00ff2e0037000000000001010533263a26079e079e010205382d3d36083408340103053b32403908fc08fc0104053e37433c09c409c4010505423a463f0af00af00106ff463d4b420c1c0c1c0007ff4b414e450d7a0d7a0008ff7f45554a0f0a0f0a0009ff7f7f7f4d10fe10fe000aff7f7f7f7f177017d400",
    ];

    pub fn is_model(model: Option<&str>) -> bool {
        let Some(m) = model.map(str::trim) else {
            return false;
        };
        m.eq_ignore_ascii_case("Predator PH16-73") || m.eq_ignore_ascii_case("PH16-73")
    }

    pub fn matches(identity: Option<&FanReferenceIdentity>) -> bool {
        let Some(id) = identity else {
            return false;
        };
        Self::is_model(id.model.as_deref())
            && matches!(
                id.ec_version.as_deref().map(str::trim),
                Some("1.05" | "1.5")
            )
    }

    pub fn matches_cached_boost(identity: &FanReferenceIdentity) -> bool {
        Self::matches(Some(identity))
            && identity
                .board_product
                .as_deref()
                .is_some_and(|b| b.trim().eq_ignore_ascii_case("Emira_ARX"))
            && identity
                .bios_version
                .as_deref()
                .is_some_and(|b| b.trim().trim_start_matches(['V', 'v']) == "1.53")
    }

    /// Only Turbo (`0x05` -> `FANM 0`) is live-verified on PH16-73.
    pub const fn try_get_verified_fanm_for_wmi_mode(wmi_mode: u8) -> Option<u8> {
        if wmi_mode == 0x05 { Some(0) } else { None }
    }

    pub fn get_factory_table(fanm: u8, variant_bit: i32) -> Option<ZpcFanTable> {
        if fanm > 4 || !(0..=1).contains(&variant_bit) {
            return None;
        }
        let slot = fanm as usize + (variant_bit as usize) * 5;
        let bytes = hex_decode(Self::DISTINCT_TABLES[Self::SLOT_TO_DISTINCT[slot]]).ok()?;
        Self::decode_table(&bytes).ok()
    }

    pub fn decode_table(source: &[u8]) -> Result<ZpcFanTable, String> {
        if source.len() != Self::TABLE_SIZE_BYTES
            && (source.len() != SNAPSHOT_SIZE_BYTES
                || source[Self::TABLE_SIZE_BYTES..].iter().any(|&b| b != 0))
        {
            return Err(
                "Expected 121 ZPC record bytes, optionally followed by 11 zero bytes.".into(),
            );
        }
        let stages = NativeFanTableBinaryCodec::decode_stages(
            source,
            Self::STAGE_COUNT,
            Self::RECORD_SIZE,
            true,
            true,
        );
        for index in 0..Self::STAGE_COUNT {
            let row = &source[index * Self::RECORD_SIZE..(index + 1) * Self::RECORD_SIZE];
            if row[0] != index as u8 || row[2..6].iter().any(|&b| b >= 128) || row[10] > 1 {
                return Err(format!("Invalid ZPC stage {index}."));
            }
        }
        Ok(ZpcFanTable { stages })
    }
}

/// PH18-73 Vantage_ARX V1.54 ZPD EC 1.09 reference (11x11 independent, 5000 RPM ceiling).
#[derive(Debug, Default)]
pub struct ZpdFanReference;

impl ZpdFanReference {
    pub const MAXIMUM_RPM: i32 = 5000;

    const SLOT_TO_DISTINCT: [usize; 10] = [0, 1, 2, 3, 3, 0, 1, 4, 5, 5];
    const DISTINCT_TABLES: [&'static str; 6] = [
        "00ff300037000000000001010539263c2606720672010205422f4136089808980103ff4838463b0a8c0abe0004ff4e414b400d160d160005ff55477f4510cc10cc0006ff7f4d7f7f138813880007ff7f7f7f7f138813880008ff7f7f7f7f138813880009ff7f7f7f7f13881388000aff7f7f7f7f1388138800",
        "00ff2e003600000000000101053326392605dc05dc010205382d3c35067206720103053b323f38070807080104053e37423b08020802010505423a453e089808980106ff463d4841096009920007ff4b414b440a8c0abe0008ff50457f470bb80bb80009ff7f4a7f7f0d160d16000aff7f7f7f7f1388138800",
        "00ff360035000000000001010a392638260546057801020a3c353b3405dc05dc01030a3f383e370672067201040a433b423a0708070801050a473e463d080208020106054c424b410898089800070551465045096009920008ff7f4b7f4a0a8c0abe0009ff7f7f7f7f0a8c0abe000aff7f7f7f7f1388138800",
        "00ff3a0037000000000001010540263c260546057801020547393f3605dc05dc0103054f3f423b067206720104055846463e070807080105057f4e4a41079e079e0106057f7f7f45089808980107ff7f7f7f7f089808980008ff7f7f7f7f089808980009ff7f7f7f7f08980898000aff7f7f7f7f1388138800",
        "00ff360035000000000001010a392638260546057801020a3c353b3405dc05dc01030a3f383e370672067201040a433b423a0708070801050a473e463d080208020106054c424b410898089800070551465045096009920008ff7f4b564a0a8c0abe0009ff7f7f7f4f0bb80bb8000aff7f7f7f7f1388138800",
        "00ff3a0037000000000001010540263c260546057801020547393f3605dc05dc0103054f3f423b067206720104055846463e070807080105057f4e4a41079e079e0106057f7f5645089808980007ff7f7f7f490a8c0abe0008ff7f7f7f7f0a8c0abe0009ff7f7f7f7f0a8c0abe000aff7f7f7f7f1388138800",
    ];

    pub fn is_model(model: Option<&str>) -> bool {
        let Some(m) = model.map(str::trim) else {
            return false;
        };
        m.eq_ignore_ascii_case("Predator PH18-73") || m.eq_ignore_ascii_case("PH18-73")
    }

    pub fn matches(identity: Option<&FanReferenceIdentity>) -> bool {
        let Some(id) = identity else {
            return false;
        };
        id.ec_version.as_deref() == Some("1.09")
            && Self::is_model(id.model.as_deref())
            && id
                .board_product
                .as_deref()
                .is_some_and(|b| b.trim().eq_ignore_ascii_case("Vantage_ARX"))
            && id
                .bios_version
                .as_deref()
                .is_some_and(|b| b.trim().trim_start_matches(['V', 'v']) == "1.54")
    }

    pub fn get_factory_table(fanm: u8, variant_bit: i32) -> Option<ZpcFanTable> {
        if fanm > 4 || !(0..=1).contains(&variant_bit) {
            return None;
        }
        let slot = fanm as usize + (variant_bit as usize) * 5;
        let bytes = hex_decode(Self::DISTINCT_TABLES[Self::SLOT_TO_DISTINCT[slot]]).ok()?;
        ZpcFanReference::decode_table(&bytes).ok()
    }
}

/// PH16-72 eTron_RTX V1.11 ZGWB-E EC 1.05 read-only ROM reference (20 slots @ 0x1013C).
#[derive(Debug, Default)]
pub struct EtronFanReference;

impl EtronFanReference {
    pub const STAGE_COUNT: usize = 12;
    pub const RECORD_SIZE: usize = 10;
    pub const TABLE_LENGTH: usize = Self::STAGE_COUNT * Self::RECORD_SIZE;
    pub const MAX_CPU_RPM: i32 = 5810;
    pub const MAX_GPU_RPM: i32 = 5950;
    const SLOT_INDICES: [usize; 20] = [0, 1, 2, 3, 1, 4, 1, 2, 5, 1, 6, 7, 8, 9, 7, 6, 7, 8, 10, 7];
    const TABLES: [&'static str; 11] = [
        "00ff32002c00000000000105442d2f290708070802054733322d0794079403054a4535300848084804054d4838330910091005ff504b3b360a500a5006ff7f4e3e390adc0adc07ff7f7f7f3c0bfe0bfe08ff7f7f7f7f0bfe0bfe09ff7f7f7f7f0bfe0bfe0aff7f7f7f7f0bfe0bfe0bff7f7f7f7f16b21716",
        "00ff370039000000000001053c323c3707080708020540383f3a079407940305443d423d0848084804057f4145400910091005ff7f7f7f430a500a5006ff7f7f7f7f0a500a5007ff7f7f7f7f0a500a5008ff7f7f7f7f0a500a5009ff7f7f7f7f0a500a500aff7f7f7f7f0a500a500bff7f7f7f7f16b21716",
        "00ff32003400000000000105362d372f0708070802053a333a350794079403053e373d38084808480405423b403b0910091005ff463f433e0a500a5006ff4a4346410adc0adc07ff4d4749440bfe0bfe08ff7f4b4c470d660d6609ff7f7f7f4a0f000f000aff7f7f7f7f0f000f000bff7f7f7f7f16b21716",
        "00ff340034000000000001053830372f0848084802053c353a3509100910030540393d380a500a500405443d403b0bfe0bfe05ff4841433e0f000f0006ff4c4546411306130607ff7f4964441554155408ff7f7f7f6216b2171609ff7f7f7f7f16b217160aff7f7f7f7f16b217160bff7f7f7f7f16b21716",
        "00ff32003200000000000105442d352f070807080205473338330794079403054a453b360848084804054d483e390910091005ff504b413c0a500a5006ff7f4e443f0adc0adc07ff7f7f7f420bfe0bfe08ff7f7f7f7f0bfe0bfe09ff7f7f7f7f0bfe0bfe0aff7f7f7f7f0bfe0bfe0bff7f7f7f7f16b21716",
        "00ff370034000000000001053c32372f08480848020541383a35091009100305463d3d380a500a5004054a42403b0bfe0bfe05ff4e47433e0f000f0006ff524b46411306130607ff7f4f7f4416b2171608ff7f7f7f7f16b2171609ff7f7f7f7f16b217160aff7f7f7f7f16b217160bff7f7f7f7f16b21716",
        "00ff32003200000000000105462d352f06fe06fe0205493338330794079403054c453b36083e083e04054f483e390906090605ff524b413c0a3c0a3c06ff7f4e443f0b040b0407ff7f7f7f420c260c2608ff7f7f7f7f0c260c2609ff7f7f7f7f0c260c260aff7f7f7f7f0c260c260bff7f7f7f7f16b2173e",
        "00ff390039000000000001053e343c3706fe06fe0205423a3f3a079407940305463f423d083e083e04057f4345400906090605ff7f7f7f430a3c0a3c06ff7f7f7f7f0a3c0a3c07ff7f7f7f7f0a3c0a3c08ff7f7f7f7f0a3c0a3c09ff7f7f7f7f0a3c0a3c0aff7f7f7f7f0a3c0a3c0bff7f7f7f7f16b2173e",
        "00ff32003400000000000105362d372f06fe06fe02053a333a350794079403053e373d38083e083e0405423b403b0906090605ff463f433e0a3c0a3c06ff4a4346410b040b0407ff4d4749440c260c2608ff7f4b4c470d700d8409ff7f7f7f4a0f0a0f0a0aff7f7f7f7f0f0a0f0a0bff7f7f7f7f16b2173e",
        "00ff3a0034000000000001053f35372f083e083e0205443b3a3509060906030549403d380a3c0a3c04054e45403b0c260c2605ff524a433e0f0a0f0a06ff564f46411324132407ff7f5364441536153608ff7f7f7f6216b2171609ff7f7f7f7f16b217160aff7f7f7f7f16b217160bff7f7f7f7f16b2173e",
        "00ff3a0034000000000001053f35372f083e083e0205443b3a3509060906030549403d380a3c0a3c04054e45403b0c260c2605ff524a433e0f0a0f0a06ff564f46411324132407ff7f537f4416b2173e08ff7f7f7f7f16b2173e09ff7f7f7f7f16b2173e0aff7f7f7f7f16b2173e0bff7f7f7f7f16b2173e",
    ];

    pub fn matches(identity: Option<&FanReferenceIdentity>) -> bool {
        let Some(id) = identity else {
            return false;
        };
        let model_ok = id.model.as_deref().map(str::trim).is_some_and(|m| {
            m.eq_ignore_ascii_case("Predator PH16-72") || m.eq_ignore_ascii_case("PH16-72")
        });
        model_ok
            && id
                .board_product
                .as_deref()
                .is_some_and(|b| b.trim().eq_ignore_ascii_case("eTron_RTX"))
            && id
                .bios_version
                .as_deref()
                .is_some_and(|b| b.trim().eq_ignore_ascii_case("V1.11"))
            && matches!(
                id.ec_version.as_deref().map(str::trim),
                Some("1.05" | "1.5")
            )
    }

    pub fn get_factory_table(wmi_mode: u8, group: i32) -> Option<FactoryFanTable> {
        if !(0..=3).contains(&group) {
            return None;
        }
        let fanm = QuantaFanSlotMapping::balanced_first().slot_for_mode(wmi_mode)? as usize;
        let slot = (group as usize) * 5 + fanm;
        let raw = hex_decode(Self::TABLES[Self::SLOT_INDICES[slot]]).ok()?;
        let stages = NativeFanTableBinaryCodec::decode_stages(&raw, 12, 10, false, true);
        Some(FactoryFanTable {
            mode_name: format_wmi_mode_name(wmi_mode),
            wmi_mode,
            variant_bit: group,
            ec_mode_code: fanm as i32,
            ec_image_offset: 0x1013C + slot * Self::TABLE_LENGTH,
            stages,
            layout: NativeFanTableLayout::etron(),
        })
    }

    pub fn matches_factory(wmi_mode: u8, group: i32, fanm: u8, slot: u8, bytes: &[u8]) -> bool {
        if !(0..=3).contains(&group) {
            return false;
        }
        let Some(expected) = QuantaFanSlotMapping::balanced_first().slot_for_mode(wmi_mode) else {
            return false;
        };
        expected == fanm
            && slot == (group as u8) * 5 + fanm
            && hex_decode(Self::TABLES[Self::SLOT_INDICES[slot as usize]])
                .is_ok_and(|raw| raw == bytes)
    }

    pub fn get_raw_slot(slot: usize) -> Option<Vec<u8>> {
        let &table_idx = Self::SLOT_INDICES.get(slot)?;
        hex_decode(Self::TABLES[table_idx]).ok()
    }

    pub fn is_valid_candidate(bytes: &[u8]) -> bool {
        if bytes.len() != Self::TABLE_LENGTH {
            return false;
        }
        for i in 0..Self::STAGE_COUNT {
            let row = &bytes[i * Self::RECORD_SIZE..(i + 1) * Self::RECORD_SIZE];
            let cpu_rpm = u16::from_be_bytes([row[6], row[7]]) as i32;
            let gpu_rpm = u16::from_be_bytes([row[8], row[9]]) as i32;
            if row[0] != i as u8
                || row[1] == 0
                || row[2] > 127
                || row[3] > row[2]
                || row[4] > 127
                || row[5] > row[4]
                || cpu_rpm > Self::MAX_CPU_RPM
                || gpu_rpm > Self::MAX_GPU_RPM
                || (i == Self::STAGE_COUNT - 1 && (row[2] != 127 || row[4] != 127))
            {
                return false;
            }
        }
        true
    }

    pub fn try_compile(stages: &[NativeEcStageConfig]) -> Result<Vec<u8>, String> {
        if stages.len() != Self::STAGE_COUNT {
            return Err(format!(
                "Etron ZGWB-E firmware requires twelve ten-byte records (received {}).",
                stages.len()
            ));
        }
        let mut out = vec![0u8; Self::TABLE_LENGTH];
        for (i, s) in stages.iter().enumerate() {
            if s.cpu_fall_c > s.cpu_rise_c || s.gpu_fall_c > s.gpu_rise_c {
                return Err(format!(
                    "Invalid Etron fan stage {i}: fall temperature must not exceed rise."
                ));
            }
            if !(1..=255).contains(&s.transition_counter)
                || !(0..=127).contains(&s.cpu_rise_c)
                || !(0..=127).contains(&s.cpu_fall_c)
                || !(0..=127).contains(&s.gpu_rise_c)
                || !(0..=127).contains(&s.gpu_fall_c)
                || !(0..=Self::MAX_CPU_RPM).contains(&s.cpu_target_rpm)
                || !(0..=Self::MAX_GPU_RPM).contains(&s.gpu_target_rpm)
                || (i == Self::STAGE_COUNT - 1 && (s.cpu_rise_c != 127 || s.gpu_rise_c != 127))
            {
                return Err(format!("Invalid Etron fan stage {i}."));
            }
            let row = &mut out[i * Self::RECORD_SIZE..(i + 1) * Self::RECORD_SIZE];
            row[0] = i as u8;
            row[1] = s.transition_counter as u8;
            row[2] = s.cpu_rise_c as u8;
            row[3] = s.cpu_fall_c as u8;
            row[4] = s.gpu_rise_c as u8;
            row[5] = s.gpu_fall_c as u8;
            row[6..8].copy_from_slice(&(s.cpu_target_rpm as u16).to_be_bytes());
            row[8..10].copy_from_slice(&(s.gpu_target_rpm as u16).to_be_bytes());
        }
        Ok(out)
    }

    pub fn build_software_targets(
        factory: &FactoryFanTable,
        cpu_rpm: i32,
        gpu_rpm: i32,
    ) -> Result<Vec<u8>, String> {
        if factory.layout != NativeFanTableLayout::etron() {
            return Err("Expected Etron ZGWB-E table.".into());
        }
        let slot = usize::try_from(factory.variant_bit * 5 + factory.ec_mode_code)
            .map_err(|_| "Invalid Etron slot.".to_string())?;
        let mut bytes = Self::get_raw_slot(slot).ok_or("Invalid Etron slot.")?;
        let cpu = (cpu_rpm.clamp(0, Self::MAX_CPU_RPM) as u16).to_be_bytes();
        let gpu = (gpu_rpm.clamp(0, Self::MAX_GPU_RPM) as u16).to_be_bytes();
        for stage in 0..Self::STAGE_COUNT {
            let off = stage * Self::RECORD_SIZE;
            bytes[off + 6..off + 8].copy_from_slice(&cpu);
            bytes[off + 8..off + 10].copy_from_slice(&gpu);
        }
        Ok(bytes)
    }
}

/// Predator PHN16-72 (Compal EQE_RTX / JH63T / JH83T EC 1.15) read-only ROM reference.
#[derive(Debug, Default)]
pub struct Phn1672FanReference;

impl Phn1672FanReference {
    pub const MODEL: &'static str = "Predator PHN16-72";
    pub const VERIFIED_BIOS_VERSION: &'static str = "V1.20";
    pub const VERIFIED_EC_VERSION: &'static str = "1.15";
    pub const PECM_MMIO_BASE: u64 = 0xFE0B_0800;
    pub const XRAM_MAPPED_BASE: u16 = 0xF400;
    pub const ROM_VARIANT_SELECTOR_XRAM: u16 = 0xF750;

    pub const ROM_FAN1_DUTY_F750_08: [u8; 100] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 17, 18, 19, 20, 21, 22, 23, 24,
        26, 27, 28, 29, 30, 31, 33, 34, 35, 37, 38, 40, 42, 43, 44, 45, 46, 53, 53, 54, 54, 55, 56,
        57, 64, 65, 66, 67, 67, 71, 73, 74, 76, 78, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95,
        96, 97, 98, 99, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
    ];
    pub const ROM_FAN2_DUTY_F750_08: [u8; 100] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 13, 15, 17, 18, 20, 21, 22, 23, 24, 26, 27, 28, 30, 32,
        33, 34, 36, 38, 39, 40, 41, 43, 44, 47, 48, 50, 50, 51, 55, 56, 56, 56, 60, 64, 66, 66, 67,
        68, 69, 71, 74, 75, 77, 80, 86, 90, 92, 93, 93, 94, 95, 96, 97, 98, 99, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
    ];
    pub const ROM_FAN1_DUTY_DEFAULT: [u8; 100] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25,
        26, 27, 28, 29, 31, 32, 33, 34, 36, 38, 40, 41, 42, 43, 44, 46, 47, 48, 50, 52, 54, 55, 56,
        64, 64, 65, 66, 67, 69, 71, 75, 77, 78, 79, 80, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95,
        96, 97, 98, 99, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
    ];
    pub const ROM_FAN2_DUTY_DEFAULT: [u8; 100] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 13, 15, 17, 18, 20, 21, 22, 23, 24, 26, 27, 28, 30, 32,
        33, 34, 36, 38, 39, 40, 42, 43, 44, 46, 48, 50, 50, 52, 55, 56, 56, 57, 60, 64, 66, 66, 67,
        68, 70, 71, 74, 75, 77, 80, 82, 84, 86, 88, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
    ];
    pub const ROM_FAN2_PAIR_A: [u8; 24] = [
        18, 14, 20, 17, 21, 21, 24, 22, 26, 23, 29, 26, 34, 32, 36, 33, 41, 38, 47, 42, 53, 49, 58,
        52,
    ];
    pub const ROM_FAN2_PAIR_B: [u8; 24] = [
        19, 13, 20, 17, 22, 20, 24, 21, 27, 24, 30, 26, 33, 32, 37, 33, 41, 38, 47, 42, 53, 49, 58,
        52,
    ];

    pub fn matches_model(id: &FanReferenceIdentity) -> bool {
        Compal8051ReferenceHelper::is_model(id.model.as_deref(), Self::MODEL, "PHN16-72")
            && Compal8051ReferenceHelper::matches_board(
                id.board_product.as_deref(),
                &["EQE_RTX", "JH63T", "JH83T"],
            )
    }

    pub fn matches(id: Option<&FanReferenceIdentity>) -> bool {
        id.is_some_and(|i| {
            Self::matches_model(i)
                && i.ec_version.as_deref().map(str::trim) == Some(Self::VERIFIED_EC_VERSION)
        })
    }

    pub fn diagnostic_reason(id: &FanReferenceIdentity) -> String {
        if Self::matches(Some(id)) {
            "Predator PHN16-72 (EQE_RTX / JH63T Compal-ENE EC 1.15): thermal fan tables are immutable ROM-only tables (no writable XRAM RPM table; direct headroom boost requires verified PECM)".into()
        } else {
            let ec = id.ec_version.as_deref().unwrap_or("unknown");
            format!(
                "Predator PHN16-72 (unverified EC version '{ec}'; native EC fan tables unavailable — Auto/Max WMI only)"
            )
        }
    }
}

/// Predator PT314-51s (Compal Clubman_TLM / GH47H EC 1.08) read-only ROM reference.
#[derive(Debug, Default)]
pub struct ClubmanFanReference;

impl ClubmanFanReference {
    pub const MODEL: &'static str = "Predator PT314-51s";
    pub const VERIFIED_BIOS_VERSION: &'static str = "V1.11";
    pub const LEGACY_BIOS_VERSION: &'static str = "V1.10";
    pub const VERIFIED_EC_VERSION: &'static str = "1.08";
    pub const PECM_MMIO_BASE: u64 = 0xFE0B_0800;
    pub const PSEE_OFFSET: u16 = 0x0003;
    pub const PSEE_ENABLE_MASK: u8 = 0x10;
    pub const FAN_BEHAVIOR_GPU_OFFSET: u16 = 0x0021;
    pub const FAN_BEHAVIOR_CPU_OFFSET: u16 = 0x0022;
    pub const CPUF_OFFSET: u16 = 0x0037;
    pub const GPUF_OFFSET: u16 = 0x003A;
    pub const GPU_BEHAVIOR_MASK: u8 = 0x30;
    pub const GPU_BEHAVIOR_CUSTOM_BOOST: u8 = 0x30;
    pub const CPU_BEHAVIOR_MASK: u8 = 0x0C;
    pub const CPU_BEHAVIOR_CUSTOM_BOOST: u8 = 0x0C;

    pub fn matches_model(id: &FanReferenceIdentity) -> bool {
        Compal8051ReferenceHelper::is_model(id.model.as_deref(), Self::MODEL, "PT314-51s")
            && Compal8051ReferenceHelper::matches_board(
                id.board_product.as_deref(),
                &["Clubman_TLM", "GH47H"],
            )
    }

    pub fn matches(id: Option<&FanReferenceIdentity>) -> bool {
        id.is_some_and(|i| {
            Self::matches_model(i)
                && i.ec_version.as_deref().map(str::trim) == Some(Self::VERIFIED_EC_VERSION)
        })
    }

    pub fn diagnostic_reason(id: &FanReferenceIdentity) -> String {
        if Self::matches(Some(id)) {
            "Predator PT314-51s (Clubman_TLM / GH47H Compal-8051 EC 1.08): thermal fan tables are immutable ROM-only tables (0x5D5C -> 0x583A..0x5D20) with unwired FTBL (0xF45C); direct headroom boost requires verified PECM".into()
        } else {
            let ec = id.ec_version.as_deref().unwrap_or("unknown");
            format!(
                "Predator PT314-51s (unverified EC version '{ec}'; native EC fan tables unavailable — Auto/Max WMI only)"
            )
        }
    }
}

/// Compal 8051 ROM curve and 10%-step headroom boost math (`CompalFanCurve.cs`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct CompalChannel {
    temperatures: Vec<i32>,
    rpms: Vec<i32>,
    duties: Vec<u8>,
    maximum: i32,
}

impl CompalChannel {
    fn new(temperatures: Vec<i32>, rpms: Vec<i32>, duties: Vec<u8>) -> Self {
        let max_idx = duties
            .iter()
            .position(|&d| d == 100)
            .unwrap_or(duties.len().saturating_sub(1));
        Self {
            temperatures,
            rpms,
            duties,
            maximum: (max_idx as i32) * 100,
        }
    }

    fn target(&self, temperature: i32, boost: i32) -> i32 {
        let pos = match self.temperatures.binary_search(&temperature) {
            Ok(i) => Some(i),
            Err(i) => i.checked_sub(1),
        };
        let floor = pos.map_or(0, |i| self.rpms[i]);
        let steps = boost.clamp(0, 100) / 10;
        if steps == 0 {
            return floor;
        }
        if steps == 10 {
            return self.maximum;
        }
        let duty = self.duties[(floor / 100) as usize] as i32;
        let requested = duty + (100 - duty) / 10 * steps;
        let mut high = (floor / 100) as usize;
        while high + 1 < self.duties.len() && (self.duties[high] as i32) < requested {
            high += 1;
        }
        if self.duties[high] as i32 == requested || high == 0 {
            return (high as i32) * 100;
        }
        let low = high - 1;
        let span = (self.duties[high] as i32) - (self.duties[low] as i32);
        if span <= 0 {
            return (high as i32) * 100;
        }
        (low as i32) * 100 + (requested - self.duties[low] as i32) * 100 / span
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompalFanCurve {
    cpu: CompalChannel,
    gpu: CompalChannel,
    alternate: Option<Box<CompalFanCurve>>,
}

impl CompalFanCurve {
    const CLUBMAN_DUTY: [u8; 60] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 11, 13, 15, 17, 19, 21, 23, 24, 25, 27, 28, 30, 31, 33, 34, 36,
        38, 40, 41, 43, 44, 46, 48, 49, 51, 53, 55, 56, 58, 60, 62, 64, 66, 68, 70, 71, 73, 75, 78,
        80, 82, 88, 95, 100, 100, 100, 100, 100, 100, 100, 100,
    ];
    const CLUBMAN_PAIRS: [u8; 26] = [
        17, 17, 19, 19, 20, 20, 21, 23, 23, 26, 27, 29, 30, 32, 34, 36, 38, 40, 39, 41, 42, 44, 47,
        49, 52, 52,
    ];

    fn decode(
        rises: &[i32],
        mut codes: Vec<i32>,
        gpu: bool,
        variant08: Option<bool>,
    ) -> CompalChannel {
        let duties: Vec<u8> = match variant08 {
            Some(true) if !gpu => Phn1672FanReference::ROM_FAN1_DUTY_F750_08.to_vec(),
            Some(true) => Phn1672FanReference::ROM_FAN2_DUTY_F750_08.to_vec(),
            Some(false) if !gpu => Phn1672FanReference::ROM_FAN1_DUTY_DEFAULT.to_vec(),
            Some(false) => Phn1672FanReference::ROM_FAN2_DUTY_DEFAULT.to_vec(),
            None => Self::CLUBMAN_DUTY.to_vec(),
        };
        let pairs: &[u8] = match variant08 {
            Some(true) => &Phn1672FanReference::ROM_FAN2_PAIR_A,
            Some(false) => &Phn1672FanReference::ROM_FAN2_PAIR_B,
            None => &Self::CLUBMAN_PAIRS,
        };
        for c in &mut codes {
            if gpu {
                for pair in pairs.as_chunks::<2>().0 {
                    if pair[0] as i32 == *c {
                        *c = pair[1] as i32;
                        break;
                    }
                }
            }
            *c *= 100;
        }
        CompalChannel::new(rises.to_vec(), codes, duties)
    }

    pub fn for_neo(mode: u8, variant08: bool) -> Option<Self> {
        let slot = match mode {
            0 | 6 => 0,
            1 => 1,
            4 => 2,
            5 => 3,
            _ => return None,
        };
        let key = if variant08 { slot } else { slot + 6 };
        let (cr, cc, gr, gc) = match key {
            0 => (
                &[42, 50, 63, 67, 69, 70, 72, 92, 98][..],
                vec![18, 20, 21, 21, 24, 24, 26, 26, 26],
                &[47, 50, 55, 58, 62, 66, 70, 72, 95][..],
                vec![21, 21, 21, 21, 24, 24, 26, 26, 26],
            ),
            1 => (
                &[42, 57, 66, 69, 74, 78, 82, 85, 92][..],
                vec![18, 20, 20, 21, 24, 26, 29, 34, 34],
                &[55, 60, 65, 70, 75, 79, 81, 90, 93][..],
                vec![24, 26, 29, 29, 29, 34, 34, 34, 34],
            ),
            2 => (
                &[42, 50, 55, 60, 65, 70, 80, 85, 95][..],
                vec![20, 21, 24, 26, 29, 34, 36, 41, 41],
                &[55, 60, 65, 70, 75, 80, 82, 83, 87][..],
                vec![20, 21, 24, 26, 29, 34, 36, 41, 47],
            ),
            3 => (
                &[42, 50, 55, 60, 65, 72, 78, 85, 94][..],
                vec![20, 21, 24, 26, 29, 34, 36, 41, 47],
                &[55, 60, 65, 69, 73, 76, 80, 84, 89][..],
                vec![21, 24, 26, 29, 34, 36, 41, 47, 53],
            ),
            6 => (
                &[42, 50, 58, 65, 69, 71, 73, 92, 98][..],
                vec![19, 20, 22, 22, 24, 24, 27, 27, 27],
                &[47, 50, 55, 58, 62, 65, 67, 71, 95][..],
                vec![22, 22, 24, 24, 27, 27, 27, 27, 27],
            ),
            7 => (
                &[42, 57, 66, 69, 74, 78, 82, 85, 92][..],
                vec![19, 20, 20, 22, 24, 27, 30, 33, 33],
                &[55, 60, 65, 70, 77, 79, 81, 90, 93][..],
                vec![24, 27, 30, 30, 30, 33, 33, 33, 33],
            ),
            8 => (
                &[42, 50, 55, 60, 65, 70, 75, 90, 96][..],
                vec![20, 22, 24, 27, 30, 33, 37, 41, 41],
                &[55, 60, 65, 70, 75, 80, 85, 88, 95][..],
                vec![22, 24, 27, 30, 33, 37, 41, 47, 47],
            ),
            9 => (
                &[42, 50, 55, 60, 65, 70, 75, 85, 94][..],
                vec![20, 22, 24, 27, 30, 33, 37, 41, 47],
                &[55, 59, 62, 67, 71, 76, 80, 83, 86][..],
                vec![22, 24, 27, 30, 33, 37, 41, 47, 53],
            ),
            _ => return None,
        };
        Some(Self {
            cpu: Self::decode(cr, cc, false, Some(variant08)),
            gpu: Self::decode(gr, gc, true, Some(variant08)),
            alternate: None,
        })
    }

    pub fn for_unidentified_neo(mode: u8) -> Option<Self> {
        let mut first = Self::for_neo(mode, true)?;
        let second = Self::for_neo(mode, false)?;
        first.alternate = Some(Box::new(second));
        Some(first)
    }

    pub fn for_clubman(mode: u8) -> Option<Self> {
        let (cc, gc) = match mode {
            0 => (
                vec![17, 19, 20, 21, 23, 27, 30, 30, 30],
                vec![27, 30, 30, 30, 34, 34],
            ),
            1 => (
                vec![17, 19, 20, 21, 23, 27, 30, 34, 34],
                vec![27, 30, 34, 38, 38, 38],
            ),
            4 => (
                vec![17, 19, 20, 21, 23, 27, 33, 39, 47],
                vec![27, 33, 39, 47, 47, 47],
            ),
            5 => (vec![52; 9], vec![52; 6]),
            _ => return None,
        };
        Some(Self {
            cpu: Self::decode(&[45, 51, 57, 63, 69, 75, 80, 85, 90], cc, false, None),
            gpu: Self::decode(&[65, 70, 75, 80, 90, 95], gc, true, None),
            alternate: None,
        })
    }

    pub fn uses_combined_estimate(&self) -> bool {
        self.alternate.is_some()
    }

    fn channel(&self, gpu: bool) -> &CompalChannel {
        if gpu { &self.gpu } else { &self.cpu }
    }

    pub fn max_rpm(&self, gpu: bool) -> i32 {
        let primary = self.channel(gpu).maximum;
        match &self.alternate {
            Some(alt) => primary.max(alt.max_rpm(gpu)),
            None => primary,
        }
    }

    pub fn temperatures(&self, gpu: bool) -> Vec<i32> {
        let mut temps = self.channel(gpu).temperatures.clone();
        if let Some(alt) = &self.alternate {
            temps.extend(alt.temperatures(gpu));
            temps.sort_unstable();
            temps.dedup();
        }
        temps
    }

    pub fn targets(&self, gpu: bool) -> Vec<i32> {
        if self.alternate.is_none() {
            return self.channel(gpu).rpms.clone();
        }
        self.temperatures(gpu)
            .into_iter()
            .map(|t| self.estimate_target_rpm_at_temp(t, 0, gpu))
            .collect()
    }

    pub fn create_default_points(&self) -> Vec<SoftwareCoolingPoint> {
        let mut temps = self.temperatures(false);
        temps.extend(self.temperatures(true));
        temps.sort_unstable();
        temps.dedup();
        temps
            .into_iter()
            .map(|t| SoftwareCoolingPoint {
                cpu_temp_c: t,
                gpu_temp_c: t,
                ..Default::default()
            })
            .collect()
    }
}

impl FanBoostReference for CompalFanCurve {
    fn estimate_target_rpm_at_temp(
        &self,
        temperature_c: i32,
        boost_percent: i32,
        gpu: bool,
    ) -> i32 {
        let primary = if gpu { &self.gpu } else { &self.cpu }.target(temperature_c, boost_percent);
        match &self.alternate {
            Some(alt) => {
                primary.max(alt.estimate_target_rpm_at_temp(temperature_c, boost_percent, gpu))
            }
            None => primary,
        }
    }

    fn estimate_boost_percent_at_temp(
        &self,
        temperature_c: i32,
        requested_rpm: i32,
        gpu: bool,
    ) -> i32 {
        let mut previous = self.estimate_target_rpm_at_temp(temperature_c, 0, gpu);
        if requested_rpm <= previous {
            return 0;
        }
        let mut boost = 10;
        while boost <= 100 {
            let next = self.estimate_target_rpm_at_temp(temperature_c, boost, gpu);
            if requested_rpm <= next {
                return if next - requested_rpm < requested_rpm - previous {
                    boost
                } else {
                    boost - 10
                };
            }
            previous = next;
            boost += 10;
        }
        100
    }
}
