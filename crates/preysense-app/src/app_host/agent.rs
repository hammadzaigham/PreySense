//! Narrow JSON interface to the running instance. All validation and dispatch
//! happen on the app thread, including for clients that bypass the CLI.
use super::*;
use crate::agent_transport;
use preysense_contracts::{FanControlMethod, FanControlMode};
use serde_json::{Value, json};

const USAGE: &[&str] = &[
    "status | settings | fans | overlay | sample",
    "[--dry-run] set mode eco|quiet|balanced|performance|turbo",
    "[--dry-run] set overlay|show-fps on|off",
    "[--dry-run] set scale 50..200 | set opacity 0..100",
    "[--dry-run] set response fast|balanced|smooth | set hysteresis 0..15",
    "[--dry-run] set curve MODE [[cpuC,gpuC,cpuRPM,gpuRPM],...]",
];

fn error(message: &str) -> Value {
    json!({"schema":1,"ok":false,"error":message})
}

pub(crate) fn run_cli(args: &[String]) -> i32 {
    let reply = match args.split_first() {
        Some((flag, args)) if flag == "--agent" => {
            if args.is_empty() || matches!(args[0].as_str(), "help" | "--help") {
                json!({"schema":1, "ok":true, "commands":USAGE})
            } else {
                query(args).unwrap_or_else(|message| error(&message))
            }
        }
        _ => error("Use --agent as the first argument without startup options"),
    };
    println!("{reply}");
    i32::from(reply["ok"] != true)
}

fn query(args: &[String]) -> Result<Value, String> {
    let send = |input: &str| -> Result<Value, String> {
        let response = agent_transport::request(input)?;
        serde_json::from_str(&response).map_err(|_| "Invalid response from PreySense".to_owned())
    };
    let mut reply = send(&json!(args).to_string())?;
    if args != ["sample"] || reply["ok"] != true {
        return Ok(reply);
    }
    // Sampling runs asynchronously. Wait on the CLI side only. Re-read the
    // cache without extending demand or issuing another hardware request.
    let first = reply["data"]["telemetry"]["captured_at_ns"].as_u64();
    let deadline = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        reply = send(r#"["overlay"]"#)?;
        let next = reply["data"]["telemetry"]["captured_at_ns"].as_u64();
        if next.is_some() && next != first {
            return Ok(reply);
        }
    }
    Err("No new telemetry sample. Use overlay to inspect the cached snapshot.".to_owned())
}

fn mode(name: &str) -> Result<PowerMode, &'static str> {
    PowerMode::ALL
        .into_iter()
        .find(|m| mode_config_key(*m).eq_ignore_ascii_case(name))
        .ok_or("Unknown power mode")
}

fn setting(key: &str, value: &str) -> Result<HwViewAction, &'static str> {
    let switch = || match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("Expected on or off"),
    };
    let number = |min: u8, max: u8| {
        value
            .parse::<u8>()
            .ok()
            .filter(|n| (min..=max).contains(n))
            .ok_or("Setting outside supported range")
    };
    Ok(match key {
        "overlay" => HwViewAction::SetOverlayEnabled(switch()?),
        "show-fps" => HwViewAction::SetOverlayShowFps(switch()?),
        "scale" => HwViewAction::SetOverlayScale(number(50, 200)?.into()),
        "opacity" => HwViewAction::SetOverlayOpacity(number(0, 100)?),
        "hysteresis" => HwViewAction::SetFanHysteresis(number(0, 15)?),
        "response" => HwViewAction::SetFanResponseLevel(match value {
            "fast" => 0,
            "balanced" => 1,
            "smooth" => 2,
            _ => return Err("Expected fast, balanced or smooth"),
        }),
        _ => return Err("Unknown setting"),
    })
}

impl AppRuntimeCore {
    pub(super) fn process_agent_requests(
        &mut self,
        server: Option<&agent_transport::Server>,
        now: Instant,
    ) {
        if self.agent_sample_until.is_some_and(|until| now >= until) {
            self.agent_sample_until = None;
            if !self.suspended {
                self.sync_telemetry_demand();
            }
        }
        let Some(request) = server.and_then(agent_transport::Server::try_recv) else {
            return;
        };
        let response = self.agent_reply(request.input()).to_string();
        request.respond(response);
    }

    fn agent_reply(&mut self, input: &str) -> Value {
        let Ok(args) = serde_json::from_str::<Vec<&str>>(input) else {
            return error("Invalid agent request");
        };
        let dry_run = args.first() == Some(&"--dry-run");
        let args = &args[usize::from(dry_run)..];
        let mut result = match self.agent_command(args, dry_run) {
            Ok(data) => json!({"ok":true,"schema":1,"data":data}),
            Err(message) => error(message),
        };
        result["simulated"] = json!(matches!(self.backend, HardwareBackendSlot::Simulator(_)));
        result
    }

    fn agent_status(&self) -> Value {
        json!({
            "version":preysense_defs::APP_VERSION,
            "active_mode":self.state.active_mode,
            "pending_mode":self.state.mode_scheduler.pending_mode(),
            "in_flight_mode":self.state.mode_scheduler.in_flight_mode(),
            "supported_modes":self.supported_modes,
            "power_source":self.state.power_source,
            "suspended":self.suspended,
            "overlay_active":self.overlay.is_active(),
            "sampling":!self.last_telemetry_demand.is_empty(),
        })
    }

    fn agent_settings(&self) -> Value {
        self.store.read(|cfg| json!({
            "overlay":{
                "enabled":cfg.overlay.enabled,"show_fps":cfg.overlay.show_fps,
                "scale":cfg.overlay.scale_percent,"opacity":cfg.overlay.background_opacity_percent,
                "slots":cfg.overlay.slots,
            },
            "fans":{
                "method":cfg.profiles.custom_method,
                "response":cfg.profiles.software_response_mode,
                "hysteresis":cfg.profiles.hysteresis_celsius,
                "cool_boost":cfg.profiles.cool_boost_enabled.as_option(),
            },
            "tuning":PowerMode::ALL.map(|m| json!({"mode":m,"profile":cfg.profiles.mode(mode_config_key(m)).tuning})),
        }))
    }

    fn agent_fans(&self) -> Value {
        self.store.read(|cfg| json!({
            "active_mode":self.state.active_mode,"method":cfg.profiles.custom_method,
            "response":cfg.profiles.software_response_mode,"hysteresis":cfg.profiles.hysteresis_celsius,
            "modes":PowerMode::ALL.map(|m| {
                let fan=&cfg.profiles.mode(mode_config_key(m)).fan;
                let factory = self.agent_factory(m);
                json!({"mode":m,"control":fan.control_mode,"software_curve":fan.software_curve,
                    "native_stages":fan.native_stages,
                    "factory":factory.map(|(table,caps)| json!({
                        "layout":table.layout.layout_id,"cpu_max_rpm":caps.max_cpu_rpm,"gpu_max_rpm":caps.max_gpu_rpm,
                        "firmware_supported":caps.firmware_table_supported,
                        "rows":table.stages.iter().map(|s| [s.cpu_rise_c,s.gpu_rise_c,s.cpu_target_rpm,s.gpu_target_rpm]).collect::<Vec<_>>()
                    }))
                })
            })
        }))
    }

    fn agent_factory(
        &self,
        mode: PowerMode,
    ) -> Option<(
        preysense_core::fans::FactoryFanTable,
        preysense_core::fans::FanHardwareCapabilities,
    )> {
        use preysense_core::fans::{FactoryFanReference, FanHardwareCapabilities};
        match &self.backend {
            HardwareBackendSlot::Production { runtime, .. } => runtime.factory_fan_table(mode),
            HardwareBackendSlot::Simulator(sim) if sim.stage_11_qualified => {
                let table = FactoryFanReference::get_table(mode.to_wmi_byte(), 0)?;
                let caps = FanHardwareCapabilities::phn16s71_ec108().for_factory_table(&table);
                Some((table, caps))
            }
            _ => None,
        }
    }

    fn agent_curve(&self, mode: PowerMode, raw: &str) -> Result<HwViewAction, &'static str> {
        let (table, caps) = self
            .agent_factory(mode)
            .ok_or("No verified fan table for this mode")?;
        if !caps.absolute_rpm_supported
            || table.layout.uses_factory_boost()
            || !self.supported_modes.contains(&mode)
        {
            return Err("Software RPM curves unavailable");
        }
        let rows: Vec<[i32; 4]> = serde_json::from_str(raw)
            .map_err(|_| "Expected an array of [cpuC,gpuC,cpuRPM,gpuRPM]")?;
        if !(2..=10).contains(&rows.len())
            || rows.iter().any(|[ct, gt, c, g]| {
                !(0..=100).contains(ct)
                    || !(0..=100).contains(gt)
                    || !(0..=caps.max_cpu_rpm).contains(c)
                    || !(0..=caps.max_gpu_rpm).contains(g)
            })
            || rows.windows(2).any(|p| {
                p[0][0] >= p[1][0] || p[0][1] >= p[1][1] || p[0][2] > p[1][2] || p[0][3] > p[1][3]
            })
        {
            return Err(
                "Use 2-10 rising temperatures per fan (0-100 C) and nondecreasing RPM within the detected limits",
            );
        }
        self.store.read(|cfg| {
            let p = &cfg.profiles;
            if p.custom_method != FanControlMethod::Software
                || p.mode(mode_config_key(mode)).fan.control_mode != FanControlMode::Custom
            {
                return Err("Select Custom Software cooling for this mode first");
            }
            Ok(HwViewAction::SaveFanProfile {
                mode,
                method: FanControlMethod::Software,
                fan_mode: FanControlMode::Custom,
                cpu_curve: rows.iter().map(|r| (r[0], r[2])).collect(),
                gpu_curve: rows.iter().map(|r| (r[1], r[3])).collect(),
                native_stages: None,
                cpu_boost_pct: 0,
                gpu_boost_pct: 0,
                hysteresis_c: p.hysteresis_celsius.min(126) as u8,
                response_level: p.software_response_mode as u8,
            })
        })
    }

    fn agent_command(&mut self, args: &[&str], dry_run: bool) -> Result<Value, &'static str> {
        if dry_run && args.first() != Some(&"set") {
            return Err("--dry-run requires set");
        }
        if (self.suspended || self.shut_down)
            && matches!(args.first(), Some(&"set") | Some(&"sample"))
        {
            return Err("Runtime unavailable");
        }
        let action = match args {
            ["status"] => return Ok(self.agent_status()),
            ["settings"] => return Ok(self.agent_settings()),
            ["fans"] => return Ok(self.agent_fans()),
            ["sample"] | ["overlay"] => {
                if args[0] == "sample" {
                    self.agent_sample_until = Some(Instant::now() + Duration::from_secs(3));
                    self.sync_telemetry_demand();
                    self.poll_demanded_telemetry_tick(Instant::now());
                }
                let f = self.overlay.frame_telemetry();
                return Ok(json!({
                    "active":self.overlay.is_active(),"visible":self.overlay.is_showing(),
                    "sampling":!self.last_telemetry_demand.is_empty() && !self.suspended,
                    "telemetry":self.state.latest_telemetry,
                    "sample_age_ms":self.state.telemetry_received_at.map(|t|t.elapsed().as_millis()),
                    "frames":{"fps":f.frames_per_second,"frame_ms":f.frame_time_ms,"average_ms":f.avg_frame_time_ms,
                        "one_percent_low":f.one_percent_low_fps,"point_one_percent_low":f.point_one_percent_low_fps}
                }));
            }
            ["set", "mode", name] => {
                let target = mode(name)?;
                let source = self.live_mode_power_source();
                if !self.supported_modes.contains(&target)
                    || (target.requires_ac() && source != PowerSourceKind::Ac)
                {
                    return Err("Mode unavailable for the current hardware or power source");
                }
                if !dry_run {
                    self.request_manual_mode(target, source)
                }
                return Ok(
                    json!({"dry_run":dry_run,"requested":target,"status":self.agent_status()}),
                );
            }
            ["set", "curve", name, raw] => self.agent_curve(mode(name)?, raw)?,
            ["set", key, value] => setting(key, value)?,
            _ => return Err("Invalid command. See --agent help"),
        };
        let curve = matches!(action, HwViewAction::SaveFanProfile { .. });
        if !dry_run {
            self.handle_hw_view_action(action);
            if matches!(args[1], "curve" | "response" | "hysteresis") {
                self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
            }
        }
        Ok(
            json!({"dry_run":dry_run,"requested":args[1..],"current":if curve {self.agent_fans()} else {self.agent_settings()}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::simulated_test_core;
    use super::*;

    #[test]
    fn requests_are_strict_and_only_explicit_writes_mutate_runtime() {
        let (mut core, dir) = simulated_test_core("agent_settings");
        let initial = core.agent_settings();
        for bad in [
            r#"["set","scale","201"]"#,
            r#"["set","overlay","yes"]"#,
            r#"["set","hysteresis","16"]"#,
            r#"["set","mode","unknown"]"#,
            r#"["set","config","file"]"#,
            r#"["status","extra"]"#,
            r#"["--dry-run","sample"]"#,
            "{}",
            "",
        ] {
            assert_eq!(core.agent_reply(bad)["ok"], false, "{bad}");
        }
        assert_eq!(
            core.agent_reply(r#"["--dry-run","set","scale","125"]"#)["ok"],
            true
        );
        assert_eq!(core.agent_settings(), initial);
        let reply = core.agent_reply(r#"["set","scale","125"]"#);
        assert_eq!(reply["data"]["current"]["overlay"]["scale"], 125);
        assert_eq!(core.store.snapshot().overlay.scale_percent, 125);
        assert_eq!(core.agent_reply(r#"["status"]"#)["simulated"], true);
        assert_eq!(
            core.agent_reply(r#"["overlay"]"#)["data"]["telemetry"],
            Value::Null
        );
        assert!(!core.overlay.is_allocated());
        assert!(core.agent_sample_until.is_none());
        let sample = core.agent_reply(r#"["sample"]"#);
        assert!(sample["data"]["telemetry"]["cpu"].is_object());
        assert!(sample["data"]["sample_age_ms"].is_number());
        assert!(
            core.requested_overlay_metrics()
                .contains(preysense_core::telemetry::TelemetryMetrics::GPU_VOLTAGE)
        );
        core.process_agent_requests(None, Instant::now() + Duration::from_secs(4));
        assert!(core.compute_telemetry_demand().is_empty());
        assert!(core.requested_overlay_metrics().is_empty());
        core.shutdown();
        drop(core);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn curve_writes_validate_both_fans_and_preserve_other_modes_and_tuning() {
        let (mut core, dir) = simulated_test_core("agent_curve");
        let good = "[[45,40,0,0],[80,75,5200,5100]]";
        assert!(core.agent_curve(PowerMode::Quiet, good).is_err());
        core.store
            .update(|cfg| {
                cfg.profiles.custom_method = FanControlMethod::Software;
                cfg.profiles.mode_mut("Quiet").fan.control_mode = FanControlMode::Custom;
            })
            .unwrap();
        let before = core.store.snapshot();
        for raw in [
            "[]",
            "[[0,0,0,0]]",
            "[[50,30,0,0],[40,60,0,0]]",
            "[[10,30,0,0],[50,30,0,0]]",
            "[[10,20,10,20],[80,90,10,65535]]",
            "[[10,20,10,20],[80,90,10,0]]",
        ] {
            assert!(core.agent_curve(PowerMode::Quiet, raw).is_err(), "{raw}");
        }
        let args = ["set", "curve", "quiet", good];
        core.agent_command(&args, true).unwrap();
        assert_eq!(core.store.snapshot().profiles, before.profiles);
        core.agent_command(&args, false).unwrap();
        let after = core.store.snapshot();
        assert_eq!(
            after
                .profiles
                .mode("Quiet")
                .fan
                .software_curve
                .as_ref()
                .unwrap()
                .rows[1],
            [80, 75, 5200, 5100]
        );
        assert_eq!(
            before.profiles.mode("Quiet").tuning,
            after.profiles.mode("Quiet").tuning
        );
        assert_eq!(before.profiles.mode("Turbo"), after.profiles.mode("Turbo"));
        core.shutdown();
        drop(core);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
