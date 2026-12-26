using System;

namespace PreySense.Mode;

/// <summary>Stage coupling behavior between CPU and GPU sensors in an EC fan table.</summary>
public enum NativeStageCoupling
{
    Unknown = 0,
    CoupledCpuGpu = 1,
    IndependentCpuGpu = 2
}

/// <summary>Functional role of a fan-table record within an EC layout.</summary>
public enum NativeStageRole
{
    LeadIn = 0,
    Normal = 1,
    Terminal = 2
}

/// <summary>Field-level access policy for an EC fan-table record.</summary>
public enum NativeFieldAccess
{
    /// <summary>The field does not exist in this EC wire format.</summary>
    Unavailable = 0,
    /// <summary>The field must remain immutable/protected.</summary>
    Protected = 1,
    /// <summary>The field is constrained by firmware semantics or offline-only compilation.</summary>
    Constrained = 2,
    /// <summary>The field is live-editable in verified production workflows.</summary>
    Editable = 3
}

/// <summary>Write capability state for an EC fan-table family.</summary>
public enum NativeWriteCapability
{
    /// <summary>Read-only factory reference/preview; no offline compiler or live writer.</summary>
    OfflineReadOnly = 0,
    /// <summary>Offline compilation and validation supported; live hardware writes remain strictly gated.</summary>
    OfflineCompilableOnly = 1,
    /// <summary>Production-verified live EC XRAM write and rollback support.</summary>
    ProductionVerifiedWritable = 2,
    /// <summary>Table edits qualified from firmware with runtime factory verification.</summary>
    FactoryQualifiedRpmTargets = 3
}

/// <summary>Restoration capability state for an EC fan-table family.</summary>
public enum NativeRestorationCapability
{
    Unverified = 0,
    VerifiedXramAndModeRestore = 1
}

/// <summary>Control methods verified for an EC fan-table family.</summary>
[Flags]
public enum NativeFanControlMethods
{
    None = 0,
    WmiPercentageBoost = 1 << 0,
    DirectEcBoost = 1 << 1,
    NativeEcFanTable = 1 << 2,
    OfflineTableCompilation = 1 << 3
}

/// <summary>Per-role field-level permissions for an EC fan-table stage.</summary>
public sealed record NativeStageFieldPermissions(
    NativeStageRole Role,
    NativeFieldAccess CpuRise,
    NativeFieldAccess CpuFall,
    NativeFieldAccess GpuRise,
    NativeFieldAccess GpuFall,
    NativeFieldAccess CpuTargetRpm,
    NativeFieldAccess GpuTargetRpm,
    NativeFieldAccess TransitionCounter,
    NativeFieldAccess FilterFlag,
    bool IsTerminalCustomCeiling = false,
    bool IsReachableInNormalCooling = true,
    string Notes = "");

/// <summary>
/// Model-specific EC fan-table wire layout, stage-role permissions, and capability descriptor.
/// </summary>
public sealed record NativeFanTableLayout
{
    public const int StandardSnapshotLength = 132;

    public NativeFanTableLayout(
        string layoutId,
        string modelFamily,
        int recordCount,
        int recordSize,
        int snapshotLength,
        bool bigEndianRpm,
        NativeStageCoupling stageCoupling,
        bool hasFilterFlag,
        bool hasTerminalCustomCeiling,
        int writableRecordCount,
        bool leadInTargetEditable,
        string customCeilingSource,
        NativeFanControlMethods supportedControlMethods,
        NativeWriteCapability writeCapability,
        NativeRestorationCapability restorationCapability,
        NativeStageFieldPermissions leadInPermissions,
        NativeStageFieldPermissions normalPermissions,
        NativeStageFieldPermissions terminalPermissions)
    {
        LayoutId = layoutId;
        ModelFamily = modelFamily;
        RecordCount = recordCount;
        RecordSize = recordSize;
        SnapshotLength = snapshotLength;
        BigEndianRpm = bigEndianRpm;
        StageCoupling = stageCoupling;
        HasFilterFlag = hasFilterFlag;
        HasTerminalCustomCeiling = hasTerminalCustomCeiling;
        WritableRecordCount = writableRecordCount;
        LeadInTargetEditable = leadInTargetEditable;
        CustomCeilingSource = customCeilingSource;
        SupportedControlMethods = supportedControlMethods;
        WriteCapability = writeCapability;
        RestorationCapability = restorationCapability;
        LeadInPermissions = leadInPermissions;
        NormalPermissions = normalPermissions;
        TerminalPermissions = terminalPermissions;
    }

    public string LayoutId { get; }
    public string ModelFamily { get; }
    public int RecordCount { get; }
    public int RecordSize { get; }
    public int TableSizeBytes => RecordCount * RecordSize;
    public int SnapshotLength { get; }
    public int SnapshotPaddingBytes => Math.Max(0, SnapshotLength - TableSizeBytes);
    public bool BigEndianRpm { get; }
    public NativeStageCoupling StageCoupling { get; }
    public bool CoupledCpuGpuStages => StageCoupling == NativeStageCoupling.CoupledCpuGpu;
    public bool IndependentCpuGpuStages => StageCoupling == NativeStageCoupling.IndependentCpuGpu;

    /// <summary>Backward-compatible nullable view: false = coupled, true = independent, null = unverified.</summary>
    public bool? IndependentStages => StageCoupling switch
    {
        NativeStageCoupling.CoupledCpuGpu => false,
        NativeStageCoupling.IndependentCpuGpu => true,
        _ => null
    };

    public bool HasFilterFlag { get; }
    /// <summary>Backward-compatible alias for <see cref="HasFilterFlag"/>.</summary>
    public bool HasStageFilter => HasFilterFlag;
    public bool HasTerminalCustomCeiling { get; }
    public int WritableRecordCount { get; }
    public bool LeadInTargetEditable { get; }
    public string CustomCeilingSource { get; }
    public NativeFanControlMethods SupportedControlMethods { get; }
    public NativeWriteCapability WriteCapability { get; }
    public NativeRestorationCapability RestorationCapability { get; }
    public bool UsesFactoryBoost => WriteCapability == NativeWriteCapability.OfflineReadOnly &&
        (SupportedControlMethods & NativeFanControlMethods.DirectEcBoost) != 0;
    public bool IsLiveWriteSupported => WriteCapability is NativeWriteCapability.ProductionVerifiedWritable
        or NativeWriteCapability.FactoryQualifiedRpmTargets;
    public bool IsOfflineCompilationSupported =>
        IsLiveWriteSupported || WriteCapability == NativeWriteCapability.OfflineCompilableOnly;

    public NativeStageFieldPermissions LeadInPermissions { get; }
    public NativeStageFieldPermissions NormalPermissions { get; }
    public NativeStageFieldPermissions TerminalPermissions { get; }

    /// <summary>
    /// Each graph boundary leads into a writable destination record. Lead-in is a level, not a boundary.
    /// </summary>
    public int EditableGraphBoundaries => Math.Max(0, WritableRecordCount - 1);

    public NativeStageRole GetStageRole(int stageIndex)
    {
        if (stageIndex < 0 || stageIndex >= RecordCount)
            throw new ArgumentOutOfRangeException(nameof(stageIndex), $"Stage index must be within 0..{RecordCount - 1}.");
        if (stageIndex == 0)
            return NativeStageRole.LeadIn;
        if (stageIndex == RecordCount - 1)
            return NativeStageRole.Terminal;
        return NativeStageRole.Normal;
    }

    public NativeStageFieldPermissions GetStagePermissions(int stageIndex) => GetStageRole(stageIndex) switch
    {
        NativeStageRole.LeadIn => LeadInPermissions,
        NativeStageRole.Normal when ReferenceEquals(this, Emira) && stageIndex == WritableRecordCount - 1 =>
            NormalPermissions with { CpuRise = NativeFieldAccess.Protected, GpuRise = NativeFieldAccess.Protected },
        NativeStageRole.Normal => NormalPermissions,
        _ => TerminalPermissions
    };

    /// <summary>Predator PHN16S-71 (ZBJ-KQ EC 1.08): 12x11-byte coupled table, production-verified writable.</summary>
    public static NativeFanTableLayout Neo16S { get; } = new(
        layoutId: "PHN16S-71-ZBJ-KQ",
        modelFamily: "Predator PHN16S-71 (ZBJ-KQ EC 1.08)",
        recordCount: NativeEcFanTableController.StageCount,
        recordSize: NativeEcFanTableController.RecordSize,
        snapshotLength: StandardSnapshotLength,
        bigEndianRpm: true,
        stageCoupling: NativeStageCoupling.CoupledCpuGpu,
        hasFilterFlag: true,
        hasTerminalCustomCeiling: true,
        writableRecordCount: NativeEcFanTableController.WritableStageCount,
        leadInTargetEditable: true,
        customCeilingSource: "Stage 11 terminal RPM words (XRAM 0x087F..0x0882; variant 0: 6800/6400 RPM, variant 1: 4850/4900 RPM).",
        supportedControlMethods:
            NativeFanControlMethods.WmiPercentageBoost |
            NativeFanControlMethods.DirectEcBoost |
            NativeFanControlMethods.NativeEcFanTable |
            NativeFanControlMethods.OfflineTableCompilation,
        writeCapability: NativeWriteCapability.ProductionVerifiedWritable,
        restorationCapability: NativeRestorationCapability.VerifiedXramAndModeRestore,
        leadInPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.LeadIn,
            CpuRise: NativeFieldAccess.Editable,
            CpuFall: NativeFieldAccess.Constrained,
            GpuRise: NativeFieldAccess.Editable,
            GpuFall: NativeFieldAccess.Constrained,
            CpuTargetRpm: NativeFieldAccess.Editable,
            GpuTargetRpm: NativeFieldAccess.Editable,
            TransitionCounter: NativeFieldAccess.Editable,
            FilterFlag: NativeFieldAccess.Constrained,
            IsTerminalCustomCeiling: false,
            IsReachableInNormalCooling: true,
            Notes: "Stage 0 lead-in RPM, rise thresholds, and delay are editable; fall cannot select a lower stage."),
        normalPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.Normal,
            CpuRise: NativeFieldAccess.Editable,
            CpuFall: NativeFieldAccess.Editable,
            GpuRise: NativeFieldAccess.Editable,
            GpuFall: NativeFieldAccess.Editable,
            CpuTargetRpm: NativeFieldAccess.Editable,
            GpuTargetRpm: NativeFieldAccess.Editable,
            TransitionCounter: NativeFieldAccess.Editable,
            FilterFlag: NativeFieldAccess.Constrained,
            IsTerminalCustomCeiling: false,
            IsReachableInNormalCooling: true,
            Notes: "Stages 1..10 normal coupled cooling stages; filter flag follows factory alignment."),
        terminalPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.Terminal,
            CpuRise: NativeFieldAccess.Protected,
            CpuFall: NativeFieldAccess.Protected,
            GpuRise: NativeFieldAccess.Protected,
            GpuFall: NativeFieldAccess.Protected,
            CpuTargetRpm: NativeFieldAccess.Editable,
            GpuTargetRpm: NativeFieldAccess.Editable,
            TransitionCounter: NativeFieldAccess.Protected,
            FilterFlag: NativeFieldAccess.Protected,
            IsTerminalCustomCeiling: true,
            IsReachableInNormalCooling: false,
            Notes: "Stage 11 structural thresholds remain protected; CPU/GPU RPM ceiling words (0x087F..0x0882) may be overridden in Firmware Custom; Software Hybrid and Max retain factory ceilings."));

    /// <summary>Predator PHN16-71 (ZGRJ EC 1.05): 11x10-byte independent table, production-qualified live writes.</summary>
    public static NativeFanTableLayout Compass { get; } = new(
        layoutId: "PHN16-71-ZGRJ",
        modelFamily: "Predator PHN16-71 (ZGRJ EC 1.05)",
        recordCount: CompassFanReference.StageCount,
        recordSize: CompassFanReference.RecordSize,
        snapshotLength: StandardSnapshotLength,
        bigEndianRpm: true,
        stageCoupling: NativeStageCoupling.IndependentCpuGpu,
        hasFilterFlag: false,
        hasTerminalCustomCeiling: false,
        writableRecordCount: CompassFanReference.StageCount,
        leadInTargetEditable: true,
        customCeilingSource: "Unverified (Stage 10 is reachable in normal cooling and varies by mode; OEM Max ceiling unresolved).",
        supportedControlMethods: NativeFanControlMethods.WmiPercentageBoost | NativeFanControlMethods.NativeEcFanTable | NativeFanControlMethods.OfflineTableCompilation,
        writeCapability: NativeWriteCapability.ProductionVerifiedWritable,
        restorationCapability: NativeRestorationCapability.VerifiedXramAndModeRestore,
        leadInPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.LeadIn,
            CpuRise: NativeFieldAccess.Editable,
            CpuFall: NativeFieldAccess.Editable,
            GpuRise: NativeFieldAccess.Editable,
            GpuFall: NativeFieldAccess.Editable,
            CpuTargetRpm: NativeFieldAccess.Editable,
            GpuTargetRpm: NativeFieldAccess.Editable,
            TransitionCounter: NativeFieldAccess.Editable,
            FilterFlag: NativeFieldAccess.Unavailable,
            IsTerminalCustomCeiling: false,
            IsReachableInNormalCooling: true,
            Notes: "Stage 0 initial normal cooling record; the 10-byte layout has no filter flag."),
        normalPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.Normal,
            CpuRise: NativeFieldAccess.Editable,
            CpuFall: NativeFieldAccess.Editable,
            GpuRise: NativeFieldAccess.Editable,
            GpuFall: NativeFieldAccess.Editable,
            CpuTargetRpm: NativeFieldAccess.Editable,
            GpuTargetRpm: NativeFieldAccess.Editable,
            TransitionCounter: NativeFieldAccess.Editable,
            FilterFlag: NativeFieldAccess.Unavailable,
            IsTerminalCustomCeiling: false,
            IsReachableInNormalCooling: true,
            Notes: "Stages 1..9 use independent CPU/GPU cooling states."),
        terminalPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.Terminal,
            CpuRise: NativeFieldAccess.Editable,
            CpuFall: NativeFieldAccess.Editable,
            GpuRise: NativeFieldAccess.Editable,
            GpuFall: NativeFieldAccess.Editable,
            CpuTargetRpm: NativeFieldAccess.Editable,
            GpuTargetRpm: NativeFieldAccess.Editable,
            TransitionCounter: NativeFieldAccess.Editable,
            FilterFlag: NativeFieldAccess.Unavailable,
            IsTerminalCustomCeiling: false,
            IsReachableInNormalCooling: true,
            Notes: "Stage 10 is the highest normal cooling stage (Performance carries a meaningful 77 °C GPU fall threshold)."));

    /// <summary>Discovery_RTX / EQS_RTX ZGRB-E EC 1.06: twelve ten-byte native records, with a common thermal stage.</summary>
    public static NativeFanTableLayout Discovery { get; } = new(
        layoutId: "PH16-71-ZGRB-E",
        modelFamily: "Predator PH16-71 / PH18-71 (ZGRB-E EC 1.06)",
        recordCount: DiscoveryFanReference.StageCount,
        recordSize: DiscoveryFanReference.RecordSize,
        snapshotLength: StandardSnapshotLength,
        bigEndianRpm: true,
        stageCoupling: NativeStageCoupling.CoupledCpuGpu,
        hasFilterFlag: false,
        hasTerminalCustomCeiling: false,
        writableRecordCount: DiscoveryFanReference.StageCount,
        leadInTargetEditable: true,
        customCeilingSource: "Highest normal stage; no separate custom ceiling established.",
        supportedControlMethods: NativeFanControlMethods.NativeEcFanTable | NativeFanControlMethods.OfflineTableCompilation,
        writeCapability: NativeWriteCapability.FactoryQualifiedRpmTargets,
        restorationCapability: NativeRestorationCapability.VerifiedXramAndModeRestore,
        leadInPermissions: Compass.LeadInPermissions,
        normalPermissions: Compass.NormalPermissions,
        terminalPermissions: Compass.TerminalPermissions with
        {
            CpuRise = NativeFieldAccess.Protected,
            GpuRise = NativeFieldAccess.Protected,
            Notes = "Stage 11 is reachable; its disabled rising transitions are preserved."
        });

    /// <summary>Predator PH16-73 (ZPC EC 1.05): 11x11-byte table with a protected Custom ceiling.</summary>
    public static NativeFanTableLayout Emira { get; } = new(
        layoutId: "PH16-73-ZPC",
        modelFamily: "Predator PH16-73 (ZPC EC 1.05)",
        recordCount: ZpcFanReference.StageCount,
        recordSize: ZpcFanReference.RecordSize,
        snapshotLength: StandardSnapshotLength,
        bigEndianRpm: true,
        stageCoupling: NativeStageCoupling.IndependentCpuGpu,
        hasFilterFlag: true,
        hasTerminalCustomCeiling: true,
        writableRecordCount: ZpcFanTableCompiler.WritableStageCount,
        leadInTargetEditable: true,
        customCeilingSource: "Stage 10 terminal RPM words (XRAM 0x0874 CPU / 0x0876 GPU; 6000/6100 RPM across all ROM slots).",
        supportedControlMethods:
            NativeFanControlMethods.WmiPercentageBoost |
            NativeFanControlMethods.NativeEcFanTable |
            NativeFanControlMethods.OfflineTableCompilation,
        writeCapability: NativeWriteCapability.FactoryQualifiedRpmTargets,
        restorationCapability: NativeRestorationCapability.Unverified,
        leadInPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.LeadIn,
            CpuRise: NativeFieldAccess.Editable,
            CpuFall: NativeFieldAccess.Editable,
            GpuRise: NativeFieldAccess.Editable,
            GpuFall: NativeFieldAccess.Editable,
            CpuTargetRpm: NativeFieldAccess.Editable,
            GpuTargetRpm: NativeFieldAccess.Editable,
            TransitionCounter: NativeFieldAccess.Editable,
            FilterFlag: NativeFieldAccess.Editable,
            IsTerminalCustomCeiling: false,
            IsReachableInNormalCooling: true,
            Notes: "Nonzero lead-in targets enter the EC feedback path through stage 1. Transition counters and filter flags are shared per physical record and shift with a simultaneous CPU+GPU lead-in only."),
        normalPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.Normal,
            CpuRise: NativeFieldAccess.Editable,
            CpuFall: NativeFieldAccess.Editable,
            GpuRise: NativeFieldAccess.Editable,
            GpuFall: NativeFieldAccess.Editable,
            CpuTargetRpm: NativeFieldAccess.Editable,
            GpuTargetRpm: NativeFieldAccess.Editable,
            TransitionCounter: NativeFieldAccess.Editable,
            FilterFlag: NativeFieldAccess.Editable,
            IsTerminalCustomCeiling: false,
            IsReachableInNormalCooling: true,
            Notes: "Separate CPU and GPU stage indices select independently adjustable RPM words. Counters/filters stay with the physical row under asymmetric lead-in shifts."),
        terminalPermissions: new NativeStageFieldPermissions(
            Role: NativeStageRole.Terminal,
            CpuRise: NativeFieldAccess.Protected,
            CpuFall: NativeFieldAccess.Protected,
            GpuRise: NativeFieldAccess.Protected,
            GpuFall: NativeFieldAccess.Protected,
            CpuTargetRpm: NativeFieldAccess.Protected,
            GpuTargetRpm: NativeFieldAccess.Protected,
            TransitionCounter: NativeFieldAccess.Protected,
            FilterFlag: NativeFieldAccess.Protected,
            IsTerminalCustomCeiling: true,
            IsReachableInNormalCooling: false,
            Notes: "Stage 10 supplies the verified Custom boost ceiling (6000/6100 RPM at XRAM 0x0874/0x0876) and must remain protected."));

    /// <summary>Predator PHN16-73 (Macan_ARX EC 1.08): 12x11-byte coupled table, physically verified writable.</summary>
    public static NativeFanTableLayout Macan { get; } = new(
        layoutId: "PHN16-73-Macan",
        modelFamily: "Predator PHN16-73 (Macan_ARX EC 1.08)",
        recordCount: NativeEcFanTableController.StageCount,
        recordSize: NativeEcFanTableController.RecordSize,
        snapshotLength: StandardSnapshotLength,
        bigEndianRpm: true,
        stageCoupling: NativeStageCoupling.CoupledCpuGpu,
        hasFilterFlag: true,
        hasTerminalCustomCeiling: true,
        writableRecordCount: NativeEcFanTableController.WritableStageCount,
        leadInTargetEditable: true,
        customCeilingSource: "Stage 11 terminal RPM words (XRAM 0x087F..0x0882; cooling-group specific).",
        supportedControlMethods:
            NativeFanControlMethods.WmiPercentageBoost |
            NativeFanControlMethods.DirectEcBoost |
            NativeFanControlMethods.NativeEcFanTable |
            NativeFanControlMethods.OfflineTableCompilation,
        writeCapability: NativeWriteCapability.ProductionVerifiedWritable,
        restorationCapability: NativeRestorationCapability.VerifiedXramAndModeRestore,
        leadInPermissions: Neo16S.LeadInPermissions,
        normalPermissions: Neo16S.NormalPermissions,
        terminalPermissions: Neo16S.TerminalPermissions with
        {
            Notes = "Stage 11 structural thresholds remain protected; CPU/GPU RPM ceiling words (0x087F..0x0882) may be overridden in Firmware Custom; Software Hybrid and Max retain factory ceilings."
        });

    private static NativeStageFieldPermissions ReadOnlyStage(NativeStageRole role) =>
        new(role, NativeFieldAccess.Protected, NativeFieldAccess.Protected, NativeFieldAccess.Protected,
            NativeFieldAccess.Protected, NativeFieldAccess.Protected, NativeFieldAccess.Protected,
            NativeFieldAccess.Protected, NativeFieldAccess.Unavailable, role == NativeStageRole.Terminal);

    public static NativeFanTableLayout Etron { get; } = new(
        "PH16-72-ZGWB-E", "Predator PH16-72 (ZGWB-E EC 1.05)", 12, 10, StandardSnapshotLength,
        bigEndianRpm: true, stageCoupling: NativeStageCoupling.IndependentCpuGpu, hasFilterFlag: false,
        hasTerminalCustomCeiling: true, writableRecordCount: 0, leadInTargetEditable: false,
        customCeilingSource: "Factory stage 11 RPM words at 0x0874 and 0x0876.",
        NativeFanControlMethods.DirectEcBoost, NativeWriteCapability.OfflineReadOnly,
        NativeRestorationCapability.Unverified, ReadOnlyStage(NativeStageRole.LeadIn),
        ReadOnlyStage(NativeStageRole.Normal), ReadOnlyStage(NativeStageRole.Terminal));

    public static IReadOnlyList<NativeFanTableLayout> AllLayouts { get; } = [Neo16S, Macan, Compass, Discovery, Emira, Etron];

    public static NativeFanTableLayout? TryGetForIdentity(FanReferenceIdentity? identity) =>
        FanHardwareProfileRegistry.TryResolve(identity)?.Layout;
}
