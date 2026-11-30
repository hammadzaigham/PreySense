using System.Collections.Generic;
using System.Windows.Media;

namespace PreySense.Frontend;

public static class ModeIconData
{
    public const string Eco = "M11 20a10 10 0 0010-10 25.9 25.9 0 00-1.04-7.281 1 1 0 00-1.755-.325C15.833 5.5 13 5.5 9.8 6.1A7 7 0 0011 20 M2 21a5 5 0 012.911-4.544C7.613 15.212 8.351 15.24 11 13";
    public const string Quiet = "M12.8 19.6A2 2 0 1 0 14 16H2 M17.5 8a2.5 2.5 0 1 1 2 4H2 M9.8 4.4A2 2 0 1 1 11 8H2";
    public const string Balanced = "M12 3v18 M19 8 l3 8a5 5 0 0 1-6 0zV7 M3 7h1a17 17 0 0 0 8-2 17 17 0 0 0 8 2h1 M5 8 l3 8a5 5 0 0 1-6 0zV7 M7 21h10";
    public const string Performance = "M12 14 l4-4 M3.34 19a10 10 0 1 1 17.32 0";
    public const string Turbo = "M15.914 4a1.5 1.5 0 00-2.474-1.561l-9 9A1.5 1.5 0 005.5 14h4.002a.5.5 0 01.471.666L8.086 20a1.5 1.5 0 002.475 1.56l9-9A1.5 1.5 0 0018.5 10h-3.997a.5.5 0 01-.472-.667z";
    public const string OptimusGpu = "M3 4H21V17H3ZM1 20H23M8 9H17M14 6L17 9L14 12M16 13H7M10 10L7 13L10 16";

    private static readonly Dictionary<string, Geometry> Cache = new();

    public static Geometry EcoGeometry => GetOrParse(Eco);
    public static Geometry QuietGeometry => GetOrParse(Quiet);
    public static Geometry BalancedGeometry => GetOrParse(Balanced);
    public static Geometry PerformanceGeometry => GetOrParse(Performance);
    public static Geometry TurboGeometry => GetOrParse(Turbo);
    public static Geometry OptimusGpuGeometry => GetOrParse(OptimusGpu);

    private static Geometry GetOrParse(string path)
    {
        lock (Cache)
        {
            if (!Cache.TryGetValue(path, out var geometry))
            {
                geometry = Geometry.Parse(path);
                geometry.Freeze();
                Cache[path] = geometry;
            }
            return geometry;
        }
    }
}
