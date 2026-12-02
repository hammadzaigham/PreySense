using System;
using System.Collections.Generic;
using System.Linq;

namespace PreySense.Core.Configuration;

/// <summary>
/// Maps one overlay metric choice to the paired CPU/GPU sensors shown together.
/// </summary>
public static class OverlayMetricCoupling
{
    public const int MaxSlots = 8;

    public sealed record Couple(string Id, string Label, string CpuMetric, string GpuMetric)
    {
        // ComboBox DisplayMemberPath can fall back to ToString with the custom control template.
        public override string ToString() => Id;
    }

    public static readonly Couple[] All =
    [
        new("None", "None", "None", "None"),
        new("Usage", "Usg", "Usage", "Usage"),
        new("Temperature", "Tmp", "Temperature", "Temperature"),
        // One clock couple: CPU wall-time effective clock + live GPU graphics clock.
        new("Clock", "Clk", "Effective Clock", "Clock"),
        new("Voltage", "Vlt", "Voltage", "Voltage"),
        new("Power", "Pwr", "Power", "Power"),
        // Limits only (not live power) — CPU power limit paired with GPU power limit.
        new("Power Limit", "Lmt", "Power Limit", "Power Limit"),
        new("PerfCap", "Cap", "Throttle Reason", "PerfCap Reason"),
        new("Memory", "Mem", "Memory", "Memory"),
        new("Memory Speed", "MemClk", "Memory Speed", "Memory Speed"),
        new("Fan Speed", "Fan", "Fan Speed", "Fan Speed"),
    ];

    public static bool SupportsGraph(Couple couple) => couple.Id is not ("None" or "PerfCap");

    public static Couple Resolve(OverlaySlotConfig slot)
    {
        string cpu = Normalize(slot.CpuMetric);
        string gpu = Normalize(slot.GpuMetric);
        if (cpu == "None" && gpu == "None")
            return All[0];

        Couple? exact = All.FirstOrDefault(c => c.Id != "None" && c.CpuMetric == cpu && c.GpuMetric == gpu);
        if (exact is not null) return exact;

        // Complete a known couple when only one side is set.
        if (gpu is "Power Limit" or "PerfCap Reason" or "Clock")
        {
            Couple? byGpu = All.FirstOrDefault(c => c.GpuMetric == gpu);
            if (byGpu is not null) return byGpu;
        }
        if (cpu is "Effective Clock" or "Throttle Reason" or "Power Limit")
        {
            Couple? byCpu = All.FirstOrDefault(c => c.CpuMetric == cpu);
            if (byCpu is not null) return byCpu;
        }

        if (cpu != "None")
            return All.FirstOrDefault(c => c.CpuMetric == cpu)
                ?? All[0];
        return All.FirstOrDefault(c => c.GpuMetric == gpu)
            ?? All[0];
    }

    public static void Apply(OverlaySlotConfig slot, Couple couple)
    {
        slot.CpuMetric = couple.CpuMetric;
        slot.GpuMetric = couple.GpuMetric;
    }

    /// <summary>
    /// Normalizes coupled metric slots into a sequential column list (max <see cref="MaxSlots"/>).
    /// Unknown metric names are left for <see cref="TelemetrySelection"/> validation to clear.
    /// </summary>
    public static List<OverlaySlotConfig> NormalizeToCoupled(IEnumerable<OverlaySlotConfig>? slots)
    {
        var source = (slots ?? Enumerable.Empty<OverlaySlotConfig>())
            .Where(s => s is not null && !IsObsoleteMetric(s))
            .ToList();
        if (source.Count == 0)
            return OverlayConfig.CreateDefaultSlots();

        var sequential = new List<OverlaySlotConfig>(source.Count);
        for (int i = 0; i < source.Count; i++)
        {
            var slot = source[i].Clone();
            slot.Row = 0;
            slot.Column = i;
            if ((slot.CpuMetric != "None") != (slot.GpuMetric != "None"))
                Apply(slot, Resolve(slot));
            else if (slot.CpuMetric != "None" && slot.GpuMetric != "None")
            {
                Couple? exact = All.FirstOrDefault(c =>
                    c.Id != "None" && c.CpuMetric == slot.CpuMetric && c.GpuMetric == slot.GpuMetric);
                if (exact is not null)
                    Apply(slot, exact);
                else
                    Apply(slot, Resolve(slot));
            }
            sequential.Add(slot);
        }
        return sequential.Take(MaxSlots).ToList();
    }

    /// <summary>
    /// Expands coupled slots into the 2-band device layout used by the overlay renderer.
    /// Horizontal: CPU row 0 / GPU row 1. Vertical: CPU column 0 / GPU column 1.
    /// </summary>
    public static List<OverlaySlotConfig> ExpandForLayout(
        IReadOnlyList<OverlaySlotConfig> coupled,
        OverlayOrientation orientation,
        bool showCpu = true,
        bool showGpu = true)
    {
        if (!showCpu && !showGpu)
            return [];

        var coupledSlots = NormalizeToCoupled(coupled);
        var expanded = new List<OverlaySlotConfig>(coupledSlots.Count * 2);
        bool horizontal = orientation == OverlayOrientation.Horizontal;
        int gpuRow = horizontal && showCpu ? 1 : 0;
        int gpuCol = !horizontal && showCpu ? 1 : 0;
        for (int i = 0; i < coupledSlots.Count; i++)
        {
            var slot = coupledSlots[i];
            if (showCpu)
            {
                expanded.Add(new OverlaySlotConfig
                {
                    Row = horizontal ? 0 : i,
                    Column = horizontal ? i : 0,
                    CpuMetric = slot.CpuMetric,
                    GpuMetric = "None",
                    ShowGraph = slot.ShowGraph && SupportsGraph(Resolve(slot))
                });
            }
            if (showGpu)
            {
                expanded.Add(new OverlaySlotConfig
                {
                    Row = horizontal ? gpuRow : i,
                    Column = horizontal ? i : gpuCol,
                    CpuMetric = "None",
                    GpuMetric = slot.GpuMetric,
                    ShowGraph = slot.ShowGraph && SupportsGraph(Resolve(slot))
                });
            }
        }
        return expanded;
    }

    private static bool IsObsoleteMetric(OverlaySlotConfig slot) =>
        slot.CpuMetric is "Battery Temp" or "Hybrid Throttle"
        || slot.GpuMetric is "Battery Temp" or "Hybrid Throttle";

    private static string Normalize(string? metric) =>
        string.IsNullOrWhiteSpace(metric) ? "None" : metric;
}
