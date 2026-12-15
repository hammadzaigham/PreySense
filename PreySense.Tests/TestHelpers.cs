namespace PreySense.Tests;

internal static class TestRepoPaths
{
    public static string FindRepoRoot()
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            if (File.Exists(Path.Combine(dir, "PreySense.slnx")) ||
                File.Exists(Path.Combine(dir, "PreySense.Core", "PreySense.Core.csproj")))
                return dir;
            dir = Path.GetDirectoryName(dir);
        }
        throw new DirectoryNotFoundException("Could not locate PreySense repository root.");
    }
}

internal sealed class TempDirectoryScope : IDisposable
{
    public TempDirectoryScope(string prefix = "PreySenseTest-")
    {
        DirectoryPath = Path.Combine(Path.GetTempPath(), prefix + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(DirectoryPath);
    }

    public string DirectoryPath { get; }

    public string FilePath(string fileName) => Path.Combine(DirectoryPath, fileName);

    public void Dispose()
    {
        try
        {
            if (Directory.Exists(DirectoryPath))
                Directory.Delete(DirectoryPath, recursive: true);
        }
        catch
        {
        }
    }
}
