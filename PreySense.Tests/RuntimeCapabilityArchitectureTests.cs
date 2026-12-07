using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Threading.Tasks;
using System.Windows.Threading;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Gpu;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class RuntimeCapabilityArchitectureTests
{
    [TestInitialize]
    public void ResetCaches() => AcerEramRegion.Reset();

    private sealed class FakePhysicalMemory : IPhysicalMemoryByteAccess
    {
        public Dictionary<ulong, byte> Bytes { get; } = new();
        public Func<ulong, byte>? ReadOverride { get; set; }
        public bool FailReads { get; set; }
        public int WriteCount { get; private set; }
        public List<(ulong Address, byte Value)> Writes { get; } = new();

        public bool ReadPhysicalByte(ulong physicalAddress, out byte value)
        {
            if (FailReads)
            {
                value = 0;
                return false;
            }
            if (ReadOverride is not null)
            {
                value = ReadOverride(physicalAddress);
                return true;
            }
            return Bytes.TryGetValue(physicalAddress, out value);
        }

        public bool WritePhysicalByte(ulong physicalAddress, byte value)
        {
            WriteCount++;
            Writes.Add((physicalAddress, value));
            Bytes[physicalAddress] = value;
            return true;
        }

        public void Dispose() { }
    }

    [TestMethod]
    public void RuntimeCapabilityMappings_MapAllLegacyEnumsCleanly()
    {
        Assert.AreEqual(RuntimeCapabilityState.Available, CapabilitySupportState.Supported.ToRuntimeState());
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, CapabilitySupportState.Detecting.ToRuntimeState());
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, CapabilitySupportState.Unknown.ToRuntimeState());
        Assert.AreEqual(RuntimeCapabilityState.Unavailable, CapabilitySupportState.Unsupported.ToRuntimeState());

        var detectingDesc = CapabilitySupportState.Detecting.ToRuntimeCapability();
        Assert.IsTrue(detectingDesc.IsDetecting);
        Assert.AreEqual(CapabilitySupportState.Detecting, detectingDesc.ToCapabilitySupportState());
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown, detectingDesc.ToDiagnosticStatus());

        var gpuPending = new GpuModeState(GpuModeAvailability.Pending, "Detecting...");
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, gpuPending.RuntimeState);
        Assert.AreEqual(GpuModeAvailability.Pending, GpuModeState.FromRuntimeState(gpuPending.ToDescriptor()));

        var gpuUnavailable = new GpuModeState(GpuModeAvailability.Unavailable, "dGPU asleep");
        var gpuUnavailableDesc = gpuUnavailable.ToDescriptor();
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, gpuUnavailableDesc.State);
        Assert.IsTrue(gpuUnavailableDesc.CanRetryProbe);
        Assert.AreEqual(GpuModeAvailability.Unavailable, GpuModeState.FromRuntimeState(gpuUnavailableDesc));

        var gpuUnsupported = new GpuModeState(GpuModeAvailability.Unsupported, "No MUX");
        var gpuUnsupportedDesc = gpuUnsupported.ToDescriptor();
        Assert.IsTrue(gpuUnsupportedDesc.IsPermanentlyUnsupported);
        Assert.AreEqual(GpuModeAvailability.Unsupported, GpuModeState.FromRuntimeState(gpuUnsupportedDesc));

        var diagItem = new DiagnosticCapabilityItem("MuxDds", DiagnosticCapabilityStatus.Unavailable, "dGPU asleep");
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, diagItem.RuntimeState);
    }

    [TestMethod]
    public void FirstInitialization_BeforeProbe_IsTemporarilyInaccessibleAndUnprobed()
    {
        using var vm = new MainViewModel(new MockHardwareService());
        var cap = vm.AdapterPowerLimitCapability;

        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, cap.State);
        Assert.IsFalse(cap.CanWrite);
        Assert.IsFalse(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsNull(vm.AdapterPowerLimitCapabilityState);
    }

    [TestMethod]
    public async Task DiagnosticsFirstInitialization_TransitionsToAvailableWithoutWrites()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;

        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(
            () => memory,
            () => "Predator PHN16S-71",
            () => new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08") { BoardProduct = "FTYPE_ARX" });

        await vm.EnsureAdapterPowerLimitProbedAsync();

        var cap = vm.AdapterPowerLimitCapability;
        Assert.AreEqual(RuntimeCapabilityState.Available, cap.State);
        Assert.IsTrue(cap.IsSupportedHardware);
        Assert.IsTrue(cap.IsWriteQualified);
        Assert.IsTrue(cap.CanWrite);
        Assert.IsTrue(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsTrue(vm.AdapterPowerLimitCapabilityState);
        Assert.AreEqual(0, memory.WriteCount);
    }

    [TestMethod]
    public async Task TemporaryDriverUnavailability_RemainsRetryableAndRecoversWhenDriverReturns()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
        IPhysicalMemoryByteAccess? activeMemory = null;

        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(
            () => activeMemory,
            () => "Predator PHN16S-71",
            () => new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08") { BoardProduct = "FTYPE_ARX" });

        await vm.EnsureAdapterPowerLimitProbedAsync();

        var tempCap = vm.AdapterPowerLimitCapability;
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, tempCap.State);
        Assert.IsTrue(tempCap.IsSupportedHardware);
        Assert.IsTrue(tempCap.CanRetryProbe);
        Assert.IsFalse(tempCap.CanWrite);
        Assert.IsFalse(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsNull(vm.AdapterPowerLimitCapabilityState);

        activeMemory = memory;
        await vm.EnsureAdapterPowerLimitProbedAsync();

        var recoveredCap = vm.AdapterPowerLimitCapability;
        Assert.AreEqual(RuntimeCapabilityState.Available, recoveredCap.State);
        Assert.IsTrue(recoveredCap.CanWrite);
        Assert.IsTrue(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsTrue(vm.AdapterPowerLimitCapabilityState);
    }

    [TestMethod]
    public async Task UnsupportedHardware_SettlesAsPermanentlyUnavailableAndDoesNotReprobe()
    {
        int factoryCalls = 0;
        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () =>
        {
            factoryCalls++;
            return new AdapterPowerLimitService(() => null, () => "Unknown Laptop Model");
        };

        await vm.EnsureAdapterPowerLimitProbedAsync();
        await vm.EnsureAdapterPowerLimitProbedAsync();

        var cap = vm.AdapterPowerLimitCapability;
        Assert.AreEqual(RuntimeCapabilityState.Unavailable, cap.State);
        Assert.IsFalse(cap.IsSupportedHardware);
        Assert.IsFalse(cap.IsWriteQualified);
        Assert.IsFalse(cap.CanRetryProbe);
        Assert.IsTrue(cap.IsPermanentlyUnsupported);
        Assert.IsTrue(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsFalse(vm.AdapterPowerLimitCapabilityState);
        Assert.AreEqual(1, factoryCalls, "Permanently unsupported hardware must not be repeatedly probed.");
    }

    [TestMethod]
    public async Task WriteRejection_UnqualifiedDiscoveryIdentityRemainsRetryableAndNeverWrites()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;

        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(
            () => memory,
            () => "Predator PH16-71",
            () => new FanReferenceIdentity("Predator PH16-71", "V1.20", "1.99") { BoardProduct = "Discovery_RTX" });

        await vm.EnsureAdapterPowerLimitProbedAsync();
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, vm.AdapterPowerLimitCapability.State);
        Assert.IsFalse(vm.AdapterPowerLimitCapability.IsWriteQualified);
        Assert.IsFalse(vm.AdapterPowerLimitCapability.CanWrite);

        var service = new AdapterPowerLimitService(
            () => memory,
            () => "Predator PH16-71",
            () => new FanReferenceIdentity("Predator PH16-71", "V1.20", "1.99") { BoardProduct = "Discovery_RTX" });
        var apply = service.ApplyPreset(230);
        Assert.IsFalse(apply.Success);
        Assert.AreEqual(0, memory.WriteCount);
    }

    [TestMethod]
    public void FailedReadback_RejectsApplyWithMismatchError()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.QuantaNitroActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;

        var service = new AdapterPowerLimitService(() => memory, () => "Nitro ANV15-51");

        // Simulate readback returning a mismatched code (0x00) after write.
        memory.ReadOverride = addr =>
            addr == AdapterPowerLimitService.QuantaNitroActpPhysicalAddress && memory.WriteCount > 0
                ? (byte)0x00
                : AdapterPowerLimitService.Preset230WCode;

        var result = service.ApplyPreset(AdapterPowerLimitService.Preset135WWatts);
        Assert.IsFalse(result.Success);
        StringAssert.Contains(result.Status, "readback mismatch");
        Assert.AreEqual(1, memory.WriteCount);
    }

    [TestMethod]
    public void Restoration_RestoresFactoryDefaultAndVerifiesReadback()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.QuantaNitroActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;

        var service = new AdapterPowerLimitService(() => memory, () => "Nitro ANV15-51");
        int factoryWatts = service.GetFactoryDefaultWatts();

        var restore = service.ApplyPreset(factoryWatts, ratedAdapterConfirmed: true);
        Assert.IsTrue(restore.Success, restore.Status);
        Assert.AreEqual(factoryWatts, restore.ReadbackWatts);
        Assert.AreEqual(AdapterPowerLimitService.Preset135WQuantaCode, memory.Bytes[AdapterPowerLimitService.QuantaNitroActpPhysicalAddress]);
    }

    [TestMethod]
    public void GpuPowerLimitCapability_DistinguishesSupportedTemporarilyInaccessibleFromUnsupported()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        var powerSourceField = typeof(MainViewModel).GetField("_currentPowerSource", BindingFlags.NonPublic | BindingFlags.Instance)!;
        var publish = typeof(MainViewModel).GetMethod("PublishGpuPowerCapRange", BindingFlags.NonPublic | BindingFlags.Instance)!;

        powerSourceField.SetValue(vm, PowerSourceKind.Ac);
        var unsupported = vm.GetGpuPowerLimitCapability(0x01);
        Assert.AreEqual(RuntimeCapabilityState.Unavailable, unsupported.State);
        Assert.IsTrue(unsupported.IsPermanentlyUnsupported);

        var state = new GpuPowerCapState("gpu0", 140, 60_000, null, false, 5, 115_000, 60_000, 6);
        publish.Invoke(vm, [state]);
        var available = vm.GetGpuPowerLimitCapability(0x01);
        Assert.AreEqual(RuntimeCapabilityState.Available, available.State);
        Assert.IsTrue(available.CanWrite);

        powerSourceField.SetValue(vm, PowerSourceKind.Battery);
        var batteryBlocked = vm.GetGpuPowerLimitCapability(0x01);
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, batteryBlocked.State);
        Assert.IsTrue(batteryBlocked.IsSupportedHardware);
        Assert.IsFalse(batteryBlocked.CanWrite);
    }
}
