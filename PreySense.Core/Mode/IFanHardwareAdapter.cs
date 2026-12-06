using System;

namespace PreySense.Mode;

/// <summary>
/// Thin hardware-family adapter owning only family-specific EC wire encoding,
/// coherent snapshot reads, factory-table verification, table writes, and restoration.
/// Orchestration, ownership tracking, and lifecycle recovery live in <see cref="FanControlCoordinator"/>.
/// </summary>
public interface IFanHardwareAdapter
{
    FanFamilyId Family { get; }
    bool HasOwnedTable { get; }
    bool RequiresResumeOwnershipProof { get; }

    bool TryReadLiveFactoryTable(byte wmiMode, int variantBit, out FactoryFanTable? table, out string? sourceDetail);
    bool TryVerifyFactoryTable(byte wmiMode, int variantBit, out string detail);
    bool TryApplyTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail);
    bool TryRestoreFactoryTable(byte wmiMode, int variantBit, out string detail);
    bool TryEncodeFirmwareProfile(FanCurveProfile profile, FactoryFanTable factory, out byte[] bytes, out string? error);
    bool VerifyOwnedTableAfterResume(byte wmiMode, int variantBit, ReadOnlySpan<byte> expectedOwnedTable132);
}
