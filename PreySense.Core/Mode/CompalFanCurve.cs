namespace PreySense.Mode;

/// <summary>Rising factory targets and the firmware's conversion between RPM and boost requests.</summary>
public interface IFanBoostReference
{
    int EstimateTargetRpmAtTemperature(int temperatureC, int boostPercent, bool gpu);
    int EstimateBoostPercentAtTemperature(int temperatureC, int requestedRpm, bool gpu);
}

/// <summary>
/// Read-only primary sensor projections. The EC still arbitrates all thermal sources.
/// Both Compal controllers compare speed codes to tachometer speed in hundreds of RPM.
/// </summary>
public sealed class CompalFanCurve : IFanBoostReference
{
    private sealed class Channel(int[] temperatures, int[] speeds, byte[] duties)
    {
        public int[] Temperatures { get; } = temperatures;
        public int[] Rpms { get; } = speeds;
        public int Maximum { get; } = Array.IndexOf(duties, (byte)100) * 100;

        public int Target(int temperature, int boost)
        {
            int index = Array.BinarySearch(Temperatures, temperature);
            if (index < 0) index = ~index - 1;
            int floor = index < 0 ? 0 : Rpms[index];
            int steps = Math.Clamp(boost, 0, 100) / 10;
            if (steps == 0) return floor;
            if (steps == 10) return Maximum;

            // Convert the boosted duty back through the same fan's calibration.
            int duty = duties[floor / 100];
            int requested = duty + (100 - duty) / 10 * steps;
            int high = floor / 100;
            while (duties[high] < requested) high++;
            if (duties[high] == requested) return high * 100;
            int low = high - 1;
            return low * 100 + (requested - duties[low]) * 100 / (duties[high] - duties[low]);
        }
    }

    private readonly Channel _cpu;
    private readonly Channel _gpu;
    private readonly CompalFanCurve? _alternate;

    private CompalFanCurve(Channel cpu, Channel gpu, CompalFanCurve? alternate = null) =>
        (_cpu, _gpu, _alternate) = (cpu, gpu, alternate);

    // Keep each duty map paired with its own stages. Only the RPM projection is
    // combined. Zero headroom still leaves both fans entirely on factory policy.
    internal static CompalFanCurve? ForUnidentifiedNeo(byte mode) =>
        ForNeo(mode, true) is { } first && ForNeo(mode, false) is { } second
            ? new(first._cpu, first._gpu, second) : null;

    public bool UsesCombinedEstimate => _alternate is not null;
    private Channel Fan(bool gpu) => gpu ? _gpu : _cpu;
    public List<SoftwareCoolingPoint> CreateDefaultPoints() =>
        Temperatures(false).Union(Temperatures(true)).Order()
            .Select(t => new SoftwareCoolingPoint { CpuTempC = t, GpuTempC = t }).ToList();

    public int MaxRpm(bool gpu) => Math.Max(Fan(gpu).Maximum, _alternate?.Fan(gpu).Maximum ?? 0);
    public int[] Temperatures(bool gpu) => _alternate is null
        ? (int[])Fan(gpu).Temperatures.Clone()
        : Fan(gpu).Temperatures.Union(_alternate.Fan(gpu).Temperatures).Order().ToArray();
    public int[] Targets(bool gpu) => _alternate is null
        ? (int[])Fan(gpu).Rpms.Clone()
        : Temperatures(gpu).Select(t => EstimateTargetRpmAtTemperature(t, 0, gpu)).ToArray();
    public int EstimateTargetRpmAtTemperature(int temperatureC, int boostPercent, bool gpu)
    {
        int rpm = Fan(gpu).Target(temperatureC, boostPercent);
        return _alternate is null ? rpm : Math.Max(rpm, _alternate.Fan(gpu).Target(temperatureC, boostPercent));
    }

    public int EstimateBoostPercentAtTemperature(int temperatureC, int requestedRpm, bool gpu)
    {
        int previous = EstimateTargetRpmAtTemperature(temperatureC, 0, gpu);
        if (requestedRpm <= previous) return 0;
        for (int boost = 10; boost <= 100; boost += 10)
        {
            int next = EstimateTargetRpmAtTemperature(temperatureC, boost, gpu);
            if (requestedRpm <= next)
                return next - requestedRpm < requestedRpm - previous ? boost : boost - 10;
            previous = next;
        }
        return 100;
    }

    // PHN16-72 BIOS V1.20 FAN_HEAD (20240329), header + 0x20 + slot * 256.
    // Each 40-byte sensor block has ten fall/rise pairs, ten flags and ten speed codes.
    // The last rise cannot advance beyond stage nine. Both Turbo subslots agree.
    internal static CompalFanCurve? ForNeo(byte mode, bool variant08)
    {
        int slot = mode switch { 0 or 6 => 0, 1 => 1, 4 => 2, 5 => 3, _ => -1 };
        if (slot < 0) return null;
        return (variant08 ? slot : slot + 6) switch
        {
            0 => new(
                Decode([42, 50, 63, 67, 69, 70, 72, 92, 98], [18, 20, 21, 21, 24, 24, 26, 26, 26], false, variant08),
                Decode([47, 50, 55, 58, 62, 66, 70, 72, 95], [21, 21, 21, 21, 24, 24, 26, 26, 26], true, variant08)),
            1 => new(
                Decode([42, 57, 66, 69, 74, 78, 82, 85, 92], [18, 20, 20, 21, 24, 26, 29, 34, 34], false, variant08),
                Decode([55, 60, 65, 70, 75, 79, 81, 90, 93], [24, 26, 29, 29, 29, 34, 34, 34, 34], true, variant08)),
            2 => new(
                Decode([42, 50, 55, 60, 65, 70, 80, 85, 95], [20, 21, 24, 26, 29, 34, 36, 41, 41], false, variant08),
                Decode([55, 60, 65, 70, 75, 80, 82, 83, 87], [20, 21, 24, 26, 29, 34, 36, 41, 47], true, variant08)),
            3 => new(
                Decode([42, 50, 55, 60, 65, 72, 78, 85, 94], [20, 21, 24, 26, 29, 34, 36, 41, 47], false, variant08),
                Decode([55, 60, 65, 69, 73, 76, 80, 84, 89], [21, 24, 26, 29, 34, 36, 41, 47, 53], true, variant08)),
            6 => new(
                Decode([42, 50, 58, 65, 69, 71, 73, 92, 98], [19, 20, 22, 22, 24, 24, 27, 27, 27], false, variant08),
                Decode([47, 50, 55, 58, 62, 65, 67, 71, 95], [22, 22, 24, 24, 27, 27, 27, 27, 27], true, variant08)),
            7 => new(
                Decode([42, 57, 66, 69, 74, 78, 82, 85, 92], [19, 20, 20, 22, 24, 27, 30, 33, 33], false, variant08),
                Decode([55, 60, 65, 70, 77, 79, 81, 90, 93], [24, 27, 30, 30, 30, 33, 33, 33, 33], true, variant08)),
            8 => new(
                Decode([42, 50, 55, 60, 65, 70, 75, 90, 96], [20, 22, 24, 27, 30, 33, 37, 41, 41], false, variant08),
                Decode([55, 60, 65, 70, 75, 80, 85, 88, 95], [22, 24, 27, 30, 33, 37, 41, 47, 47], true, variant08)),
            9 => new(
                Decode([42, 50, 55, 60, 65, 70, 75, 85, 94], [20, 22, 24, 27, 30, 33, 37, 41, 47], false, variant08),
                Decode([55, 59, 62, 67, 71, 76, 80, 83, 86], [22, 24, 27, 30, 33, 37, 41, 47, 53], true, variant08)),
            _ => null
        };
    }

    // PT314-51s GH47H 1.08, OPMS keys 00, 02, 10 and 12 at descriptor base 0x5D5C.
    internal static CompalFanCurve? ForClubman(byte mode) => mode switch
    {
        0 => new(
            Decode([45, 51, 57, 63, 69, 75, 80, 85, 90], [17, 19, 20, 21, 23, 27, 30, 30, 30], false, null),
            Decode([65, 70, 75, 80, 90, 95], [27, 30, 30, 30, 34, 34], true, null)),
        1 => new(
            Decode([45, 51, 57, 63, 69, 75, 80, 85, 90], [17, 19, 20, 21, 23, 27, 30, 34, 34], false, null),
            Decode([65, 70, 75, 80, 90, 95], [27, 30, 34, 38, 38, 38], true, null)),
        4 => new(
            Decode([45, 51, 57, 63, 69, 75, 80, 85, 90], [17, 19, 20, 21, 23, 27, 33, 39, 47], false, null),
            Decode([65, 70, 75, 80, 90, 95], [27, 33, 39, 47, 47, 47], true, null)),
        5 => new(
            Decode([45, 51, 57, 63, 69, 75, 80, 85, 90], [52, 52, 52, 52, 52, 52, 52, 52, 52], false, null),
            Decode([65, 70, 75, 80, 90, 95], [52, 52, 52, 52, 52, 52], true, null)),
        _ => null
    };

    // Clubman has identical duty maps at 0x6106 and 0x6142. Fan two remaps
    // the winning speed code before looking up duty (0x617E, PHN 0x6024/0x603C).
    private static ReadOnlySpan<byte> ClubmanDuty =>
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 11, 13, 15, 17, 19, 21, 23, 24, 25, 27, 28, 30, 31, 33, 34, 36, 38, 40, 41, 43, 44, 46, 48, 49, 51, 53, 55, 56, 58, 60, 62, 64, 66, 68, 70, 71, 73, 75, 78, 80, 82, 88, 95, 100, 100, 100, 100, 100, 100, 100, 100];
    private static ReadOnlySpan<byte> ClubmanPairs =>
        [17, 17, 19, 19, 20, 20, 21, 23, 23, 26, 27, 29, 30, 32, 34, 36, 38, 40, 39, 41, 42, 44, 47, 49, 52, 52];

    private static Channel Decode(int[] rises, int[] codes, bool gpu, bool? variant08)
    {
        var duties = variant08.HasValue ? Phn1672FanReference.GetRomDutyCurve(gpu, variant08.Value) : ClubmanDuty;
        var pairs = variant08.HasValue ? Phn1672FanReference.GetRomFan2PairTable(!variant08.Value) : ClubmanPairs;
        for (int i = 0; i < codes.Length; i++)
        {
            if (gpu)
            {
                for (int j = 0; j < pairs.Length; j += 2)
                {
                    if (pairs[j] != codes[i]) continue;
                    codes[i] = pairs[j + 1];
                    break;
                }
            }
            codes[i] *= 100;
        }
        return new(rises, codes, duties.ToArray());
    }
}
