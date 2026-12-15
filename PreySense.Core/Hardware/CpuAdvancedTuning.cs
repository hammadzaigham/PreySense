using System.Diagnostics;
using System.Globalization;
using System.Runtime.Intrinsics.X86;
using System.Text.Json.Serialization;
using Microsoft.Win32;
using PreySense.Mode;

namespace PreySense.Core.Hardware;

internal sealed class CpuAdvancedTuning(ICpuDriverBackend backend)
{
    internal const string ConfigurationKey = "AdvancedCpuTuning";
    private const uint MailboxMsr = 0x150;
    private const ulong Busy = 1UL << 63;
    private const byte ReadRatio = 0x1C, WriteRatio = 0x1D;
    private static readonly int[] QualifiedApicIds = [0, 8, 32, 40, 48, 56, 80, 88];

    [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
    internal sealed record Settings(Dictionary<string, CoreSettings?>? PCores);

    [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
    internal sealed record CoreSettings(int? MaxRatio);

    internal readonly record struct Target(int LogicalProcessor, int ApicId);
    internal readonly record struct Change(Target Target, uint Before, uint After);

    internal static bool IsQualifiedPlatform()
    {
        if (!OperatingSystem.IsWindows() ||
            !string.Equals(AcerModel.ProductName, FanHardwareCapabilities.Phn16s71Model, StringComparison.OrdinalIgnoreCase) ||
            !IntelTccTempMasks.TryGetIntelFamilyModel(out int family, out int model) ||
            family != 6 || model != 0xC6 || (X86Base.CpuId(1, 0).Eax & 15) != 2)
            return false;

        using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\BIOS");
        return string.Equals((key?.GetValue("BIOSVersion") as string)?.Trim(), "V1.28", StringComparison.OrdinalIgnoreCase);
    }

    internal void Apply(Settings settings)
    {
        if (settings.PCores is not { Count: > 0 and <= 8 } requests)
            throw new IOException("Advanced CPU tuning requires one to eight P-core entries.");

        var topology = ReadQualifiedTopology();
        using var mutex = new Mutex(false, @"Global\Access_Intel_OC_Mailbox");
        try
        {
            if (!mutex.WaitOne(TimeSpan.FromSeconds(1)))
                throw new IOException("The Intel OC mailbox is busy.");
        }
        catch (AbandonedMutexException)
        {
            // Ownership was acquired. Build the plan from fresh readback below.
        }

        try
        {
            if ((ReadMsr(0x194) & (1UL << 20)) != 0)
                throw new IOException("The Intel OC mailbox is locked.");

            int minimumRatio = (byte)(ReadMsr(0xCE) >> 48);
            if (minimumRatio == 0)
                throw new IOException("The minimum operating ratio could not be read.");

            var plan = new List<Change>();
            foreach (var (ordinal, request) in requests)
            {
                if (!int.TryParse(ordinal, NumberStyles.None, CultureInfo.InvariantCulture, out int index) ||
                    index < 0 || index >= topology.Length || ordinal != index.ToString(CultureInfo.InvariantCulture) ||
                    request is not { MaxRatio: int requestedRatio })
                    throw new IOException("Advanced CPU tuning contains an invalid P-core entry.");

                Target target = topology[index];
                using var pin = Pin(target);
                PlanRatio(plan, target, requestedRatio, minimumRatio, Transact(ReadRatio));
            }

            ApplyPlan(plan, WriteVerified);
            if (plan.Count > 0)
                AppLogger.Info($"Advanced CPU tuning applied {plan.Count} P-core ratio override(s).");
        }
        finally { mutex.ReleaseMutex(); }
    }

    internal static void PlanRatio(List<Change> plan, Target target, int requestedRatio, int minimumRatio, uint currentValue)
    {
        int currentRatio = (byte)currentValue;
        int fusedRatio = (byte)(currentValue >> 8);
        if (fusedRatio < currentRatio || currentRatio < minimumRatio)
            throw new IOException($"APIC {target.ApicId} ratio capability could not be verified.");
        if (requestedRatio < minimumRatio || requestedRatio > fusedRatio)
            throw new IOException($"APIC {target.ApicId} maximum ratio is outside its hardware limits.");
        if (requestedRatio != currentRatio)
            plan.Add(new(target, currentValue, (currentValue & ~0xFFu) | (uint)requestedRatio));
    }

    internal static void ApplyPlan(List<Change> plan, Action<Change> apply)
    {
        int index = 0;
        try
        {
            for (; index < plan.Count; index++) apply(plan[index]);
        }
        catch (IOException failed)
        {
            List<Exception> errors = [failed];
            // Include the last operation because a command can take effect before verification fails.
            for (; index >= 0; index--)
            {
                Change change = plan[index];
                try { apply(change with { Before = change.After, After = change.Before }); }
                catch (IOException rollback) { errors.Add(rollback); }
            }
            if (errors.Count > 1)
                throw new IOException("Advanced CPU tuning failed and its rollback could not be verified.",
                    new AggregateException(errors));
            throw;
        }
    }

    private void WriteVerified(Change change)
    {
        using var pin = Pin(change.Target);
        uint current = Transact(ReadRatio);
        if (current == change.After) return;
        if (current != change.Before)
            throw new IOException($"Advanced CPU tuning changed outside this transaction on APIC {change.Target.ApicId}.");

        Transact(WriteRatio, (byte)change.After);
        if (Transact(ReadRatio) != change.After)
            throw new IOException($"Advanced CPU tuning readback differed on APIC {change.Target.ApicId}.");
    }

    private static Target[] ReadQualifiedTopology()
    {
        if (!CpuEfficiencyTopology.HasSingleProcessorPackage() || Environment.ProcessorCount != 24)
            throw new IOException("Advanced CPU tuning requires the qualified single-package CPU topology.");

        var targets = new List<Target>();
        for (int lp = 0; lp < Environment.ProcessorCount; lp++)
        {
            using var pin = new ThreadAffinityScope(lp);
            if (!pin.IsPinned) throw new IOException("Could not pin a processor during CPU tuning discovery.");
            if ((X86Base.CpuId(0x1A, 0).Eax >> 24) != 0x40) continue;
            int apic = X86Base.CpuId(0x1F, 0).Edx;
            if (X86Base.CpuId(0x1F, 0).Ebx != 1)
                throw new IOException("The P-core topology could not be verified.");
            targets.Add(new(lp, apic));
        }

        var ordered = targets.OrderBy(target => target.ApicId).ToArray();
        if (!ordered.Select(target => target.ApicId).SequenceEqual(QualifiedApicIds))
            throw new IOException("Advanced CPU tuning found an unqualified P-core map.");
        return ordered;
    }

    private static ThreadAffinityScope Pin(Target target)
    {
        var pin = new ThreadAffinityScope(target.LogicalProcessor);
        if (pin.IsPinned && X86Base.CpuId(0x1F, 0).Edx == target.ApicId)
            return pin;
        pin.Dispose();
        throw new IOException($"Could not verify affinity to APIC {target.ApicId}.");
    }

    private ulong ReadMsr(uint address) => backend.ReadMsr(address, out ulong value)
        ? value : throw new IOException($"Could not read CPU MSR 0x{address:X}.");

    private uint Transact(byte command, uint data = 0)
    {
        WaitIdle();
        ulong request = Busy | ((ulong)command << 32) | data;
        if (!backend.WriteMsr(MailboxMsr, request))
            throw new IOException($"The CPU driver rejected Intel OC mailbox command 0x{command:X2}.");

        ulong reply = WaitIdle();
        if (reply != ReadMsr(MailboxMsr) || (byte)(reply >> 32) != 0)
            throw new IOException($"Intel OC mailbox command 0x{command:X2} did not verify (status 0x{(byte)(reply >> 32):X2}).");
        return (uint)reply;
    }

    private ulong WaitIdle()
    {
        var started = Stopwatch.GetTimestamp();
        do
        {
            ulong value = ReadMsr(MailboxMsr);
            if ((value & Busy) == 0) return value;
            Thread.SpinWait(32);
        }
        while (Stopwatch.GetElapsedTime(started).TotalMilliseconds < 50);
        throw new IOException("The Intel OC mailbox did not become idle.");
    }
}
