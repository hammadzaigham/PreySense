namespace PreySense.GpuPower.Runtime;

public sealed record RecoveryAcknowledgement(
    string Classification, string BootSession, string Identity, DateTimeOffset AcceptedUtc,
    IReadOnlyDictionary<string, string> FileSha256);
