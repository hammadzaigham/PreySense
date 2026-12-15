// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Text.Json.Serialization;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Layout;

namespace PreySense.Lighting.Profiles;

/// <summary>The light bar's built-in animations (RaptorSense profile compatibility).</summary>
[JsonConverter(typeof(JsonStringEnumConverter))]
public enum LightBarMode : byte
{
    Breathing = 1, Neon = 2, Rainbow = 3, Wave = 4, Ripple = 5, Scanner = 6, Strobe = 7,
}

/// <summary>Optional light-bar section inside a lighting <see cref="Profile"/>.</summary>
public sealed record LightBarRequest
{
    public LightBarMode? Mode { get; init; }
    public string Color { get; init; } = Rgb.PredatorTeal.ToString();
    public IReadOnlyList<string> Zones { get; init; } = [];
    public int Brightness { get; init; } = 100;
    public int Speed { get; init; } = 5;
}

/// <summary>A saved lighting setup. Stored as readable JSON so people can share and hand-edit them.</summary>
public sealed record Profile
{
    public string Name { get; init; } = "";

    /// <summary>Effect id, e.g. "static", "custom", "ripple".</summary>
    public string Effect { get; init; } = "static";

    public string Color { get; init; } = Rgb.PredatorTeal.ToString();

    public string Color2 { get; init; } = "FF0080";

    public double Speed { get; init; } = 1;

    /// <summary>"Auto" colour: rainbow colours instead of colour 1.</summary>
    public bool AutoColor { get; init; }

    /// <summary>Id of a typing effect layered on top, or null.</summary>
    public string? Overlay { get; init; }

    /// <summary>0..100 brightness percent, or -1 to leave brightness unchanged.</summary>
    public int Brightness { get; init; } = -1;

    /// <summary>Painted keys by label (see <see cref="KeyMap"/>), as RRGGBB. Keys not listed are off.</summary>
    public Dictionary<string, string> Keys { get; init; } = [];

    /// <summary>Name of the key animation that plays when <see cref="Effect"/> is "animation" (see <see cref="AnimationStore"/>).</summary>
    public string? Animation { get; init; }

    /// <summary>Optional rear light bar section preserved for profile round-trips.</summary>
    public LightBarRequest? LightBar { get; init; }

    /// <summary>Snapshot of what the engine and the painted layout show now.</summary>
    public static Profile Capture(string name, UnifiedLightingEngine engine, LightBarRequest? lightBar = null)
    {
        ArgumentNullException.ThrowIfNull(engine);
        var currentEffect = engine.Effect;
        var settings = engine.Settings;
        return new Profile
        {
            Name = name,
            LightBar = lightBar,
            Effect = currentEffect.Id,
            Animation = currentEffect == Effects.Animation ? Effects.Animation.Animation?.Name : null,
            Color = settings.Color.ToString(),
            Color2 = settings.Color2.ToString(),
            Speed = settings.Speed,
            AutoColor = settings.AutoColor,
            Overlay = engine.Overlay?.Id,
            Brightness = engine.BrightnessPercent,
            Keys = KeyMap.Keys
                .Where(k => Effects.Painted[k.Cell] != Rgb.Black)
                .ToDictionary(k => k.Label, k => Effects.Painted[k.Cell].ToString()),
        };
    }

    /// <summary>Loads this profile into <paramref name="engine"/> and the painted layout. Unknown keys and bad colours are skipped.</summary>
    public void ApplyTo(UnifiedLightingEngine engine, string? animationsFolder = null)
    {
        ArgumentNullException.ThrowIfNull(engine);

        engine.UpdateSettings(s =>
        {
            if (Rgb.TryParse(Color, out var c1)) s.Color = c1;
            if (Rgb.TryParse(Color2, out var c2)) s.Color2 = c2;
            s.Speed = double.IsFinite(Speed) ? Math.Clamp(Speed, 0.1, 4.0) : 1.0;
            s.AutoColor = AutoColor;
        });

        if (Brightness >= 0)
            engine.BrightnessPercent = Math.Clamp(Brightness, 0, 100);

        Effects.Painted.Fill(Rgb.Black);
        foreach (var (label, hex) in Keys)
        {
            if (KeyMap.Find(label) is { } key && Rgb.TryParse(hex, out var color))
                Effects.Painted[key.Cell] = color;
        }

        var effect = Effects.Find(Effect) ?? Effects.Painted;
        if (effect == Effects.Animation)
        {
            // A missing animation (deleted, or a profile shared without it) shows the painted keys instead of nothing.
            var animation = string.IsNullOrWhiteSpace(Animation) ? null : AnimationStore.Load(Animation, animationsFolder);
            if (animation is null) effect = Effects.Painted;
            else Effects.Animation.Show(animation.Compile(), fromStart: true);
        }

        engine.Effect = effect;
        engine.Overlay = Overlay is null ? null : Effects.Find(Overlay) is { WorksAsOverlay: true } top ? top : null;
    }
}
