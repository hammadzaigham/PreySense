namespace PreySense.Core.Configuration;

public sealed record ApplicationPalette(
    string Background, string Surface, string Control, string Text,
    string Secondary, string Border, string Accent)
{
    public bool IsValid() => new[] { Background, Surface, Control, Text, Secondary, Border, Accent }.All(ThemePalettes.IsRgb);
}

public sealed record OverlayPalette(
    string Background, string Text, string Label, string Accent, string CpuGraph, string GpuGraph, string Outline)
{
    public bool IsValid() => new[] { Background, Text, Label, Accent, CpuGraph, GpuGraph, Outline }.All(ThemePalettes.IsRgb);
}

public static class ThemePalettes
{
    public static ApplicationPalette Application(ApplicationTheme theme, GeneralConfig? general = null) => theme switch
    {
        ApplicationTheme.Light => new("#F3F4F6", "#FFFFFF", "#F3F4F6", "#111418", "#4D5562", "#E2E6ED", "#007A8C"),
        ApplicationTheme.Charcoal => new("#0C0D10", "#14161B", "#1B1E25", "#F2F4F8", "#A2AAB8", "#2A2E38", "#00AEC7"),
        ApplicationTheme.Custom => general?.CustomTheme is { } custom && IsReadable(custom) ? custom : Application(ApplicationTheme.Graphite),
        ApplicationTheme.Graphite => new("#181818", "#232323", "#2E2E2E", "#F6F5F1", "#C2BFB8", "#53514F", "#C8DFC3"),
        ApplicationTheme.Midnight => new("#0B1120", "#111B2E", "#1B2941", "#EDF3FF", "#B3C4E2", "#3C5276", "#88B6FF"),
        ApplicationTheme.Predator => new("#100F1B", "#19172A", "#25223B", "#F3EDFF", "#C4BAE0", "#534A72", "#68E4E5"),
        ApplicationTheme.Nord => new("#252B36", "#2E3440", "#3B4252", "#ECEFF4", "#C6D0E0", "#63738C", "#88C0D0"),
        ApplicationTheme.Mocha => new("#181825", "#1E1E2E", "#313244", "#CDD6F4", "#BAC2DE", "#585B70", "#F5C2B8"),
        ApplicationTheme.OledBlack => new("#000000", "#08080A", "#121216", "#F4F6FA", "#A3ACB9", "#24262E", "#38BDF8"),
        ApplicationTheme.Obsidian => new("#0F1014", "#171920", "#222530", "#F0F2F7", "#A9B1C2", "#343948", "#A78BFA"),
        ApplicationTheme.Ember => new("#171110", "#221917", "#2F2320", "#FAF1EE", "#CEB9B2", "#4E3A34", "#F97316"),
        ApplicationTheme.Forest => new("#0F1713", "#16221C", "#203028", "#EEF7F2", "#B2C9BC", "#354D40", "#34D399"),
        ApplicationTheme.Paper => new("#F6F3EC", "#FFFDF9", "#EDE8DD", "#1C1B18", "#59554C", "#D6CFC0", "#2F6F5E"),
        _ => new("#000000", "#080808", "#181818", "#F2F4F8", "#A2AAB8", "#222222", "#00AEC7")
    };

    public static OverlayPalette? Overlay(OverlayTheme theme, GeneralConfig? general = null) => theme switch
    {
        // Dark is the true-black overlay appearance (former AMOLED palette folded in).
        OverlayTheme.Dark => new("#000000", "#F5F5F7", "#BBC4D2", "#00AEC7", "#00AEC7", "#A78BFA", "#000000"),
        OverlayTheme.Predator => new("#151023", "#F9F4FF", "#D6C5F0", "#69F5E6", "#69F5E6", "#C4A5FF", "#100B19"),
        OverlayTheme.Cyberpunk => new("#1C102A", "#FFF2FE", "#F5BBE5", "#FCE66D", "#56DFFF", "#E59BFF", "#10091B"),
        OverlayTheme.Terminal => new("#07180F", "#D7FFE3", "#A4E3B5", "#89FFAA", "#72E7BB", "#C1AEF7", "#06110A"),
        OverlayTheme.Nord => new("#252B36", "#ECEFF4", "#C6D0E0", "#A3D3E1", "#88C0D0", "#BBA5DD", "#151A22"),
        OverlayTheme.Mocha => new("#1E1E2E", "#E4EAFD", "#BAC2DE", "#F5C2B8", "#94E2D5", "#CBA6F7", "#141421"),
        OverlayTheme.Amber => new("#251907", "#FFF2CC", "#E8CB8B", "#FFD073", "#85D8D1", "#D4B0EC", "#150E05"),
        OverlayTheme.Ice => new("#0B1F2B", "#EEF9FF", "#B3D5E6", "#A2ECFF", "#77CDE8", "#B6ACFA", "#07131B"),
        OverlayTheme.Minimal => new("#000000", "#FFFFFF", "#F0F3F8", "#FFFFFF", "#138AA0", "#865AD7", "#000000"),
        OverlayTheme.MatchApplication when general is not null => MatchApplication(general),
        _ => null
    };

    public static (string Cpu, string Gpu) OverlayGraphs(OverlayTheme theme, OverlayPalette? palette) =>
        palette is not null ? (palette.CpuGraph, palette.GpuGraph) :
        theme == OverlayTheme.Light ? ("#006C80", "#6941B5") : ("#00AEC7", "#A78BFA");

    private static OverlayPalette MatchApplication(GeneralConfig general)
    {
        var theme = general.Theme ?? GeneralConfig.DefaultTheme;
        var app = Application(theme, general);
        var (cpu, gpu) = theme switch
        {
            ApplicationTheme.Graphite => ("#90D2CF", "#CAB5E0"),
            ApplicationTheme.Midnight => ("#7DD3FC", "#BEA7F7"),
            ApplicationTheme.Predator => ("#68E4E5", "#C4A5FF"),
            ApplicationTheme.Nord => ("#88C0D0", "#BBA5DD"),
            ApplicationTheme.Mocha => ("#94E2D5", "#CBA6F7"),
            ApplicationTheme.OledBlack => ("#38BDF8", "#A78BFA"),
            ApplicationTheme.Obsidian => ("#A78BFA", "#38BDF8"),
            ApplicationTheme.Ember => ("#FB923C", "#F472B6"),
            ApplicationTheme.Forest => ("#34D399", "#60A5FA"),
            ApplicationTheme.Paper => ("#2F6F5E", "#7C3AED"),
            _ => OverlayGraphs(theme == ApplicationTheme.Light ? OverlayTheme.Light : OverlayTheme.Dark, null)
        };
        return new(app.Background, app.Text, app.Secondary, app.Accent, cpu, gpu, app.Background);
    }

    public static double Luminance(string hex)
    {
        static double Linear(string value, int offset)
        {
            double channel = Convert.ToByte(value.Substring(offset, 2), 16) / 255d;
            return channel <= 0.04045 ? channel / 12.92 : Math.Pow((channel + 0.055) / 1.055, 2.4);
        }
        return 0.2126 * Linear(hex, 1) + 0.7152 * Linear(hex, 3) + 0.0722 * Linear(hex, 5);
    }

    public static bool IsReadable(ApplicationPalette palette)
    {
        if (!palette.IsValid()) return false;
        foreach (var surface in new[] { palette.Background, palette.Surface, palette.Control })
        foreach (var text in new[] { palette.Text, palette.Secondary })
        {
            double a = Luminance(surface), b = Luminance(text);
            if ((Math.Max(a, b) + 0.05) / (Math.Min(a, b) + 0.05) < 4.5) return false;
        }
        return true;
    }

    public static bool IsRgb(string? color) =>
        color is { Length: 7 } && color[0] == '#' && color.AsSpan(1).IndexOfAnyExcept("0123456789abcdefABCDEF") < 0;
}
