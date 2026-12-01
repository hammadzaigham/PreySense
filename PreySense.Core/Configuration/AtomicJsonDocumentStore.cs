using System.Text;

namespace PreySense.Core.Configuration;

/// <summary>Same-directory atomic JSON replacement with durable flush. No backup files.</summary>
internal static class AtomicJsonDocumentStore
{
    public static void WriteAtomic(string targetPath, string json, string tempNamePrefix)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(targetPath);
        ArgumentNullException.ThrowIfNull(json);
        ArgumentException.ThrowIfNullOrWhiteSpace(tempNamePrefix);

        string? dir = Path.GetDirectoryName(targetPath);
        if (string.IsNullOrWhiteSpace(dir))
            throw new InvalidOperationException($"Configuration path '{targetPath}' has no directory.");
        Directory.CreateDirectory(dir);

        CleanupOrphanTemps(dir, tempNamePrefix);

        string tempFile = Path.Combine(dir, $"{tempNamePrefix}.{Guid.NewGuid():N}.tmp");
        try
        {
            using (var stream = new FileStream(tempFile, FileMode.Create, FileAccess.Write, FileShare.None, 4096,
                       FileOptions.WriteThrough))
            using (var writer = new StreamWriter(stream, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false)))
            {
                writer.Write(json);
                writer.Flush();
                stream.Flush(flushToDisk: true);
            }

            if (File.Exists(targetPath))
                File.Replace(tempFile, targetPath, destinationBackupFileName: null);
            else
                File.Move(tempFile, targetPath);
        }
        catch
        {
            try { if (File.Exists(tempFile)) File.Delete(tempFile); } catch { /* best-effort */ }
            throw;
        }
        finally
        {
            try { if (File.Exists(tempFile)) File.Delete(tempFile); } catch { /* best-effort */ }
        }
    }

    public static void CleanupOrphanTemps(string directory, string tempNamePrefix)
    {
        try
        {
            if (!Directory.Exists(directory)) return;
            foreach (string path in Directory.EnumerateFiles(directory, $"{tempNamePrefix}.*.tmp"))
            {
                try { File.Delete(path); } catch { /* best-effort */ }
            }
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }
}
