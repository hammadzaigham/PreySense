namespace PreySense.Mode;

/// <summary>Wire layout and editor permissions established for a specific EC family.</summary>
internal readonly record struct NativeFanTableLayout(
    int RecordCount, int RecordSize, bool? IndependentStages, bool HasStageFilter,
    bool HasTerminalCustomCeiling, int WritableRecordCount, bool LeadInTargetEditable)
{
    internal static NativeFanTableLayout Neo16S => new(NativeEcFanTableController.StageCount,
        NativeEcFanTableController.RecordSize, false, true, true, NativeEcFanTableController.WritableStageCount, true);
    internal static NativeFanTableLayout Compass => new(CompassFanReference.StageCount,
        CompassFanReference.RecordSize, true, false, false, CompassFanReference.StageCount, true);
    internal static NativeFanTableLayout Emira => new(ZpcFanReference.StageCount,
        ZpcFanReference.RecordSize, null, true, true, 0, false);

    // Each graph boundary leads into a writable destination record. Lead-in is a level, not a boundary.
    internal int EditableGraphBoundaries => Math.Max(0, WritableRecordCount - 1);
}
