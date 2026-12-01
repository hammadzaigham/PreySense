using System.Text.RegularExpressions;

namespace PreySense.Core.Diagnostics;

/// <summary>
/// Redacts PII, personal paths, credentials, API keys, serial numbers, and machine identifiers
/// from diagnostic text before display or clipboard export.
/// </summary>
public static partial class DiagnosticReportSanitizer
{
    private const string Redacted = "<redacted>";

    private static readonly string? CachedUserProfile = TryGetFolder(Environment.SpecialFolder.UserProfile);
    private static readonly string? CachedLocalAppData = TryGetFolder(Environment.SpecialFolder.LocalApplicationData);
    private static readonly string? CachedAppData = TryGetFolder(Environment.SpecialFolder.ApplicationData);
    private static readonly string? CachedUserName = TryGetEnv(() => Environment.UserName);
    private static readonly string? CachedMachineName = TryGetEnv(() => Environment.MachineName);

    public static string Sanitize(
        string? input,
        string? userName = null,
        string? machineName = null,
        string? userProfilePath = null,
        string? localAppDataPath = null,
        string? appDataPath = null)
    {
        if (string.IsNullOrEmpty(input))
            return string.Empty;

        string text = input;

        string? resolvedProfile = userProfilePath ?? CachedUserProfile;
        string? resolvedLocalAppData = localAppDataPath ?? CachedLocalAppData;
        string? resolvedAppData = appDataPath ?? CachedAppData;
        string? resolvedUser = userName ?? CachedUserName;
        string? resolvedMachine = machineName ?? CachedMachineName;

        text = ReplaceLiteral(text, resolvedLocalAppData, "%LOCALAPPDATA%");
        text = ReplaceLiteral(text, resolvedAppData, "%APPDATA%");
        text = ReplaceLiteral(text, resolvedProfile, "%USERPROFILE%");

        text = WindowsUserPathRegex().Replace(text, "$1" + Redacted);
        text = CredentialsKeyValueRegex().Replace(text, "$1" + Redacted);
        text = CliSecretArgRegex().Replace(text, "$1" + Redacted);
        text = BearerTokenRegex().Replace(text, "$1" + Redacted);
        text = SerialIdentifierRegex().Replace(text, "$1" + Redacted);
        text = GuidRegex().Replace(text, Redacted);

        if (!string.IsNullOrWhiteSpace(resolvedUser) && resolvedUser.Length >= 3)
            text = Regex.Replace(text, $@"(?<![A-Za-z0-9_]){Regex.Escape(resolvedUser)}(?![A-Za-z0-9_])", Redacted, RegexOptions.IgnoreCase);

        if (!string.IsNullOrWhiteSpace(resolvedMachine) && resolvedMachine.Length >= 3)
            text = Regex.Replace(text, $@"(?<![A-Za-z0-9_]){Regex.Escape(resolvedMachine)}(?![A-Za-z0-9_])", Redacted, RegexOptions.IgnoreCase);

        return text;
    }

    private static string ReplaceLiteral(string text, string? target, string replacement)
    {
        if (string.IsNullOrWhiteSpace(target) || target.Length < 4)
            return text;
        return Regex.Replace(text, Regex.Escape(target), replacement, RegexOptions.IgnoreCase);
    }

    private static string? TryGetFolder(Environment.SpecialFolder folder)
    {
        try { return Environment.GetFolderPath(folder); }
        catch { return null; }
    }

    private static string? TryGetEnv(Func<string> getter)
    {
        try { return getter(); }
        catch { return null; }
    }

    [GeneratedRegex(@"([A-Za-z]:[\\/]+Users[\\/]+)([^\\/\s""']+)", RegexOptions.IgnoreCase)]
    private static partial Regex WindowsUserPathRegex();

    [GeneratedRegex(@"((?:api[_-]?key|steamgriddb(?:_?api)?_?key|x-api-key|token|secret|password|passwd|credential)\s*[:=]\s*[""']?)([^\s""',;]+)", RegexOptions.IgnoreCase)]
    private static partial Regex CredentialsKeyValueRegex();

    [GeneratedRegex(@"(--?(?:api[_-]?key|steamgriddb[_-]?key|token|secret|password|passwd)\s+[""']?)([^\s""']+)", RegexOptions.IgnoreCase)]
    private static partial Regex CliSecretArgRegex();

    [GeneratedRegex(@"((?:Authorization\s*:\s*)?Bearer\s+)([A-Za-z0-9\-._~+/]{6,}=*)", RegexOptions.IgnoreCase)]
    private static partial Regex BearerTokenRegex();

    [GeneratedRegex(@"((?:serial(?:\s*number)?|s/n|sn|machine\s*guid|machine\s*id|system\s*uuid|bios\s*uuid)\s*[:=]\s*[""']?)([A-Za-z0-9\-{}]{4,})", RegexOptions.IgnoreCase)]
    private static partial Regex SerialIdentifierRegex();

    [GeneratedRegex(@"\{?[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\}?")]
    private static partial Regex GuidRegex();
}
