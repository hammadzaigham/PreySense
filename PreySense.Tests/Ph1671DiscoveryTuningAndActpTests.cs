using System.Runtime.InteropServices;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public sealed class Ph1671DiscoveryTuningAndActpTests
{
    private static readonly FanReferenceIdentity DiscoveryIdentity =
        new("Predator PH16-71", "V1.16", "1.06") { BoardProduct = "Discovery_RTX" };

    // Exact 256-byte ERM4 dump from Probe v1.3.3 issue #106 capture (0xFE708400).
    private static readonly byte[] LivePh1671Erm4 = Convert.FromHexString(
        "5072656461746f722048656c696f73203136ffffffffffffffffffffffffffff" +
        "5072656461746f7220504831362d3731ffffffffffffffffffffffffffffffff" +
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff" +
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff" +
        "ffffffffffffffffffffffffffffffffff020001d78b38aaaa8c389d23389dff" +
        "1937389d000019ff" + // Quiet (0xA0): 55/157W, Tau=56s, GPU 25W
        "2355389d190028ff" + // Balanced (0xA8): 85/157W, Tau=56s, GPU 40W
        "375f389d191937ff" + // Performance (0xB0): 95/157W, Tau=56s, GPU 55W
        "418c389d193c50ff" + // Turbo (0xB8): 140/157W, Tau=56s, GPU 80W
        "14143819050014ff" + // Eco (0xC0): 20/25W, Tau=56s, GPU 20W
        "ffffffffffffffffffffffffffffffffffffffffffffffff" +
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffbbbb");

    [TestInitialize]
    public void ResetStatics()
    {
        AcerEramRegion.Reset();
        AcerErm4Table.Reset();
    }

    [TestCleanup]
    public void CleanupStatics()
    {
        AcerEramRegion.Reset();
        AcerErm4Table.Reset();
    }

    [TestMethod]
    public void LiveErm4AndHostBridgeA702SupportFactoryCalibrationAndCombinedTransaction()
    {
        // Confirm PCI host bridge 8086:A702 rev 01 decodes MCHBAR with Bits42To17 layout.
        Assert.IsTrue(IntelMchbarLayouts.TryDecodeBase(0xA7028086u, 0xFEDC0001u, 0u, out ulong mchbar));
        Assert.AreEqual(0xFEDC0000UL, mchbar);

        var ops = new Ph1671FakeDeviceOps();
        ops.SeedErm4(AcerErm4Table.Phn1671Base, LivePh1671Erm4);
        ops.MchbarBase = mchbar;
        ops.Msrs[CpuPowerLimitController.MSR_RAPL_POWER_UNIT] = 0x000A0E03UL; // 0.125W, 0.0009765625s
        // Seed live 140W PL1 / 157W PL2 with 56s tau in MSR and MMIO.
        ops.Msrs[CpuPowerLimitController.MSR_PKG_POWER_LIMIT] = ((157UL * 8) << 32) | 0x00D80000UL | (140UL * 8) | 0x8000UL;
        ops.MmioDwords[mchbar + CpuPowerLimitController.MMIO_PL1_OFFSET] = 0x00DC8000u | (85u * 8u);
        ops.MmioDwords[mchbar + CpuPowerLimitController.MMIO_PL2_OFFSET] = 0x00018000u | (157u * 8u);

        using var backend = CreateInitializedBackend(ops);
        var calibration = new DriverFactoryCalibration(backend, backend);
        var profiles = calibration.Capture(null, new NonSwitchingModeController());

        Assert.HasCount(5, profiles);
        Assert.AreEqual(55, profiles["Quiet"].CpuPl1Watts);
        Assert.AreEqual(157, profiles["Quiet"].CpuPl2Watts);
        Assert.AreEqual(85, profiles["Balanced"].CpuPl1Watts);
        Assert.AreEqual(157, profiles["Balanced"].CpuPl2Watts);
        Assert.AreEqual(95, profiles["Performance"].CpuPl1Watts);
        Assert.AreEqual(157, profiles["Performance"].CpuPl2Watts);
        Assert.AreEqual(140, profiles["Turbo"].CpuPl1Watts);
        Assert.AreEqual(157, profiles["Turbo"].CpuPl2Watts);
        Assert.AreEqual(20, profiles["Eco"].CpuPl1Watts);
        Assert.AreEqual(25, profiles["Eco"].CpuPl2Watts);
        Assert.AreEqual(56, profiles["Balanced"].TauSeconds);

        var controller = new CpuPowerLimitController(backend);
        var apply = controller.ExecuteCombinedTransaction(
            mchbar,
            pl1Watts: 110,
            pl2Watts: 175,
            pl2Enable: true,
            tauSeconds: 56,
            staticPl1FloorWatts: 140,
            staticPl2FloorWatts: 157);
        Assert.IsTrue(apply.Success, apply.Status);
        Assert.IsTrue(apply.MsrUpdated);
        Assert.IsTrue(apply.MmioUpdated);
        Assert.AreEqual(140u * 8u, (uint)(ops.Msrs[CpuPowerLimitController.MSR_PKG_POWER_LIMIT] & CpuPowerLimitController.MSR_610_PL1_POWER_MASK));
        Assert.AreEqual(175u * 8u, (uint)((ops.Msrs[CpuPowerLimitController.MSR_PKG_POWER_LIMIT] & CpuPowerLimitController.MSR_610_PL2_POWER_MASK) >> 32));
        Assert.AreEqual(110u * 8u, ops.MmioDwords[mchbar + CpuPowerLimitController.MMIO_PL1_OFFSET] & CpuPowerLimitController.MMIO_POWER_MASK);
        Assert.AreEqual(175u * 8u, ops.MmioDwords[mchbar + CpuPowerLimitController.MMIO_PL2_OFFSET] & CpuPowerLimitController.MMIO_POWER_MASK);
    }

    [TestMethod]
    [DataRow("PH16-71", "Discovery_RTX", true)]
    [DataRow("PH18-71", "EQS_RTX", false)]
    public void DiscoveryEcActpReadsAndAppliesQualifiedPresets(string model, string board, bool liveTested)
    {
        var ops = new Ph1671FakeDeviceOps();
        ops.SeedErm4(AcerErm4Table.Phn1671Base, LivePh1671Erm4);
        const ulong eramBase = 0xFE708500UL;
        ops.PhysicalBytes[eramBase + 0x6D] = 0x09; // 330W code in ZGRB-E ROM 0x8168[9]
        ops.PhysicalBytes[eramBase + 0x600 + 0x4D] = 3; // EUBC barrel source
        ops.PhysicalBytes[eramBase + 0x600 + 0x4A] = 3;
        ops.XramBytes[0x1604] = 0x01;
        ops.XramBytes[0x0540] = 0x01;
        ops.XramBytes[0x05DE] = 8064 & 0xFF;
        ops.XramBytes[0x05DF] = (8064 >> 8) & 0xFF;

        using var backend = CreateInitializedBackend(ops);
        Assert.IsTrue(EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(backend, "Predator PH16-71", out ulong resolvedBase, out _));
        Assert.AreEqual(eramBase, resolvedBase);

        var (code, watts) = EcDiagnosticsReader.ReadActpDiagnostic(backend, resolvedBase, "Predator PH16-71");
        Assert.AreEqual((byte?)0x09, code);
        Assert.IsNull(watts);

        var identity = new FanReferenceIdentity($"Predator {model}", EcVersion: "1.06") { BoardProduct = board };
        var actp = new AdapterPowerLimitService(() => backend, () => $"Predator {model}", () => identity);
        Assert.IsTrue(actp.IsKnownActpModelCandidate);
        Assert.IsNotNull(actp.CurrentProfile);
        Assert.AreEqual(liveTested, actp.CurrentProfile.IsLiveTested);
        Assert.AreEqual(model, actp.CurrentProfile.ModelId);
        // Without EC staging updating XRAM 0x05DE (EUBC not full-seeded so inlet=Unknown -> verifyStaging=false),
        // ApplyPreset writes 0x08 to 0xFE70856D and reads back 230 W.
        var applied = actp.ApplyPreset(230);
        Assert.IsTrue(applied.Success, applied.Status);
        Assert.AreEqual((byte)0x08, ops.PhysicalBytes[eramBase + 0x6D]);
        Assert.AreEqual(230, applied.ReadbackWatts);
    }

    [TestMethod]
    public void EqsActpRejectsUnmatchedBoardVersionAndProduct()
    {
        var identity = new FanReferenceIdentity("Predator PH18-71", "V1.18", "1.06") { BoardProduct = "EQS_RTX" };
        var service = new AdapterPowerLimitService(() => null, () => "Predator PH18-71", () => identity);
        Assert.IsNotNull(service.CurrentProfile);
        identity = identity with { BoardProduct = "Discovery_RTX" };
        Assert.IsNull(service.CurrentProfile);
        identity = identity with { BoardProduct = "EQS_RTX", EcVersion = "1.07" };
        Assert.IsNull(service.CurrentProfile);
        identity = DiscoveryIdentity;
        Assert.IsNull(service.CurrentProfile);
    }

    [TestMethod]
    public void DiscoveryFirmwareControllerEnforcesSelector054EBeforeReadAndWrite()
    {
        var ops = new Ph1671FakeDeviceOps();
        byte mode = 0x01;
        byte[] live = new byte[DiscoveryFanReference.SnapshotSizeBytes];
        DiscoveryFanReference.GetRawSlot(5).CopyTo(live, 0);

        ops.XramBytes[DiscoveryFanReference.VariantSelectorAddress] = 0x31; // group 1
        ops.XramBytes[DiscoveryFanReference.FanmAddress] = 0;
        ops.XramBytes[DiscoveryFanReference.LoadedSlotAddress] = 5;
        ops.XramBytes[DiscoveryFanReference.StageAddress] = 2;
        for (int i = 0; i < live.Length; i++)
            ops.XramBytes[(ushort)(DiscoveryFanReference.TableBaseAddress + i)] = live[i];

        using var backend = CreateInitializedBackend(ops);
        var controller = new DiscoveryFirmwareFanController(
            () => backend,
            () => DiscoveryIdentity,
            (out byte currentMode) => { currentMode = mode; return true; },
            () => true);

        Assert.IsTrue(controller.TryGetFactory(0x01, out var factory));
        Assert.IsNotNull(factory);
        Assert.AreEqual(1, factory.VariantBit);

        // Mismatch between XRAM[0x054E] group and slot 5 rejects factory qualification.
        ops.XramBytes[DiscoveryFanReference.VariantSelectorAddress] = 0x32;
        Assert.IsFalse(controller.TryGetFactory(0x01, out _));

        // Restore valid group 1, then flip 0x054E during write -> write stops immediately before mutating XRAM.
        ops.XramBytes[DiscoveryFanReference.VariantSelectorAddress] = 0x31;
        var targetFactory = DiscoveryFanReference.GetFactoryTable(0x01, 1)!;
        byte[] target = DiscoveryFanReference.BuildSoftwareTargets(targetFactory, 2100, 2200);
        int writesBefore = ops.XramWriteCount;
        ops.OnXramWrite = (addr, _) =>
        {
            if (addr >= DiscoveryFanReference.TableBaseAddress)
                ops.XramBytes[DiscoveryFanReference.VariantSelectorAddress] = 0x30;
        };
        Assert.IsFalse(controller.TryApply(0x01, target, out _));
        Assert.AreEqual(writesBefore + 1, ops.XramWriteCount);
    }

    [TestMethod]
    public void Ph1871ControllerQualifiesCapturedSlotAndRestoresNativeTable()
    {
        var ops = new Ph1671FakeDeviceOps();
        var identity = new FanReferenceIdentity("Predator PH18-71", "V1.18", "1.06") { BoardProduct = "EQS_RTX" };
        byte[] live = Convert.FromHexString("00ff2b002c000000000001052f26302706d606d60205332a342b079e076c0305372e382f0802083404053b323c3308ca08ca05ff3f36403709f609f606ff433a443b0a8c0a8c07ff473e483f0bb80bb808ff4b424c430d160ce409ff7f4650470e740e740aff7f7f534b109a109a0bff7f7f7f4e12c012c0000000000000000000000000");
        ops.XramBytes[DiscoveryFanReference.VariantSelectorAddress] = 0x32;
        ops.XramBytes[DiscoveryFanReference.FanmAddress] = 2;
        ops.XramBytes[DiscoveryFanReference.LoadedSlotAddress] = 12;
        ops.XramBytes[DiscoveryFanReference.StageAddress] = 2;
        for (int i = 0; i < live.Length; i++)
            ops.XramBytes[(ushort)(DiscoveryFanReference.TableBaseAddress + i)] = live[i];

        using var backend = CreateInitializedBackend(ops);
        var controller = new DiscoveryFirmwareFanController(() => backend, () => identity,
            (out byte mode) => { mode = 4; return true; }, () => true);
        Assert.IsTrue(controller.TryGetFactory(4, out var factory));
        Assert.IsNotNull(factory);
        Assert.AreEqual(2, factory.VariantBit);
        byte[] target = DiscoveryFanReference.BuildSoftwareTargets(factory, 0, 3200);
        Assert.IsTrue(controller.TryApply(4, target, out string detail), detail);
        Assert.IsTrue(controller.CheckOwnership());
        Assert.IsTrue(controller.TryRestore(out detail), detail);
        for (int i = 0; i < live.Length; i++)
            Assert.AreEqual(live[i], ops.XramBytes[(ushort)(DiscoveryFanReference.TableBaseAddress + i)]);
        Assert.IsFalse(controller.HasOwnedTable);
    }

    private static PreySenseDriverBackend CreateInitializedBackend(Ph1671FakeDeviceOps ops)
    {
        var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out string? err, attemptStartService: false), err);
        return backend;
    }

    private sealed class NonSwitchingModeController : IAcerPowerModeController
    {
        public bool SupportsAcerPowerMode(byte mode) => false;
        public bool TryGetAcerPowerMode(out byte mode) => throw new AssertFailedException("ERM4 should not read live mode.");
        public bool SetAcerPowerMode(byte mode) => throw new AssertFailedException("ERM4 should not switch live mode.");
    }

    private sealed class Ph1671FakeDeviceOps : IPreySenseDriverDeviceOperations
    {
        public bool IsOpen { get; private set; } = true;
        public ulong MchbarBase { get; set; }
        public Dictionary<uint, ulong> Msrs { get; } = new();
        public Dictionary<ulong, uint> MmioDwords { get; } = new();
        public Dictionary<ulong, byte> PhysicalBytes { get; } = new();
        public Dictionary<ushort, byte> XramBytes { get; } = new();
        public List<(ulong Addr, byte Value)> PhysicalWrites { get; } = new();
        public int XramWriteCount { get; private set; }
        public Action<ushort, byte>? OnXramWrite { get; set; }

        private byte _sioIndex, _ec2iReg, _xramHi, _xramLo;

        public void SeedErm4(ulong erm4Base, byte[] dump)
        {
            for (int i = 0; i < dump.Length; i++)
                PhysicalBytes[erm4Base + (ulong)i] = dump[i];
        }

        public void OpenDevice(string devicePath) => IsOpen = true;
        public void CloseDevice() => IsOpen = false;
        public void Dispose() => IsOpen = false;
        public bool IsServiceRunning(string serviceName, out string? statusDetail) { statusDetail = "RUNNING"; return true; }
        public bool ServiceExists(string serviceName) => true;
        public bool TryCreateService(string serviceName, string displayName, string binaryPath, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryStartService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryStopService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryDeleteService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public string? QueryServiceBinaryPath(string serviceName) => null;

        public bool DeviceIoControl(uint ioctlCode, ReadOnlySpan<byte> inBuffer, Span<byte> outBuffer, out uint bytesReturned)
        {
            bytesReturned = 0;
            if (!IsOpen) return false;

            switch (ioctlCode)
            {
                case PreySenseDriverBackend.IOCTL_MSR_READ:
                    uint msrR = MemoryMarshal.Read<uint>(inBuffer);
                    if (!Msrs.TryGetValue(msrR, out ulong msrVal)) return false;
                    MemoryMarshal.Write(outBuffer, in msrVal);
                    bytesReturned = 8;
                    return true;
                case PreySenseDriverBackend.IOCTL_MSR_WRITE:
                    uint msrW = MemoryMarshal.Read<uint>(inBuffer[..4]);
                    Msrs[msrW] = MemoryMarshal.Read<ulong>(inBuffer[4..12]);
                    return true;
                case 0x800064A0:
                    uint offset = MemoryMarshal.Read<uint>(inBuffer[4..8]);
                    uint cfg = offset switch
                    {
                        0x00 => 0xA7028086u,
                        0x48 => (uint)(MchbarBase | 1u),
                        0x4C => (uint)(MchbarBase >> 32),
                        _ => 0u
                    };
                    MemoryMarshal.Write(outBuffer, in cfg);
                    bytesReturned = 4;
                    return true;
                case PreySenseDriverBackend.IOCTL_PHYS_READ:
                    ulong rAddr = MemoryMarshal.Read<ulong>(inBuffer);
                    if (outBuffer.Length == 4)
                    {
                        if (!MmioDwords.TryGetValue(rAddr, out uint dw)) return false;
                        MemoryMarshal.Write(outBuffer, in dw);
                        bytesReturned = 4;
                        return true;
                    }
                    if (!PhysicalBytes.TryGetValue(rAddr, out byte b)) return false;
                    outBuffer[0] = b;
                    bytesReturned = 1;
                    return true;
                case PreySenseDriverBackend.IOCTL_PHYS_WRITE:
                    ulong wAddr = MemoryMarshal.Read<ulong>(inBuffer[..8]);
                    if (inBuffer.Length == 12)
                    {
                        MmioDwords[wAddr] = MemoryMarshal.Read<uint>(inBuffer[8..12]);
                        return true;
                    }
                    PhysicalBytes[wAddr] = inBuffer[8];
                    PhysicalWrites.Add((wAddr, inBuffer[8]));
                    return true;
                case PreySenseDriverBackend.IOCTL_PORT_WRITE:
                    ushort wPort = MemoryMarshal.Read<ushort>(inBuffer[..2]);
                    byte wVal = inBuffer[4];
                    if (wPort == 0x2E) _sioIndex = wVal;
                    else if (wPort == 0x2F)
                    {
                        if (_sioIndex == 0x2E) _ec2iReg = wVal;
                        else if (_sioIndex == 0x2F)
                        {
                            if (_ec2iReg == 0x11) _xramHi = wVal;
                            else if (_ec2iReg == 0x10) _xramLo = wVal;
                            else if (_ec2iReg == 0x12)
                            {
                                XramWriteCount++;
                                ushort xAddr = (ushort)((_xramHi << 8) | _xramLo);
                                XramBytes[xAddr] = wVal;
                                OnXramWrite?.Invoke(xAddr, wVal);
                            }
                        }
                    }
                    return true;
                case PreySenseDriverBackend.IOCTL_PORT_READ:
                    if (MemoryMarshal.Read<ushort>(inBuffer) != 0x2F) return false;
                    outBuffer[0] = _sioIndex switch
                    {
                        0x20 => 0x55,
                        0x21 => 0x70,
                        0x2F when _ec2iReg == 0x12 => XramBytes.GetValueOrDefault((ushort)((_xramHi << 8) | _xramLo)),
                        _ => 0xFF
                    };
                    bytesReturned = 1;
                    return true;
            }
            return false;
        }
    }
}
