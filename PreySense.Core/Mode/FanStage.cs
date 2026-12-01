namespace PreySense.Mode;

/// <summary>One EC-style fan stage: rise advances to the next stage; boost percentages for both fans.</summary>
public sealed class FanStage
{
    public const int DisabledTripCelsius = 127;

    public int CpuRiseC { get; set; }
    public int CpuFallC { get; set; }
    public int GpuRiseC { get; set; }
    public int GpuFallC { get; set; }
    public int CpuBoostPercent { get; set; }
    public int GpuBoostPercent { get; set; }

    public int BoostPercent(bool gpu) => gpu ? GpuBoostPercent : CpuBoostPercent;

    public void SetBoostPercent(bool gpu, int boostPercent)
    {
        int clamped = Math.Clamp(boostPercent, 0, 100);
        if (gpu) GpuBoostPercent = clamped;
        else CpuBoostPercent = clamped;
    }

    public int RiseCelsius(bool gpu) => gpu ? GpuRiseC : CpuRiseC;

    public bool HasActiveRise(bool gpu) => RiseCelsius(gpu) < DisabledTripCelsius;

    public FanStage Copy() => new()
    {
        CpuRiseC = CpuRiseC,
        CpuFallC = CpuFallC,
        GpuRiseC = GpuRiseC,
        GpuFallC = GpuFallC,
        CpuBoostPercent = CpuBoostPercent,
        GpuBoostPercent = GpuBoostPercent
    };

    public void Normalize()
    {
        CpuRiseC = ClampTrip(CpuRiseC);
        GpuRiseC = ClampTrip(GpuRiseC);
        // Fall is unused by the software follower (retreat uses the previous rise). Keep storage
        // fields coherent: fall mirrors previous-rise semantics as rise - 1 when active.
        CpuFallC = DeriveFall(CpuRiseC, CpuFallC);
        GpuFallC = DeriveFall(GpuRiseC, GpuFallC);
        CpuBoostPercent = Math.Clamp(CpuBoostPercent, 0, 100);
        GpuBoostPercent = Math.Clamp(GpuBoostPercent, 0, 100);
    }

    /// <summary>
    /// Writes unique entry °C values onto the previous stage's rise for one sensor,
    /// ends the chain with 127 after the last visible stage, and derives fall as rise-1.
    /// </summary>
    public static void ApplyEntryTemperatures(
        FanStage[] stages,
        IReadOnlyList<int> stageIndices,
        IReadOnlyList<int> entryCelsius,
        bool gpu)
    {
        if (stages is null || stageIndices is null || entryCelsius is null) return;
        if (stageIndices.Count == 0 || stageIndices.Count != entryCelsius.Count) return;

        int[] temps = new int[entryCelsius.Count];
        for (int i = 0; i < entryCelsius.Count; i++)
            temps[i] = ClampTrip(entryCelsius[i]);
        EnforceStrictlyIncreasing(temps);

        for (int v = 0; v < stageIndices.Count; v++)
        {
            int stageIndex = stageIndices[v];
            if (stageIndex <= 0 || stageIndex >= stages.Length) continue;
            SetRise(stages[stageIndex - 1], gpu, temps[v]);
        }

        int lastVisible = Math.Max(0, stageIndices[^1]);
        for (int i = lastVisible; i < stages.Length; i++)
            SetRise(stages[i], gpu, DisabledTripCelsius);

        // Derive fall from the rise ladder (storage only).
        for (int i = 0; i < stages.Length; i++)
        {
            int rise = stages[i].RiseCelsius(gpu);
            int fall = i == 0 || rise >= DisabledTripCelsius
                ? (rise >= DisabledTripCelsius ? DisabledTripCelsius : 0)
                : DeriveFallFromPreviousRise(stages[i - 1].RiseCelsius(gpu));
            SetFall(stages[i], gpu, fall);
            stages[i].Normalize();
        }
    }

    private static int ClampTrip(int value)
    {
        if (value >= DisabledTripCelsius) return DisabledTripCelsius;
        return Math.Clamp(value, 1, DisabledTripCelsius - 1);
    }

    private static int DeriveFall(int rise, int fall)
    {
        if (rise >= DisabledTripCelsius) return DisabledTripCelsius;
        if (fall <= 0) return 0;
        return Math.Clamp(fall, 0, rise - 1);
    }

    private static int DeriveFallFromPreviousRise(int previousRise) =>
        previousRise >= DisabledTripCelsius ? 0 : Math.Clamp(previousRise - 1, 0, DisabledTripCelsius - 2);

    private static void SetRise(FanStage stage, bool gpu, int value)
    {
        if (gpu) stage.GpuRiseC = value;
        else stage.CpuRiseC = value;
    }

    private static void SetFall(FanStage stage, bool gpu, int value)
    {
        if (gpu) stage.GpuFallC = value;
        else stage.CpuFallC = value;
    }

    internal static int ClampRiseBetweenNeighbors(int value, int min, int max) =>
        value >= DisabledTripCelsius ? DisabledTripCelsius : Math.Clamp(value, min + 1, max - 1);

    internal static void EnforceStrictlyIncreasing(int[] temps)
    {
        for (int i = 1; i < temps.Length; i++)
            if (temps[i] <= temps[i - 1]) temps[i] = Math.Min(DisabledTripCelsius - 1, temps[i - 1] + 1);
        for (int i = temps.Length - 2; i >= 0; i--)
            if (temps[i] >= temps[i + 1]) temps[i] = Math.Max(1, temps[i + 1] - 1);
    }
}
