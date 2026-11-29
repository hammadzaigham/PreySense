using System.Text.Json;
using System.Security.Cryptography;


namespace PreySense.GpuPower.Runtime;

public sealed record RecoveryRecord(string Identity, uint TargetMw, RuntimeObservation Original,
    RuntimeState State, string Details, DateTimeOffset UpdatedUtc);

public sealed class RuntimeRecovery : IRuntimeRecovery
{
    private readonly string root;
    private readonly string nvpwrRoot;
    private readonly Func<string>? currentBootSession;
    private string Pending => Path.Combine(root, "runtime-recovery.json");

    public RuntimeRecovery(string? root = null, string? nvpwrRoot = null, Func<string>? currentBootSession = null)
    {
        string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        this.currentBootSession = currentBootSession;
        this.root = root ?? Path.Combine(local, "PreySense", "GpuPower");
        this.nvpwrRoot = nvpwrRoot ?? Path.Combine(local, "NvpwrControl", "state");
    }

    public RecoveryAssessment Inspect()
    {
        try
        {
            if (File.Exists(Pending))
            {
                var saved = JsonSerializer.Deserialize<RecoveryRecord>(File.ReadAllText(Pending));
                return saved is null
                    ? new(RuntimeState.ManualIntervention, "GPU power recovery record is invalid.")
                    : new(RuntimeState.PendingRecovery, $"GPU power recovery pending since {saved.UpdatedUtc:u}. {saved.Details}");
            }
            foreach (string name in new[] { "pcf-platform-policy-v2.txt", "compact-apply-journal.json" })
            {
                string path = Path.Combine(nvpwrRoot, name);
                if (!File.Exists(path) || IsAcknowledgedHistorical(path)) continue;
                string state;
                if (name.EndsWith(".json", StringComparison.Ordinal))
                {
                    using var doc = JsonDocument.Parse(File.ReadAllText(path));
                    state = doc.RootElement.GetProperty("State").GetString() ?? "";
                }
                else
                    state = File.ReadLines(path).FirstOrDefault(s => s.StartsWith("State=", StringComparison.Ordinal))?[6..] ?? "";
                if (state is not "RESTORED" and not "COMMITTED")
                    return new(RuntimeState.ManualIntervention,
                        $"NvpwrControl {name} is {state}. Original evidence is preserved; exact PCF recovery requires manual assessment.");
            }
            return new(RuntimeState.Ready, "No current recovery block. Accepted historical records remain preserved separately.");
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException or KeyNotFoundException or InvalidOperationException)
        {
            return new(RuntimeState.ManualIntervention, "Recovery evidence could not be inspected: " + ex.Message);
        }
    }

    private RecoveryAcknowledgement? LoadAcknowledgement()
    {
        string path = Path.Combine(root, "historical-recovery-acknowledgement.json");
        if (currentBootSession == null || !File.Exists(path)) return null;
        var saved = JsonSerializer.Deserialize<RecoveryAcknowledgement>(File.ReadAllText(path));
        return saved?.Classification == "HISTORICAL_UNVERIFIED_RESTORE_POST_RESTART" &&
            saved.BootSession == currentBootSession() ? saved : null;
    }

    private bool IsAcknowledgedHistorical(string path)
    {
        var saved = LoadAcknowledgement();
        if (saved == null || !saved.FileSha256.TryGetValue(Path.GetFullPath(path), out string? expected))
            return false;
        string actual = Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(path)));
        return actual.Equals(expected, StringComparison.OrdinalIgnoreCase);
    }

    public void Prepare(string identity, uint target, RuntimeObservation original)
    {
        Directory.CreateDirectory(root);
        var accepted = LoadAcknowledgement();
        if (accepted != null && accepted.Identity != identity)
            throw new InvalidOperationException("Historical recovery acknowledgement belongs to another GPU.");
        var assessment = Inspect();
        if (assessment.BlocksApply) throw new InvalidOperationException(assessment.Details);
        var record = new RecoveryRecord(identity, target, original, RuntimeState.PendingRecovery,
            "Prepared before native dispatch. No automatic restoration is authorized.", DateTimeOffset.UtcNow);
        using var file = new FileStream(Pending, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        JsonSerializer.Serialize(file, record);
        file.Flush(true);
    }

    public void Record(RuntimeState state, string details)
    {
        var record = JsonSerializer.Deserialize<RecoveryRecord>(File.ReadAllText(Pending))
            ?? throw new IOException("Recovery record is invalid.");
        if (!RecoveryTransitions.Allows(record.State, state))
            throw new InvalidOperationException($"Recovery transition {record.State} to {state} lacks verification.");
        var updated = record with { State = state, Details = details, UpdatedUtc = DateTimeOffset.UtcNow };
        string temp = Pending + ".tmp";
        using (var file = new FileStream(temp, FileMode.Create, FileAccess.Write, FileShare.None))
        {
            JsonSerializer.Serialize(file, updated);
            file.Flush(true);
        }
        File.Move(temp, Pending, true);
        if (state is RuntimeState.Verified or RuntimeState.RecoveredVerified or RuntimeState.RejectedNoMutation)
        {
            string archive = Path.Combine(root, "runtime-history");
            Directory.CreateDirectory(archive);
            File.Move(Pending, Path.Combine(archive, Guid.NewGuid().ToString("N") + ".json"));
        }
    }
}
