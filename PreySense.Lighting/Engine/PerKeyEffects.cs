using PreySense.Lighting.Engine;

namespace PreySense.Lighting;

public sealed class DazzlingEffect : IEffect
{
    public string Id => "dazzling";
    public string Name => "Dazzling";
    public string Category => EffectCategory.Celebrations;

    public void Render(Frame frame, in EffectContext ctx)
    {
        double phase = ctx.Time / 2.4;
        uint cycle = (uint)phase;
        double fade = 0.5 - 0.5 * Math.Cos(Math.PI * (phase - cycle));
        foreach (int cell in KeyGeometry.Cells)
        {
            var from = Rgb.FromHsv(HardwarePreviewHash.Mix((uint)cell, cycle) % 360);
            var to = Rgb.FromHsv(HardwarePreviewHash.Mix((uint)cell, cycle + 1) % 360);
            frame[cell] = Rgb.Lerp(from, to, fade);
        }
    }
}

public sealed class BlueMatrixEffect : IEffect
{
    public string Id => "blue-matrix";
    public string Name => "Matrix";
    public string Category => EffectCategory.Animated;

    public void Render(Frame frame, in EffectContext ctx)
    {
        // Five staggered pulses. Pick a new key only when its previous pulse has faded out.
        var keys = KeyGeometry.Cells;
        for (int i = 0; i < 5; i++)
        {
            double phase = ctx.Time / 5 + i / 5.0;
            uint hash = HardwarePreviewHash.Mix((uint)i, (uint)phase);
            int cell = keys[(int)(hash % keys.Count)];
            double level = 0.5 - 0.5 * Math.Cos(2 * Math.PI * phase);
            frame[cell] = EffectMath.Max(frame[cell], new Rgb(0, 90, 255).Scale(level));
        }
    }
}
