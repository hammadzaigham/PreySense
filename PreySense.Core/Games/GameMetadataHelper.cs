using System.Diagnostics;
using System.Runtime.InteropServices;

namespace PreySense.Core.Games;

/// <summary>
/// Extracted metadata for a game executable.
/// </summary>
public sealed record GameExecutableMetadata(
    string DisplayName,
    string? WorkingDirectory,
    string? ProductName,
    string? FileDescription,
    string? CompanyName);

/// <summary>
/// Extracts display name, working directory, and icon data from Windows executables
/// without requiring System.Drawing or WPF dependencies in PreySense.Core.
/// </summary>
public static class GameMetadataHelper
{
    private const int BiRgb = 0;
    private const uint DibRgbColors = 0;

    /// <summary>
    /// Extracts display name, working directory, and version metadata from an executable path.
    /// </summary>
    public static GameExecutableMetadata ExtractMetadata(string executablePath)
    {
        if (string.IsNullOrWhiteSpace(executablePath))
            return new GameExecutableMetadata(string.Empty, null, null, null, null);

        string? workingDir = GetWorkingDirectory(executablePath);
        string fallbackName = Path.GetFileNameWithoutExtension(executablePath);
        if (string.IsNullOrWhiteSpace(fallbackName))
            fallbackName = Path.GetFileName(executablePath);

        if (!File.Exists(executablePath))
            return new GameExecutableMetadata(fallbackName, workingDir, null, null, null);

        try
        {
            var info = FileVersionInfo.GetVersionInfo(executablePath);
            string? product = CleanMetadataString(info.ProductName);
            string? description = CleanMetadataString(info.FileDescription);
            string? company = CleanMetadataString(info.CompanyName);

            string displayName = product ?? description ?? fallbackName;
            return new GameExecutableMetadata(displayName, workingDir, product, description, company);
        }
        catch
        {
            return new GameExecutableMetadata(fallbackName, workingDir, null, null, null);
        }
    }

    /// <summary>
    /// Extracts a human-friendly display name from FileVersionInfo (ProductName -> FileDescription -> filename).
    /// </summary>
    public static string ExtractDisplayName(string executablePath)
        => ExtractMetadata(executablePath).DisplayName;

    /// <summary>
    /// Returns the parent directory of the executable, or null if unavailable.
    /// </summary>
    public static string? GetWorkingDirectory(string? executablePath)
    {
        if (string.IsNullOrWhiteSpace(executablePath))
            return null;

        try
        {
            string fullPath = Path.GetFullPath(executablePath.Trim());
            return Path.GetDirectoryName(fullPath);
        }
        catch
        {
            return null;
        }
    }

    /// <summary>
    /// Extracts the primary icon from an executable as a standard 32-bit ICO byte array, or null if none exists.
    /// </summary>
    public static byte[]? ExtractIconBytes(string executablePath, int desiredSize = 48)
    {
        if (string.IsNullOrWhiteSpace(executablePath) || !File.Exists(executablePath))
            return null;

        int size = Math.Clamp(desiredSize, 16, 256);
        IntPtr hIcon = IntPtr.Zero;

        try
        {
            IntPtr[] icons = new IntPtr[1];
            uint[] ids = new uint[1];
            uint extracted = PrivateExtractIconsW(executablePath, 0, size, size, icons, ids, 1, 0);
            if (extracted > 0 && icons[0] != IntPtr.Zero)
            {
                hIcon = icons[0];
            }
            else
            {
                IntPtr[] large = new IntPtr[1];
                IntPtr[] small = new IntPtr[1];
                uint count = ExtractIconExW(executablePath, 0, large, small, 1);
                if (count > 0)
                {
                    if (large[0] != IntPtr.Zero)
                    {
                        hIcon = large[0];
                        if (small[0] != IntPtr.Zero) DestroyIcon(small[0]);
                    }
                    else if (small[0] != IntPtr.Zero)
                    {
                        hIcon = small[0];
                    }
                }
            }

            if (hIcon == IntPtr.Zero)
                return null;

            return ConvertIconToIcoBytes(hIcon);
        }
        catch
        {
            return null;
        }
        finally
        {
            if (hIcon != IntPtr.Zero)
                DestroyIcon(hIcon);
        }
    }

    /// <summary>
    /// Extracts the primary icon from an executable and saves it to <paramref name="outputIcoPath"/>.
    /// </summary>
    public static bool ExtractIconToFile(string executablePath, string outputIcoPath, int desiredSize = 48)
    {
        if (string.IsNullOrWhiteSpace(outputIcoPath))
            return false;

        byte[]? bytes = ExtractIconBytes(executablePath, desiredSize);
        if (bytes == null || bytes.Length == 0)
            return false;

        try
        {
            string? dir = Path.GetDirectoryName(outputIcoPath);
            if (!string.IsNullOrEmpty(dir))
                Directory.CreateDirectory(dir);

            File.WriteAllBytes(outputIcoPath, bytes);
            return true;
        }
        catch
        {
            return false;
        }
    }

    private static string? CleanMetadataString(string? value)
    {
        if (string.IsNullOrWhiteSpace(value))
            return null;

        string trimmed = value.Trim();
        return trimmed.Length == 0 ? null : trimmed;
    }

    private static byte[]? ConvertIconToIcoBytes(IntPtr hIcon)
    {
        if (!GetIconInfo(hIcon, out ICONINFO iconInfo))
            return null;

        IntPtr screenDc = IntPtr.Zero;
        try
        {
            IntPtr bitmapHandle = iconInfo.hbmColor != IntPtr.Zero ? iconInfo.hbmColor : iconInfo.hbmMask;
            if (bitmapHandle == IntPtr.Zero)
                return null;

            if (GetObject(bitmapHandle, Marshal.SizeOf<BITMAP>(), out BITMAP bmp) == 0)
                return null;

            int width = bmp.bmWidth;
            int height = iconInfo.hbmColor != IntPtr.Zero ? Math.Abs(bmp.bmHeight) : Math.Abs(bmp.bmHeight) / 2;
            if (width <= 0 || height <= 0 || width > 256 || height > 256)
                return null;

            screenDc = GetDC(IntPtr.Zero);
            if (screenDc == IntPtr.Zero)
                return null;

            int pixelBytesLength = width * height * 4;
            byte[] pixels = new byte[pixelBytesLength];

            var bmi = new BITMAPINFO
            {
                bmiHeader = new BITMAPINFOHEADER
                {
                    biSize = (uint)Marshal.SizeOf<BITMAPINFOHEADER>(),
                    biWidth = width,
                    biHeight = height,
                    biPlanes = 1,
                    biBitCount = 32,
                    biCompression = BiRgb,
                    biSizeImage = (uint)pixelBytesLength
                }
            };

            int scanLines = GetDIBits(screenDc, bitmapHandle, 0, (uint)height, pixels, ref bmi, DibRgbColors);
            if (scanLines == 0)
                return null;

            int andMaskRowBytes = ((width + 31) / 32) * 4;
            int andMaskBytesLength = andMaskRowBytes * height;
            int dibHeaderSize = Marshal.SizeOf<BITMAPINFOHEADER>();
            int imageDataSize = dibHeaderSize + pixelBytesLength + andMaskBytesLength;

            using var ms = new MemoryStream(6 + 16 + imageDataSize);
            using var writer = new BinaryWriter(ms);

            // ICONDIR (6 bytes)
            writer.Write((ushort)0);
            writer.Write((ushort)1);
            writer.Write((ushort)1);

            // ICONDIRENTRY (16 bytes)
            writer.Write((byte)(width >= 256 ? 0 : width));
            writer.Write((byte)(height >= 256 ? 0 : height));
            writer.Write((byte)0);
            writer.Write((byte)0);
            writer.Write((ushort)1);
            writer.Write((ushort)32);
            writer.Write((uint)imageDataSize);
            writer.Write((uint)22);

            // BITMAPINFOHEADER (40 bytes) — height doubled for XOR + AND masks in ICO format
            writer.Write((uint)dibHeaderSize);
            writer.Write(width);
            writer.Write(height * 2);
            writer.Write((ushort)1);
            writer.Write((ushort)32);
            writer.Write((uint)BiRgb);
            writer.Write((uint)pixelBytesLength);
            writer.Write(0);
            writer.Write(0);
            writer.Write((uint)0);
            writer.Write((uint)0);

            // XOR mask (32bpp BGRA pixels) + AND mask (zeros)
            writer.Write(pixels);
            writer.Write(new byte[andMaskBytesLength]);
            writer.Flush();

            return ms.ToArray();
        }
        finally
        {
            if (screenDc != IntPtr.Zero)
                ReleaseDC(IntPtr.Zero, screenDc);
            if (iconInfo.hbmColor != IntPtr.Zero)
                DeleteObject(iconInfo.hbmColor);
            if (iconInfo.hbmMask != IntPtr.Zero)
                DeleteObject(iconInfo.hbmMask);
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ICONINFO
    {
        public bool fIcon;
        public int xHotspot;
        public int yHotspot;
        public IntPtr hbmMask;
        public IntPtr hbmColor;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BITMAP
    {
        public int bmType;
        public int bmWidth;
        public int bmHeight;
        public int bmWidthBytes;
        public ushort bmPlanes;
        public ushort bmBitsPixel;
        public IntPtr bmBits;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BITMAPINFOHEADER
    {
        public uint biSize;
        public int biWidth;
        public int biHeight;
        public ushort biPlanes;
        public ushort biBitCount;
        public uint biCompression;
        public uint biSizeImage;
        public int biXPelsPerMeter;
        public int biYPelsPerMeter;
        public uint biClrUsed;
        public uint biClrImportant;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BITMAPINFO
    {
        public BITMAPINFOHEADER bmiHeader;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern uint PrivateExtractIconsW(
        string lpszFile,
        int nIconIndex,
        int cxIcon,
        int cyIcon,
        [Out] IntPtr[] phicon,
        [Out] uint[] piconid,
        uint nIcons,
        uint flags);

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern uint ExtractIconExW(
        string lpszFile,
        int nIconIndex,
        [Out] IntPtr[] phiconLarge,
        [Out] IntPtr[] phiconSmall,
        uint nIcons);

    [DllImport("user32.dll")]
    private static extern bool DestroyIcon(IntPtr hIcon);

    [DllImport("user32.dll")]
    private static extern bool GetIconInfo(IntPtr hIcon, out ICONINFO piconinfo);

    [DllImport("gdi32.dll")]
    private static extern int GetObject(IntPtr hgdiobj, int cbBuffer, out BITMAP lpvObject);

    [DllImport("user32.dll")]
    private static extern IntPtr GetDC(IntPtr hWnd);

    [DllImport("user32.dll")]
    private static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);

    [DllImport("gdi32.dll")]
    private static extern int GetDIBits(
        IntPtr hdc,
        IntPtr hbm,
        uint start,
        uint cLines,
        [Out] byte[] lpvBits,
        ref BITMAPINFO lpbmi,
        uint usage);

    [DllImport("gdi32.dll")]
    private static extern bool DeleteObject(IntPtr hObject);
}
