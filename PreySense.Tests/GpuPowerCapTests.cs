using System.Buffers.Binary;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Windows.Threading;
using Color = System.Drawing.Color;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Gpu;
using PreySense.GpuPower.Core;
using PreySense.GpuPower.Runtime;
using PreySense.GpuPower.Runtime.Windows;
using PreySense.GpuPower.Windows;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class GpuPowerCapTests
{
    [TestMethod]
    public void SleepingGpuCanBeQueriedOnlyWhenWakeIsAllowed()
    {
        Assert.IsFalse(NativeGpuMetrics.CanQueryAdapter(4, allowWake: false));
        Assert.IsFalse(NativeGpuMetrics.CanQueryAdapter(null, allowWake: false));
        Assert.IsTrue(NativeGpuMetrics.CanQueryAdapter(1, allowWake: false));
        Assert.IsTrue(NativeGpuMetrics.CanQueryAdapter(4, allowWake: true));
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    public void DriverMaximumOf180WattsRemainsSelectableInTuning()
    {
        var observation = new RuntimeObservation("gpu0", "RTX Laptop", "driver", "vbios",
            MaximumWatts: 180m, RawF7: null, F8: null, FE: null, EnforcedWatts: 70m,
            DrawWatts: null, Temperature: null, Qualification: new RuntimeQualification(true, "ready"),
            PcfRuntimeMw: 0, MinimumWatts: 5m);
        var toState = typeof(GpuPowerCap).GetMethod("ToState", BindingFlags.NonPublic | BindingFlags.Static)!;
        var state = (GpuPowerCapState)toState.Invoke(null, [observation, false])!;
        Assert.AreEqual(180, state.MaximumWatts);

        WpfTestApplication.Invoke(() =>
        {
            var app = System.Windows.Application.Current!;
            var added = new List<System.Windows.ResourceDictionary>();
            try
            {
                foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
                {
                    var dictionary = (System.Windows.ResourceDictionary)System.Windows.Application.LoadComponent(
                        new Uri($"/PreySense;component/Styles/{name}.xaml", UriKind.Relative));
                    app.Resources.MergedDictionaries.Add(dictionary);
                    added.Add(dictionary);
                }

                var window = new PreySense.Frontend.Views.ModeSettingsWindow();
                try
                {
                    var vm = CreateGpuPowerViewModel();
                    UpdateGpuPowerState(vm, state);
                    var drafts = (Dictionary<int, ModeTuningConfig>)window.GetType()
                        .GetField("_drafts", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(window)!;
                    drafts.Add(2, new ModeTuningConfig { ApplyGpuLimits = true, GpuPowerCapWatts = 175 });
                    window.GetType().GetMethod("LoadGpuPowerRows", BindingFlags.NonPublic | BindingFlags.Instance)!
                        .Invoke(window, [vm]);
                    var row = (PreySense.Frontend.Controls.SettingSliderRow)window.FindName("RowGpuPowerCap");
                    Assert.AreEqual(180d, row.Maximum);
                    Assert.AreEqual(175d, row.Value);
                    row.Value = 180;
                    Assert.AreEqual(180d, row.Value);
                    Assert.AreEqual(180, GpuPowerCap.ClampRequestedWatts((int)row.Value, state.MinimumWatts, state.MaximumWatts));
                }
                finally { window.Close(); }
            }
            finally
            {
                foreach (var dictionary in added)
                    app.Resources.MergedDictionaries.Remove(dictionary);
            }
        });
    }

    [TestMethod]
    public void TemporaryDiscoveryFailureKeepsPreviouslyVerifiedCapability()
    {
        var vm = CreateGpuPowerViewModel();
        Assert.AreEqual(GpuPowerLimitAvailability.Unsupported, vm.GetGpuPowerLimitAvailability(1));
        var state = new GpuPowerCapState("gpu0", 180, 70_000, null, false);
        UpdateGpuPowerState(vm, state);
        Assert.AreEqual(GpuPowerLimitAvailability.Supported, vm.GetGpuPowerLimitAvailability(1));
        UpdateGpuPowerState(vm, null);
        Assert.AreEqual(GpuPowerLimitAvailability.Unavailable, vm.GetGpuPowerLimitAvailability(1));
        UpdateGpuPowerState(vm, state);
        Assert.AreEqual(GpuPowerLimitAvailability.Supported, vm.GetGpuPowerLimitAvailability(1));
    }

    private static MainViewModel CreateGpuPowerViewModel()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        vm.TuningConfigurationReader = () => new PreySenseConfig();
        return vm;
    }

    private static void UpdateGpuPowerState(MainViewModel vm, GpuPowerCapState? state) =>
        typeof(MainViewModel).GetMethod("UpdateGpuPowerCapState", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [state]);

    [TestMethod]
    [DataRow("Missing", "is missing")]
    [DataRow("Stopped", "is stopped")]
    [DataRow("Running", "nvpcf: Running")]
    public async Task PcfAcquisitionFailureRevokesStaleLimitsAndRecoversOnNextRefresh(string status, string detail)
    {
        var ready = new RuntimeObservation("gpu0", "RTX 4060 Laptop GPU", "617.42", "fixture",
            140m, null, null, null, 80m, null, null, new RuntimeQualification(true, "qualified"),
            PcfRuntimeMw: 0u, MinimumWatts: 20m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(ready);
        int serviceChecks = 0;
        var controller = new GpuPowerCap(_ => transport, pcfDriverStatus: () => { serviceChecks++; return status; });
        var vm = CreateSleepSafeViewModel(new FakeSleepSafeHardwareService(), controller);
        await vm.RefreshGpuPowerCapAsync();
        Assert.IsNotNull(controller.QualifiedContext);
        Assert.AreEqual(0, serviceChecks);

        transport.CurrentObservation = ready with
        {
            Qualification = new(false, "unavailable", true, PcfInitializationStatus: -6),
            PcfRuntimeMw = null
        };
        await vm.RefreshGpuPowerCapAsync();
        Assert.IsNull(vm.GpuPowerCapState);
        Assert.IsNull(controller.QualifiedContext);
        var capability = vm.GetGpuPowerLimitCapability(1);
        Assert.IsTrue(capability.IsTemporarilyInaccessible);
        Assert.IsFalse(capability.IsWriteQualified);
        Assert.Contains(detail, capability.Reason!);
        Assert.Contains("rc=-6", capability.Reason!);
        Assert.AreEqual(1, serviceChecks);
        Assert.ThrowsExactly<InvalidOperationException>(() => controller.Apply(100));
        Assert.AreEqual(0, transport.D0SetCalls);
        Assert.AreEqual(0, transport.SleepSafeSetCalls);

        transport.CurrentObservation = ready;
        await vm.RefreshGpuPowerCapAsync();
        Assert.IsNull(vm.GpuPowerCapUnavailableReason);
        Assert.IsTrue(vm.GetGpuPowerLimitCapability(1).CanWrite);
        Assert.AreEqual(140, vm.GpuPowerCapState?.MaximumWatts);
        Assert.AreEqual(1, serviceChecks);
    }

    [TestMethod]
    public void PcfBank5DiscoverySurvivesMissingLegacyQueries()
    {
        var reads = new List<string>();
        var fixture = new PcfTelemetryReadout(true, null, 0, null, null, null, 0);

        var result = NativeRuntimeTransport.ProbePcf(
            () => { reads.Add("Bank 5"); return fixture; },
            selector =>
            {
                reads.Add(selector.ToString("X2"));
                if (selector != 0xF8) throw new NotSupportedException();
                return 123_000u;
            });

        CollectionAssert.AreEqual(new[] { "Bank 5", "F7", "F8", "FE" }, reads);
        Assert.AreEqual(0u, result.Pcf.Bank5OverrideMw);
        Assert.IsNull(result.F7);
        Assert.AreEqual(123_000u, result.F8);
        Assert.IsNull(result.FE);
    }

    [TestMethod]
    public void SupplementalReadingsDoNotAuthorizeAnUnsupportedPcfInterface()
    {
        var fixture = new PcfTelemetryReadout(false, null, -1, null, null, null, null);
        var result = NativeRuntimeTransport.ProbePcf(() => fixture, _ => 100_000);

        Assert.IsNull(result.Pcf.Bank5OverrideMw);
        Assert.AreEqual(-1, result.Pcf.Bank5Status);
        Assert.AreEqual(100_000u, result.F7);
    }

    [TestMethod]
    public void FieldTelemetryDoesNotSubstituteForVerifiedOperatingRange()
    {
        var row = new PowerSnapshot(default, "RTX Laptop", "driver", "vbios", "", "", 140, null, null,
            null, new Binding(true, true, "", null, null), "");
        Assert.IsFalse(NativeRuntimeTransport.HasOperatingRange(row with
        {
            AdditionalMetrics = new Dictionary<string, decimal?> { ["NvmlFiPowerMinLimitWatts"] = 5 },
        }));
        Assert.IsFalse(NativeRuntimeTransport.HasOperatingRange(row with
        {
            AdditionalMetrics = new Dictionary<string, decimal?> { ["PowerMinimumWatts"] = 141 },
        }));
        Assert.IsTrue(NativeRuntimeTransport.HasOperatingRange(row with
        {
            AdditionalMetrics = new Dictionary<string, decimal?> { ["PowerMinimumWatts"] = 5 },
        }));
    }

    [TestMethod]
    [DataRow(false, false)]
    [DataRow(false, true)]
    [DataRow(true, false)]
    [DataRow(true, true)]
    public async Task PcfVerificationRequiresReadback(bool clear, bool hasReadback)
    {
        var initial = new RuntimeObservation("gpu0", "RTX Laptop", "driver", "vbios",
            140m, null, null, null, 81.72m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: clear ? 90_000u : 0u, MinimumWatts: 5m);
        using var transport = new FakeRuntimeTransport(initial)
        {
            AfterWrite = initial with { PcfRuntimeMw = hasReadback ? (clear ? 0u : 90_000u) : null }
        };
        var coordinator = new RuntimeCoordinator(transport, new FakeRuntimeRecovery(),
            _ => Task.CompletedTask, RuntimePath.PcfUpstream);

        var result = clear
            ? await coordinator.ClearAuthorizedAsync("gpu0", CancellationToken.None)
            : await coordinator.ApplyAsync("gpu0", 90m, CancellationToken.None);

        Assert.AreEqual(hasReadback ? RuntimeState.Verified : RuntimeState.TransportUnavailable, result.State);
    }

    [TestMethod]
    public void IdentityBinding_BindsUniqueAdapterWithNormalizedBdf()
    {
        var runtime = new Adapter("hash-r", "00000001:00:00.0", "2860", "10251789");
        var physical = new Adapter("hash-p", "0001:00:00.0", "2860", "10251789");

        var binding = IdentityBinding.Bind(runtime, [physical]);

        Assert.IsTrue(binding.Readable);
        Assert.IsTrue(binding.Writable);
        Assert.AreEqual(physical, binding.Physical);
        Assert.AreEqual(runtime, binding.Runtime);
    }

    [TestMethod]
    public void IdentityBinding_RejectsMissingBdfOrAmbiguousPhysicalMatches()
    {
        var noBdf = new Adapter("hash-r", "", "2860", "10251789");
        var physical = new Adapter("hash-p", "00000001:00:00.0", "2860", "10251789");

        var missing = IdentityBinding.Bind(noBdf, [physical]);
        Assert.IsFalse(missing.Readable);
        Assert.IsFalse(missing.Writable);

        var runtime = new Adapter("hash-r", "00000001:00:00.0", "2860", "10251789");
        var ambiguous = IdentityBinding.Bind(runtime, [physical, physical with { InstanceHash = "hash-p2" }]);
        Assert.IsFalse(ambiguous.Readable);
        Assert.IsFalse(ambiguous.Writable);
    }

    [TestMethod]
    public void IdentityBinding_AllowsCrossFlashedSubsystemMismatch()
    {
        var runtime = new Adapter("hash-r", "00000001:00:00.0", "2860", "10DE0001");
        var physical = new Adapter("hash-p", "00000001:00:00.0", "2860", "10251789");

        var binding = IdentityBinding.Bind(runtime, [physical]);

        Assert.IsTrue(binding.Readable);
        Assert.IsTrue(binding.Writable);
        Assert.Contains("cross-flashed VBIOS", binding.Reason);
    }

    [TestMethod]
    public void TelemetryValues_ConvertsValidMicrovoltsOnly()
    {
        Assert.AreEqual(0.925m, TelemetryValues.VoltsFromMicrovolts(925_000, 0));
        Assert.IsNull(TelemetryValues.VoltsFromMicrovolts(0, 0));
        Assert.IsNull(TelemetryValues.VoltsFromMicrovolts(925_000, -1));
        Assert.IsNull(TelemetryValues.VoltsFromMicrovolts(null, 0));
    }

    [TestMethod]
    public void GpuPowerCapState_DefaultsMinimumWattsToFiveAndTracksValueChanges()
    {
        var a = new GpuPowerCapState("gpu0", 140, 140_000, null, false);
        var b = new GpuPowerCapState("gpu0", 140, 95_000, 95_000, true);

        Assert.AreEqual(5, a.MinimumWatts);
        Assert.AreNotEqual(a, b);
    }

    [TestMethod]
    public async Task RuntimeClient_ReadsDriverMaxAndMinPowerLimitsFromObservation()
    {
        using var transport = new FakeRuntimeTransport(new RuntimeObservation(
            Identity: "gpu0",
            GpuName: "NVIDIA GeForce RTX",
            Driver: "621.40",
            Vbios: "95.00",
            MaximumWatts: 140m,
            RawF7: null,
            F8: null,
            FE: null,
            EnforcedWatts: 115m,
            DrawWatts: 25m,
            Temperature: 45m,
            Qualification: new RuntimeQualification(true, "ok"),
            PcfRuntimeMw: null,
            MinimumWatts: 5m));
        var client = new RuntimeClient(transport, new FakeRuntimeRecovery(), RuntimePath.PcfUpstream);

        var limits = await client.GetNativeGpuPowerLimitsAsync("gpu0");

        Assert.AreEqual(140m, limits.MaximumLimitWatts.Value);
        Assert.AreEqual(5m, limits.MinimumLimitWatts.Value);
        Assert.AreEqual(115m, limits.EnforcedLimitWatts.Value);
        Assert.AreEqual(TelemetryConfidence.Observed, limits.MaximumLimitWatts.Confidence);
        Assert.IsNotNull(GpuPowerCap.Find());
    }

    [TestMethod]
    public void RuntimePcfPacket_BuildsAndParsesSelector8UnoverriddenBaseline()
    {
        byte[] packet = RuntimePcfPacket.BuildV2GetRequest(RuntimePcfPacket.V2UnoverriddenBank0Type);
        Assert.HasCount(RuntimePcfPacket.V2Bytes, packet);
        Assert.AreEqual((byte)8, packet[RuntimePcfPacket.V2HeaderBytes + 0x22]);
        Assert.AreEqual((byte)0, packet[106]);

        Span<byte> rec = packet.AsSpan(RuntimePcfPacket.V2HeaderBytes);
        BinaryPrimitives.WriteUInt32LittleEndian(rec[0x08..], 140_000);
        BinaryPrimitives.WriteUInt32LittleEndian(rec[0x0C..], 115_000);
        BinaryPrimitives.WriteUInt32LittleEndian(rec[0x10..], 5_000);
        BinaryPrimitives.WriteUInt32LittleEndian(rec[0x14..], 125_000);
        BinaryPrimitives.WriteUInt32LittleEndian(rec[RuntimePcfPacket.V2RuntimeOverrideRelativeOffset..], 0);

        Assert.IsNull(RuntimePcfPacket.ReadBank0Summary(packet), "Strict Bank 0 reader must reject selector = 8.");
        var summary = RuntimePcfPacket.ReadUnoverriddenBank0Summary(packet);
        Assert.IsNotNull(summary);
        Assert.AreEqual(140_000u, summary.TotalMw);
        Assert.AreEqual(115_000u, summary.DefaultMw);
        Assert.AreEqual(5_000u, summary.MinMw);
        Assert.AreEqual(125_000u, summary.TargetMw);
        Assert.AreEqual(0u, summary.RuntimeOverrideMw);
    }

    [TestMethod]
    public void RuntimePcfPacket_ReadsBank6AndBank7RuntimeOverrides()
    {
        byte[] bank6 = RuntimePcfPacket.BuildV2GetRequest(RuntimePcfPacket.V2Bank6Type);
        BinaryPrimitives.WriteUInt32LittleEndian(
            bank6.AsSpan(RuntimePcfPacket.V2HeaderBytes + RuntimePcfPacket.V2RuntimeOverrideRelativeOffset),
            95_000);
        Assert.AreEqual(95_000u, RuntimePcfPacket.ReadBank6RuntimeOverrideMw(bank6));
        Assert.IsNull(RuntimePcfPacket.ReadBank7RuntimeOverrideMw(bank6));

        byte[] bank7 = RuntimePcfPacket.BuildV2GetRequest(RuntimePcfPacket.V2Bank7Type);
        BinaryPrimitives.WriteUInt32LittleEndian(
            bank7.AsSpan(RuntimePcfPacket.V2HeaderBytes + RuntimePcfPacket.V2RuntimeOverrideRelativeOffset),
            85_000);
        Assert.AreEqual(85_000u, RuntimePcfPacket.ReadBank7RuntimeOverrideMw(bank7));
        Assert.IsNull(RuntimePcfPacket.ReadBank6RuntimeOverrideMw(bank7));
    }

    [TestMethod]
    public void MainViewModel_PropagatesBaselineAndHigherPriorityOverrideFromGpuPowerCapState()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        var publish = typeof(MainViewModel).GetMethod("PublishGpuPowerCapRange", BindingFlags.NonPublic | BindingFlags.Instance)!;

        var changed = new HashSet<string>();
        vm.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName is not null)
                changed.Add(e.PropertyName);
        };

        var state = new GpuPowerCapState(
            "gpu0",
            MaximumWatts: 140,
            EnforcedMilliwatts: 85_000,
            CapMilliwatts: 95_000,
            ManagedCap: true,
            MinimumWatts: 5,
            UnoverriddenBaselineMilliwatts: 115_000,
            HigherPriorityOverrideMilliwatts: 85_000,
            HigherPriorityOverrideBank: 7);

        publish.Invoke(vm, [state]);

        Assert.AreEqual(115, vm.GpuPolicyBaselineWatts);
        Assert.IsTrue(vm.HasHigherPriorityGpuOverride);
        Assert.Contains("85", vm.GpuOverrideWarningText);
        Assert.DoesNotContain("Bank", vm.GpuOverrideWarningText);
        Assert.Contains(nameof(MainViewModel.GpuPolicyBaselineWatts), changed);
        Assert.Contains(nameof(MainViewModel.HasHigherPriorityGpuOverride), changed);
        Assert.Contains(nameof(MainViewModel.GpuOverrideWarningText), changed);
    }

    [TestMethod]
    public void WindowsRawRmSession_DoesNotUnloadProcessWideNvApiOnDispose()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "PreySense.slnx")))
            dir = dir.Parent;
        Assert.IsNotNull(dir);
        string src = File.ReadAllText(Path.Combine(dir.FullName, "PreySense.GpuPower", "Runtime.Windows", "WindowsRawRmSession.cs"));
        Assert.DoesNotContain("NativeLibrary.Free", src);
        Assert.DoesNotContain("NvAPI_Unload", src);
        string metricsSrc = File.ReadAllText(Path.Combine(dir.FullName, "PreySense.GpuPower", "Windows", "NativeGpuMetrics.cs"));
        Assert.DoesNotContain("NVIDIA.Unload", metricsSrc);
    }

    [TestMethod]
    public void NonErm4System_DefaultsGpuPowerCapToMaxVbiosAcrossAllModesAndGames()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        vm.TuningConfigurationReader = () => new PreySenseConfig
        {
            Tuning = new() { Erm4GpuProfilesSupported = false }
        };

        for (int modeIndex = 0; modeIndex < 5; modeIndex++)
            Assert.IsNull(vm.ResolveDefaultGpuPowerCapTarget(modeIndex, customWatts: null));

        Assert.AreEqual(95, vm.ResolveDefaultGpuPowerCapTarget(2, customWatts: 95));

        var game = new GameProfile { PowerMode = 1 };
        Assert.IsNull(vm.GetGameGpuCapTarget(game));

        var state = new GpuPowerCapState("gpu0", MaximumWatts: 150, EnforcedMilliwatts: 115_000, CapMilliwatts: null, ManagedCap: false);
        typeof(MainViewModel).GetMethod("PublishGpuPowerCapRange", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [state]);

        for (int modeIndex = 0; modeIndex < 5; modeIndex++)
            Assert.AreEqual(150, vm.ResolveDefaultGpuPowerCapTarget(modeIndex, customWatts: null));
        Assert.AreEqual(150, vm.GetGameGpuCapTarget(game));
    }

    [TestMethod]
    public void Erm4System_RetainsPerModeFactoryBaselinesForGpuPowerCap()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        vm.TuningConfigurationReader = () => new PreySenseConfig
        {
            Tuning = new()
            {
                Erm4GpuProfilesSupported = true,
                FactoryDefaults = new()
                {
                    ["Quiet"] = new() { CpuPl1Watts = 25, CpuPl2Watts = 35, TauSeconds = 28, GpuWatts = 60 },
                    ["Eco"] = new() { CpuPl1Watts = 25, CpuPl2Watts = 35, TauSeconds = 28, GpuWatts = 65 },
                    ["Balanced"] = new() { CpuPl1Watts = 35, CpuPl2Watts = 55, TauSeconds = 28, GpuWatts = 115 },
                    ["Performance"] = new() { CpuPl1Watts = 45, CpuPl2Watts = 70, TauSeconds = 28, GpuWatts = 130 },
                    ["Turbo"] = new() { CpuPl1Watts = 55, CpuPl2Watts = 80, TauSeconds = 28, GpuWatts = 140 }
                }
            }
        };

        var state = new GpuPowerCapState("gpu0", MaximumWatts: 150, EnforcedMilliwatts: 115_000, CapMilliwatts: null, ManagedCap: false);
        typeof(MainViewModel).GetMethod("PublishGpuPowerCapRange", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [state]);

        Assert.AreEqual(65, vm.ResolveDefaultGpuPowerCapTarget(0, customWatts: null));
        Assert.AreEqual(60, vm.ResolveDefaultGpuPowerCapTarget(1, customWatts: null));
        Assert.AreEqual(115, vm.ResolveDefaultGpuPowerCapTarget(2, customWatts: null));
        Assert.AreEqual(140, vm.ResolveDefaultGpuPowerCapTarget(4, customWatts: null));
        Assert.AreEqual(100, vm.ResolveDefaultGpuPowerCapTarget(2, customWatts: 100));
    }

    [TestMethod]
    public void ObservedGpuPowerCapIsNotOwned()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);

        Assert.IsFalse(vm.HasActiveGpuPowerCap);

        var leftover = new GpuPowerCapState("gpu0", MaximumWatts: 140, EnforcedMilliwatts: 90_000, CapMilliwatts: 90_000, ManagedCap: false);
        typeof(MainViewModel).GetMethod("PublishGpuPowerCapRange", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [leftover]);

        Assert.IsFalse(vm.HasActiveGpuPowerCap);
        typeof(MainViewModel).GetField("_ownedGpuPowerCap", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, leftover with { ManagedCap = true });
        Assert.IsTrue(vm.HasActiveGpuPowerCap);
        typeof(MainViewModel).GetField("_ownedGpuPowerCap", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, null);

        var cleared = new GpuPowerCapState("gpu0", MaximumWatts: 140, EnforcedMilliwatts: 115_000, CapMilliwatts: null, ManagedCap: false);
        typeof(MainViewModel).GetMethod("PublishGpuPowerCapRange", BindingFlags.NonPublic | BindingFlags.Instance)!
            .Invoke(vm, [cleared]);

        Assert.IsFalse(vm.HasActiveGpuPowerCap);
    }

    [TestMethod]
    public void RefreshGpuPowerCapAsync_CoalescesInFlightReadsAndSkipsWhenDisposed()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        var tcs = new TaskCompletionSource();
        typeof(MainViewModel).GetField("_gpuPowerCapRefreshTask", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, tcs.Task);

        Assert.AreSame(tcs.Task, vm.RefreshGpuPowerCapAsync());

        typeof(MainViewModel).GetField("_disposed", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, true);
        Assert.IsTrue(vm.RefreshGpuPowerCapAsync().IsCompletedSuccessfully);
        tcs.SetResult();
    }

    [TestMethod]
    public void ModeGpuPowerControlExposesFiveWattSlider()
    {
        string root = TestRepoPaths.FindRepoRoot();
        string xaml = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml"));
        Assert.Contains("GPU_Power_Limit", xaml);
        Assert.Contains("SwitchApplyGpuLimits", xaml);
        Assert.Contains("BorderGpuPowerLimit", xaml);
        Assert.Contains("<controls:SettingSliderRow x:Name=\"RowGpuPowerCap\" Title=\"{loc:Translate Power_Limit}\"", xaml);
        Assert.Contains("TickFrequency=\"5\"", xaml);
        Assert.Contains("StepIncrement=\"5\"", xaml);
        Assert.Contains("ShowStepper=\"True\"", xaml);
        Assert.DoesNotContain("RowGpuFactoryPower", xaml);
        Assert.DoesNotContain("SliderPlatformPowerOffset", xaml);
        Assert.DoesNotContain("SliderGpuDelta", xaml);
        Assert.DoesNotContain("SliderGpuDynamicBoost", xaml);
    }

    [TestMethod]
    public void SnapToFiveWatts_RoundsAndClampsToSupportedRange()
    {
        Assert.AreEqual(95, MainViewModel.SnapToFiveWatts(93, 5, 140));
        Assert.AreEqual(95, MainViewModel.SnapToFiveWatts(97, 5, 140));
        Assert.AreEqual(5, MainViewModel.SnapToFiveWatts(2, 5, 140));
        Assert.AreEqual(140, MainViewModel.SnapToFiveWatts(142, 5, 140));
    }

    [TestMethod]
    public void OldCapsBelowFiveWattsAreClamped()
    {
        var profile = new ModeTuningConfig { GpuPowerCapWatts = 3 };
        Assert.AreEqual(5, profile.GpuPowerCapWatts);
    }

    [TestMethod]
    public void PublishGpuPowerCapRange_NotifiesOnSameAdapterEnforcedOrCapChange()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        var publish = typeof(MainViewModel).GetMethod("PublishGpuPowerCapRange", BindingFlags.NonPublic | BindingFlags.Instance)!;

        int notifications = 0;
        vm.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(MainViewModel.GpuPowerCapState))
                notifications++;
        };

        var initial = new GpuPowerCapState("gpu0", 140, 140000, null, false);
        var updated = new GpuPowerCapState("gpu0", 140, 95000, 95000, true);
        publish.Invoke(vm, [initial]);
        publish.Invoke(vm, [updated]);

        Assert.AreEqual(updated, vm.GpuPowerCapState);
        Assert.AreEqual(2, notifications);
    }

    [TestMethod]
    public void ModeSettingsWindow_SubscribesToGpuPowerCapStateChanges()
    {
        string cs = File.ReadAllText(Path.Combine(TestRepoPaths.FindRepoRoot(), "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml.cs"));
        Assert.Contains("nameof(MainViewModel.GpuPowerCapState)", cs);
    }

    [TestMethod]
    public void RuntimePcfPacket_SleepSafePacketsHaveValidHeaderAndTarget()
    {
        byte[] setPacket = RuntimePcfPacket.PrepareSleepSafeBank5RuntimeOverride(100_000);
        Assert.HasCount(RuntimePcfPacket.V2Bytes, setPacket);
        Assert.AreEqual(1u, BinaryPrimitives.ReadUInt32LittleEndian(setPacket));
        Assert.AreEqual(RuntimePcfPacket.V2Version, BinaryPrimitives.ReadUInt32LittleEndian(setPacket.AsSpan(4)));
        Assert.AreEqual((byte)1, setPacket[RuntimePcfPacket.V2HeaderBytes]);
        Assert.AreEqual(RuntimePcfPacket.V2Bank5Type, setPacket[RuntimePcfPacket.V2HeaderBytes + 0x22]);
        Assert.AreEqual(100_000u, RuntimePcfPacket.ReadBank5RuntimeOverrideMw(setPacket));

        byte[] clearPacket = RuntimePcfPacket.PrepareSleepSafeBank5RuntimeClear();
        Assert.HasCount(RuntimePcfPacket.V2Bytes, clearPacket);
        Assert.AreEqual(RuntimePcfPacket.ClearOverrideSentinel, RuntimePcfPacket.ReadBank5RuntimeOverrideMw(clearPacket));

        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => RuntimePcfPacket.PrepareSleepSafeBank5RuntimeOverride(0));
        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => RuntimePcfPacket.PrepareSleepSafeBank5RuntimeOverride(uint.MaxValue));
    }

    [TestMethod]
    public async Task RuntimeClient_SleepSafeSetAndClearNeverCallReadAsync()
    {
        var initial = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 115m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 0u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        using var transport = new FakeSleepSafeRuntimeTransport(initial, throwOnRead: true);
        var client = new RuntimeClient(transport, new FakeRuntimeRecovery(), RuntimePath.PcfUpstream);
        var context = new SleepSafePcfContext("gpu0", "00000000:01:00.0", "nvlddmkm", "621.47", "95.00",
            5m, 180m, 0u, DateTimeOffset.UtcNow);

        var setResult = await client.ApplySleepSafeAuthorizedAsync(context, 100m, CancellationToken.None);
        Assert.AreEqual(RuntimeState.Verified, setResult.State);
        Assert.IsTrue(setResult.AppliedInD3);
        Assert.AreEqual(100_000u, setResult.RequestedMw);
        Assert.AreEqual(1, transport.SleepSafeSetCalls);
        Assert.AreEqual(0, transport.ReadCalls);

        var clearResult = await client.ClearSleepSafeAuthorizedAsync(context, CancellationToken.None);
        Assert.AreEqual(RuntimeState.Verified, clearResult.State);
        Assert.IsTrue(clearResult.AppliedInD3);
        Assert.AreEqual(1, transport.SleepSafeClearCalls);
        Assert.AreEqual(0, transport.ReadCalls);

        var outOfRange = await client.ApplySleepSafeAuthorizedAsync(context, 200m, CancellationToken.None);
        Assert.AreEqual(RuntimeState.ExternalConstraint, outOfRange.State);
        Assert.IsFalse(outOfRange.AppliedInD3);
    }

    [TestMethod]
    public void GpuPowerCap_QualifiesInD0AppliesAndClearsInD3AndExpiresOnLifetime()
    {
        var initial = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 115m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 0u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var clock = new TestTimeProvider(new DateTimeOffset(2026, 12, 1, 0, 0, 0, TimeSpan.Zero));
        var transport = new FakeSleepSafeRuntimeTransport(initial);
        var controller = new GpuPowerCap(allowWake =>
        {
            transport.ThrowOnRead = !allowWake;
            return transport;
        }, clock);

        var readState = controller.Read(allowWake: true);
        Assert.AreEqual("gpu0", readState.AdapterId);
        Assert.IsNotNull(controller.QualifiedContext);
        Assert.AreEqual(0u, controller.QualifiedContext.OriginalBank5OverrideMw);

        var d3Applied = controller.TryApplySleepSafe(100, out bool awake, out bool stale);
        Assert.IsNotNull(d3Applied);
        Assert.IsFalse(awake);
        Assert.IsFalse(stale);
        Assert.IsTrue(d3Applied.ManagedCap);
        Assert.AreEqual(100_000, d3Applied.CapMilliwatts);
        Assert.AreEqual(1, transport.SleepSafeSetCalls);

        bool d3Cleared = controller.TryReleaseSleepSafe(d3Applied, out awake, out stale);
        Assert.IsTrue(d3Cleared);
        Assert.IsFalse(awake);
        Assert.IsFalse(stale);
        Assert.AreEqual(1, transport.SleepSafeClearCalls);

        clock.Advance(GpuPowerCap.QualifiedContextLifetime + TimeSpan.FromMinutes(1));
        Assert.IsNull(controller.QualifiedContext);
        Assert.IsNull(controller.TryApplySleepSafe(100, out _, out stale));
        Assert.IsTrue(stale);
    }

    [TestMethod]
    public void GpuPowerCap_NonZeroOriginalBaselineBlocksSleepSafeClear()
    {
        var initial = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 95m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 95_000u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(initial);
        var controller = new GpuPowerCap(_ => transport);

        var readState = controller.Read(allowWake: true);
        Assert.AreEqual(95_000u, controller.QualifiedContext!.OriginalBank5OverrideMw);
        Assert.IsFalse(controller.TryReleaseSleepSafe(readState, out _, out bool stale));
        Assert.IsTrue(stale);
        Assert.AreEqual(0, transport.SleepSafeClearCalls);
    }

    [TestMethod]
    public void MainViewModel_SleepSafeD3SetAndClearVerifyOnNaturalD0()
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 115m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 0u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs);
        var controller = new GpuPowerCap(_ => transport);
        var hw = new FakeSleepSafeHardwareService { PowerState = 1, PowerMode = 0x01 };
        var vm = CreateSleepSafeViewModel(hw, controller);

        // 1. Qualify in D0
        var initial = controller.Read(allowWake: true);
        UpdateGpuPowerState(vm, initial);

        // 2. GPU enters D3; apply 100 W without waking
        hw.PowerState = 4;
        transport.ThrowOnRead = true;
        InvokeApplyModeGpuPowerCap(vm, 100, mode: 0x01, allowWake: false);

        Assert.AreEqual(1, transport.SleepSafeSetCalls);
        Assert.IsTrue(vm.HasActiveGpuPowerCap);
        Assert.IsNotNull(vm.PendingD0Verification);
        Assert.AreEqual(100_000, vm.PendingD0Verification.ExpectedCapMilliwatts);
        Assert.IsFalse(vm.VerifyPendingD0Once()); // still in D3

        // 3. GPU naturally wakes to D0; verify Bank 5 + enforced readback
        hw.PowerState = 1;
        transport.ThrowOnRead = false;
        transport.CurrentObservation = obs with { PcfRuntimeMw = 100_000u, EnforcedWatts = 100m };
        Assert.IsTrue(vm.VerifyPendingD0Once());
        Assert.IsNull(vm.PendingD0Verification);
        Assert.AreEqual(100_000, vm.GpuPowerCapState?.CapMilliwatts);

        // 4. GPU returns to D3; clear override on mode/source change without waking
        hw.PowerState = 4;
        transport.ThrowOnRead = true;
        InvokeApplyModeGpuPowerCap(vm, null, mode: 0x01, allowWake: false);

        Assert.AreEqual(1, transport.SleepSafeClearCalls);
        Assert.IsFalse(vm.HasActiveGpuPowerCap);
        Assert.IsNotNull(vm.PendingD0Verification);
        Assert.IsTrue(vm.PendingD0Verification.IsClear);

        // 5. GPU naturally wakes to D0; verify clear
        hw.PowerState = 1;
        transport.ThrowOnRead = false;
        transport.CurrentObservation = obs with { PcfRuntimeMw = 0u, EnforcedWatts = 115m };
        Assert.IsTrue(vm.VerifyPendingD0Once());
        Assert.IsNull(vm.PendingD0Verification);
        Assert.IsNull(vm.GpuPowerCapState?.CapMilliwatts);
    }

    [TestMethod]
    [DataRow(0u, true, false)]
    [DataRow(80_000u, true, false)]
    [DataRow(80_000u, true, true)]
    [DataRow(85_000u, false, false)]
    public void MainViewModel_SleepSafeMismatchOnNaturalD0ReappliesOnlyOverEmptyOrPreviouslyOwnedCap(
        uint observedMilliwatts, bool shouldApply, bool replaceStagedTarget)
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 115m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 0u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs);
        var controller = new GpuPowerCap(_ => transport);
        var hw = new FakeSleepSafeHardwareService { PowerState = 1, PowerMode = 0x01 };
        var vm = CreateSleepSafeViewModel(hw, controller);

        InvokeApplyModeGpuPowerCap(vm, 80, mode: 0x01, allowWake: false);
        Assert.AreEqual(1, transport.D0SetCalls);
        hw.PowerState = 4;
        transport.ThrowOnRead = true;
        if (replaceStagedTarget)
            InvokeApplyModeGpuPowerCap(vm, 90, mode: 0x01, allowWake: false);
        InvokeApplyModeGpuPowerCap(vm, 100, mode: 0x01, allowWake: false);
        Assert.AreEqual(replaceStagedTarget ? 2 : 1, transport.SleepSafeSetCalls);

        // Natural D0 may see a reset bank, the previous owned cap, or another writer.
        hw.PowerState = 1;
        transport.ThrowOnRead = false;
        transport.CurrentObservation = obs with { PcfRuntimeMw = observedMilliwatts };

        Assert.IsTrue(vm.VerifyPendingD0Once());
        Assert.AreEqual(shouldApply ? 2 : 1, transport.D0SetCalls);
        Assert.IsNull(vm.PendingD0Verification);
        Assert.AreEqual(shouldApply ? 100_000 : (int)observedMilliwatts, vm.GpuPowerCapState?.CapMilliwatts);
        Assert.AreEqual(shouldApply, vm.HasActiveGpuPowerCap);
    }

    [TestMethod]
    public void MainViewModel_DisplayRevisionChangeInvalidatesSleepSafeContext()
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 115m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 0u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs);
        var controller = new GpuPowerCap(_ => transport);
        var hw = new FakeSleepSafeHardwareService { PowerState = 1, PowerMode = 0x01 };
        var vm = CreateSleepSafeViewModel(hw, controller);

        UpdateGpuPowerState(vm, controller.Read(allowWake: true));
        typeof(MainViewModel).GetField("_gpuDisplayRevision", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, 42);
        hw.PowerState = 4;

        InvokeApplyModeGpuPowerCap(vm, 100, mode: 0x01, allowWake: false);

        Assert.AreEqual(0, transport.SleepSafeSetCalls);
        Assert.IsNull(vm.PendingD0Verification);
    }

    [TestMethod]
    public void ApplyModeGpuPowerCap_AllowWakeFalse_DoesNotInvokeTransportWhenAsleepAndUnqualified()
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 115m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 0u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs, throwOnRead: true);
        bool? requestedAllowWake = null;
        var controller = new GpuPowerCap(allowWake =>
        {
            requestedAllowWake = allowWake;
            return transport;
        });
        var hw = new FakeSleepSafeHardwareService { PowerState = 4, PowerMode = 0x01 };
        var vm = CreateSleepSafeViewModel(hw, controller);

        InvokeApplyModeGpuPowerCap(vm, 100, mode: 0x01, allowWake: false);
        typeof(MainViewModel).GetField("_ownedGpuPowerCap", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, new GpuPowerCapState("gpu0", 180, 100000, 100000, true));
        InvokeApplyModeGpuPowerCap(vm, null, mode: 0x01, allowWake: false);

        Assert.IsNull(requestedAllowWake);
        Assert.AreEqual(0, transport.ReadCalls);
        Assert.AreEqual(0, transport.D0SetCalls);
        Assert.AreEqual(0, transport.SleepSafeSetCalls);
        Assert.AreEqual(0, transport.SleepSafeClearCalls);
    }

    [TestMethod]
    public void GameLaunch_ReplacesDesktopCapWithSelectedModeCapAndReleasesItForSystemDefaults()
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            200m, null, null, null, 115m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 0u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs);
        var controller = new GpuPowerCap(_ => transport);
        var hw = new FakeSleepSafeHardwareService { PowerState = 1, PowerMode = 4 };
        var vm = CreateSleepSafeViewModel(hw, controller);
        var config = new PreySenseConfig();
        config.Tuning.Turbo.GpuPowerCapWatts = 150;
        vm.TuningConfigurationReader = () => config;
        typeof(MainViewModel).GetField("_isHardwareTuningEnabled", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(vm, true);
        UpdateGpuPowerState(vm, controller.Read(allowWake: true));
        InvokeApplyModeGpuPowerCap(vm, 180, mode: 4, allowWake: false);
        Assert.AreEqual(180_000u, transport.CurrentObservation.PcfRuntimeMw);

        hw.PowerMode = 5;
        var game = new GameProfile { PowerMode = 5, ApplyGpuLimits = false, GpuPowerCapWatts = 110 };
        Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out var plan, out var error), error);
        var applied = vm.ExecuteGameTuningPlan(plan);
        Assert.IsTrue(applied.Success, applied.Status);
        Assert.AreEqual(150_000u, transport.CurrentObservation.PcfRuntimeMw);

        config.Tuning.Turbo.GpuPowerCapWatts = null;
        Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out plan, out error), error);
        var released = vm.ExecuteGameTuningPlan(plan);
        Assert.IsTrue(released.Success, released.Status);
        Assert.AreEqual(0u, transport.CurrentObservation.PcfRuntimeMw);
    }

    [TestMethod]
    public void MainViewModel_GameExitProtectionDefersD0PowerCapApplyAndVerification()
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 115m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 0u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs);
        var controller = new GpuPowerCap(_ => transport);
        var hw = new FakeSleepSafeHardwareService { PowerState = 1, PowerMode = 0x01 };
        var vm = CreateSleepSafeViewModel(hw, controller);
        UpdateGpuPowerState(vm, controller.Read(allowWake: true));
        hw.PowerState = 4;
        InvokeApplyModeGpuPowerCap(vm, 100, mode: 0x01, allowWake: false);
        Assert.IsNotNull(vm.PendingD0Verification);

        hw.PowerState = 1;
        var protection = typeof(MainViewModel).GetField("_gameExitRestoreInProgress",
            BindingFlags.NonPublic | BindingFlags.Instance)!;
        protection.SetValue(vm, 1);
        int reads = transport.ReadCalls;
        Assert.IsFalse(vm.VerifyPendingD0Once());
        Assert.IsNotNull(vm.PendingD0Verification);
        InvokeApplyModeGpuPowerCap(vm, 90, mode: 0x01, allowWake: false);
        Assert.AreEqual(reads, transport.ReadCalls);
        Assert.AreEqual(0, transport.D0SetCalls);

        protection.SetValue(vm, 0);
        InvokeApplyModeGpuPowerCap(vm, 90, mode: 0x01, allowWake: false);
        Assert.AreEqual(1, transport.D0SetCalls);
        Assert.AreEqual(90_000, vm.GpuPowerCapState?.CapMilliwatts);
    }

    [TestMethod]
    public void GpuPowerCap_ReleaseReturnsVerifiedObservationWithoutExtraRead()
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 100m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 100_000u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs);
        var controller = new GpuPowerCap(_ => transport);
        var owned = controller.Read() with { ManagedCap = true };
        int reads = transport.ReadCalls;
        var released = controller.Release(owned);
        Assert.IsNotNull(released);
        Assert.IsNull(released.CapMilliwatts);
        Assert.IsFalse(released.ManagedCap);
        Assert.AreEqual(reads + 3, transport.ReadCalls);
    }

    [TestMethod]
    public void DeferredDesktopPowerCapPreservesAnotherWritersCap()
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 105m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 105_000u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs);
        var controller = new GpuPowerCap(_ => transport);
        var formerOwner = new GpuPowerCapState("gpu0", 180, 100_000, 100_000, true);

        Assert.AreEqual(105_000, controller.Release(formerOwner)?.CapMilliwatts);
        var restored = controller.Apply(90, owned: formerOwner, preserveExternalCap: true);
        Assert.AreEqual(105_000, restored.CapMilliwatts);
        Assert.IsFalse(restored.ManagedCap);
        Assert.AreEqual(0, transport.D0SetCalls);
        Assert.AreEqual(105_000u, transport.CurrentObservation.PcfRuntimeMw);
    }

    [TestMethod]
    [DataRow(null, 0u)]
    [DataRow(90, 90_000u)]
    public async Task ShutdownDrainsDeferredDesktopPowerCap(int? desktopWatts, uint expectedMilliwatts)
    {
        var obs = new RuntimeObservation("gpu0", "RTX Laptop", "621.47", "95.00",
            180m, null, null, null, 100m, null, null, new RuntimeQualification(true, "qualified"),
            "fixture", PcfRuntimeMw: 100_000u, MinimumWatts: 5m, Bdf: "00000000:01:00.0", DriverBinding: "nvlddmkm");
        var transport = new FakeSleepSafeRuntimeTransport(obs);
        var controller = new GpuPowerCap(_ => transport);
        var hw = new FakeSleepSafeHardwareService { PowerState = 1, PowerMode = 0x01 };
        var vm = CreateSleepSafeViewModel(hw, controller);
        typeof(MainViewModel).GetField("_ownedGpuPowerCap", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, controller.Read() with { ManagedCap = true });
        typeof(MainViewModel).GetField("_gameExitRestoreInProgress", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, 1);

        InvokeApplyModeGpuPowerCap(vm, desktopWatts, mode: 0x01, allowWake: false);
        Assert.AreEqual(100_000u, transport.CurrentObservation.PcfRuntimeMw);

        hw.PowerState = 4;
        Assert.IsFalse(await vm.RestoreDeferredGpuPowerCapOnShutdownAsync(CancellationToken.None));
        Assert.AreEqual(100_000u, transport.CurrentObservation.PcfRuntimeMw);
        hw.PowerState = 1;
        Assert.IsTrue(await vm.RestoreDeferredGpuPowerCapOnShutdownAsync(CancellationToken.None));
        Assert.AreEqual(expectedMilliwatts, transport.CurrentObservation.PcfRuntimeMw);
    }

    private static MainViewModel CreateSleepSafeViewModel(FakeSleepSafeHardwareService hw, GpuPowerCap controller)
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_hw", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(vm, hw);
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        typeof(MainViewModel).GetField("_currentPowerSource", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, PowerSourceKind.Ac);
        typeof(MainViewModel).GetField("_modeSwitchGate", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, new SemaphoreSlim(1, 1));
        typeof(MainViewModel).GetField("_deferredGpuPowerCapGate", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, new object());
        vm.TuningConfigurationReader = () => new PreySenseConfig();
        vm.GpuPowerCapProvider = () => controller;
        return vm;
    }

    private static void InvokeApplyModeGpuPowerCap(MainViewModel vm, int? watts, byte mode, bool allowWake) =>
        typeof(MainViewModel).GetMethod("ApplyModeGpuPowerCap", BindingFlags.NonPublic | BindingFlags.Instance,
                null, [typeof(int?), typeof(byte), typeof(bool)], null)!
            .Invoke(vm, [watts, mode, allowWake]);

    private sealed class FakeRuntimeTransport(RuntimeObservation observation) : IRuntimeTransport
    {
        public RuntimeObservation? AfterWrite { get; init; }
        public Task<RuntimeObservation> ReadAsync(string? identity, CancellationToken token) => Task.FromResult(observation);
        public Task SetPcfRuntimeAsync(string identity, uint target, CancellationToken token)
        {
            observation = AfterWrite ?? observation;
            return Task.CompletedTask;
        }
        public Task ClearPcfRuntimeAsync(string identity, CancellationToken token) => SetPcfRuntimeAsync(identity, 0, token);
        public Task SetRawF7Async(string identity, uint target, CancellationToken token) => Task.CompletedTask;
        public void Dispose() { }
    }

    private sealed class FakeRuntimeRecovery : IRuntimeRecovery
    {
        public RecoveryAssessment Inspect() => new(default, "ok");
        public void Prepare(string identity, uint target, RuntimeObservation original) { }
        public void Record(RuntimeState state, string details) { }
    }

    private sealed class TestTimeProvider(DateTimeOffset utcNow) : TimeProvider
    {
        private DateTimeOffset _utcNow = utcNow;
        public void Advance(TimeSpan delta) => _utcNow = _utcNow.Add(delta);
        public override DateTimeOffset GetUtcNow() => _utcNow;
    }

    private sealed class FakeSleepSafeRuntimeTransport(RuntimeObservation initial, bool throwOnRead = false) : IRuntimeTransport
    {
        public RuntimeObservation CurrentObservation { get; set; } = initial;
        public RuntimeObservation? AfterWrite { get; set; }
        public bool ThrowOnRead { get; set; } = throwOnRead;
        public bool SimulateAdapterAwakeInD3 { get; set; }
        public int ReadCalls { get; private set; }
        public int D0SetCalls { get; private set; }
        public int SleepSafeSetCalls { get; private set; }
        public int SleepSafeClearCalls { get; private set; }

        public Task<RuntimeObservation> ReadAsync(string? identity, CancellationToken token)
        {
            ReadCalls++;
            if (ThrowOnRead)
                throw new InvalidOperationException("ReadAsync must not be called during sleep-safe D3 write.");
            return Task.FromResult(CurrentObservation);
        }

        public Task SetPcfRuntimeAsync(string identity, uint target, CancellationToken token)
        {
            D0SetCalls++;
            CurrentObservation = AfterWrite ?? CurrentObservation with { PcfRuntimeMw = target, EnforcedWatts = target / 1000m };
            return Task.CompletedTask;
        }

        public Task ClearPcfRuntimeAsync(string identity, CancellationToken token)
        {
            CurrentObservation = AfterWrite ?? CurrentObservation with { PcfRuntimeMw = 0u };
            return Task.CompletedTask;
        }

        public Task<SleepSafeWriteResult> SetPcfRuntimeSleepSafeAsync(SleepSafePcfContext context, uint targetMw, CancellationToken token)
        {
            if (SimulateAdapterAwakeInD3)
                return Task.FromResult(new SleepSafeWriteResult(RuntimeState.RejectedNoMutation, "awake", targetMw, false, true));
            SleepSafeSetCalls++;
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.Verified, "applied in D3", targetMw, true, false));
        }

        public Task<SleepSafeWriteResult> ClearPcfRuntimeSleepSafeAsync(SleepSafePcfContext context, CancellationToken token)
        {
            if (SimulateAdapterAwakeInD3)
                return Task.FromResult(new SleepSafeWriteResult(RuntimeState.RejectedNoMutation, "awake", null, false, true));
            SleepSafeClearCalls++;
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.Verified, "cleared in D3", null, true, false));
        }

        public Task SetRawF7Async(string identity, uint target, CancellationToken token) => Task.CompletedTask;
        public void Dispose() { }
    }

    private sealed class FakeSleepSafeHardwareService : IHardwareService
    {
        public int? PowerState { get; set; } = 1;
        public byte PowerMode { get; set; } = 0x01;
        public PowerSourceKind GetPowerSource() => PowerSourceKind.Ac;
        public int? GetNvidiaDisplayPowerState() => PowerState;
        public byte CurrentPowerMode => PowerMode;
        public bool TryGetPowerMode(out byte mode) { mode = PowerMode; return true; }
        public bool SetPowerMode(byte mode) { PowerMode = mode; return true; }
        public event EventHandler<byte>? PowerModeChanged { add { } remove { } }
        public bool SetFanMode(byte cpuMode, byte gpuMode) => true;
        public bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage) => true;
        public int GetBatteryChargeLimit() => 1;
        public bool SetBatteryChargeLimit(int limitMode) => true;
        public int? GetGpuMuxMode() => 1;
        public bool SetGpuMuxMode(int muxMode) => true;
        public bool IsBiosDiscreteGpuActive => false;
        public bool IsDdsAvailable => true;
        public bool IsDdsSupported() => true;
        public DdsStatus? GetDdsStatus() => null;
        public bool HasDdsBlockers() => false;
        public (bool Success, string Message) SetDdsMode(DdsDisplayMode mode) => (true, string.Empty);
        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4) { }
        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4, byte brightness) { }
        public void SetRgbHardwareEffect(int mode, byte r, byte g, byte b, byte brightness, byte speed, byte direction) { }
        public void SetCoverLogoLighting(int mode, Color color, byte brightness, byte speed, bool enabled = true) { }
        public bool SetLcdOverdrive(bool enable) => true;
        public void SetKbdBacklightTimeoutSeconds(int seconds) { }
        public int GetUsbChargingLevel() => 0;
        public void SetUsbChargingLevel(int percent) { }
        public int GetDisplayRefreshRate() => 240;
        public bool SetDisplayRefreshRate(int hz) => true;
        public List<int> GetSupportedRefreshRates() => [60, 240];
    }
}
