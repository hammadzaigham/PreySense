namespace PreySense.Core.Configuration;

public enum ConfigurationPersistKind
{
    AcceptedInMemory,
    Persisted,
    PersistFailed
}

public sealed class ConfigurationChangeEventArgs : EventArgs
{
    public required long Revision { get; init; }
    public long? PersistedRevision { get; init; }
    public required ConfigurationPersistKind Kind { get; init; }
    public required PreySenseConfig Snapshot { get; init; }
    public string? Origin { get; init; }
    public Exception? Error { get; init; }
    public IReadOnlyList<string> Sections { get; init; } = Array.Empty<string>();
}

public sealed class ConfigurationPersistResult
{
    public required bool Succeeded { get; init; }
    public required long Revision { get; init; }
    public long PersistedRevision { get; init; }
    public bool SkippedUnchanged { get; init; }
    public Exception? Error { get; init; }

    public static ConfigurationPersistResult Ok(long revision, long persisted, bool skipped = false) => new()
    {
        Succeeded = true,
        Revision = revision,
        PersistedRevision = persisted,
        SkippedUnchanged = skipped
    };

    public static ConfigurationPersistResult Fail(long revision, long persisted, Exception error) => new()
    {
        Succeeded = false,
        Revision = revision,
        PersistedRevision = persisted,
        Error = error
    };
}
