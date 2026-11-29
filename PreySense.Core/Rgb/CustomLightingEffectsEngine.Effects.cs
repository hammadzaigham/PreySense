using System;
using System.Drawing;

namespace PreySense.Rgb
{
    public sealed partial class CustomLightingEffectsEngine
    {
        #region Effect Generators

        private void GenerateRainbowCycleFrame(Color[] frame, double step)
        {
            for (int i = 0; i < 4; i++)
            {
                float hue = (float)((step * 48.0 + i * 90.0) % 360.0);
                frame[i] = HsvToRgb(hue, 1f, 1f);
            }
        }

        private void GeneratePoliceStrobeFrame(Color[] frame, int frameCount)
        {
            bool isBluePhase = ((frameCount / 4) % 2) == 0;
            Color blue = Color.FromArgb(0, 85, 255);
            Color red = Color.FromArgb(255, 0, 34);
            Color off = Color.FromArgb(5, 5, 10);

            frame[0] = isBluePhase ? blue : off;
            frame[1] = isBluePhase ? blue : off;
            frame[2] = isBluePhase ? off : red;
            frame[3] = isBluePhase ? off : red;
        }

        private void GenerateFireEmberFrame(Color[] frame, double step)
        {
            double f1 = Math.Sin(step * 1.8) * 0.15 + Math.Sin(step * 3.7) * 0.1;
            double f2 = Math.Sin(step * 1.8 + 1.2) * 0.18 + Math.Sin(step * 4.1 + 0.5) * 0.12;
            double f3 = Math.Sin(step * 1.8 + 2.4) * 0.16 + Math.Sin(step * 3.3 + 1.1) * 0.11;
            double f4 = Math.Sin(step * 1.8 + 3.6) * 0.19 + Math.Sin(step * 4.5 + 2.0) * 0.13;

            frame[0] = EmberColor(0.85 + f1);
            frame[1] = EmberColor(0.95 + f2);
            frame[2] = EmberColor(0.90 + f3);
            frame[3] = EmberColor(0.80 + f4);
        }

        private void GenerateMatrixCascadeFrame(Color[] frame, int frameCount)
        {
            int headPos = (frameCount / 3) % 6;
            for (int i = 0; i < 4; i++)
            {
                if (i == headPos)
                    frame[i] = Color.FromArgb(57, 255, 20);      // Bright electric green head
                else if (i == headPos - 1)
                    frame[i] = Color.FromArgb(0, 150, 25);      // Trailing phosphor
                else if (i == headPos - 2)
                    frame[i] = Color.FromArgb(0, 55, 12);       // Fading trail
                else
                    frame[i] = Color.FromArgb(0, 16, 4);        // Ambient matrix dark
            }
        }

        private void GenerateCylonScannerFrame(Color[] frame, int frameCount)
        {
            int[] seq = { 0, 1, 2, 3, 2, 1 };
            int active = seq[(frameCount / 3) % seq.Length];
            Color beam = _activeBrushColor.IsEmpty ? Color.FromArgb(255, 0, 50) : _activeBrushColor;
            Color dim = Color.FromArgb(12, 0, 6);

            for (int i = 0; i < 4; i++)
            {
                frame[i] = (i == active) ? beam : dim;
            }
        }

        private void GenerateAuroraDriftFrame(Color[] frame, double step)
        {
            double a1 = (Math.Sin(step * 0.45) + 1.0) / 2.0;
            double a2 = (Math.Sin(step * 0.45 + 0.85) + 1.0) / 2.0;
            double a3 = (Math.Sin(step * 0.45 + 1.70) + 1.0) / 2.0;
            double a4 = (Math.Sin(step * 0.45 + 2.55) + 1.0) / 2.0;

            Color teal = Color.FromArgb(0, 245, 212);
            Color violet = Color.FromArgb(123, 44, 191);

            frame[0] = LerpColor(teal, violet, (float)a1);
            frame[1] = LerpColor(teal, violet, (float)a2);
            frame[2] = LerpColor(teal, violet, (float)a3);
            frame[3] = LerpColor(teal, violet, (float)a4);
        }

        private void GenerateHeartbeatFrame(Color[] frame, double step)
        {
            Color c = _activeBrushColor.IsEmpty ? Color.FromArgb(255, 24, 64) : _activeBrushColor;
            double t = (step * 0.42) % 1.0;
            double pulse;
            if (t < 0.10) pulse = t / 0.10;
            else if (t < 0.20) pulse = 1.0 - ((t - 0.10) / 0.10);
            else if (t < 0.30) pulse = ((t - 0.20) / 0.10) * 0.62;
            else if (t < 0.40) pulse = 0.62 - ((t - 0.30) / 0.10) * 0.62;
            else pulse = 0.08;

            Color lit = ScaleColor(c, (float)Math.Clamp(pulse, 0.08, 1.0));
            for (int i = 0; i < 4; i++)
                frame[i] = lit;
        }

        private void GenerateLightningStormFrame(Color[] frame, int frameCount)
        {
            Color sky = Color.FromArgb(8, 10, 28);
            for (int i = 0; i < 4; i++)
                frame[i] = sky;

            int gap = Math.Max(5, 22 - _speed / 6);
            bool strike = (frameCount % gap) == 0 || _rng.NextDouble() < 0.06;
            if (!strike)
                return;

            int z = _rng.Next(4);
            Color bolt = _rng.NextDouble() < 0.45
                ? Color.FromArgb(235, 245, 255)
                : Color.FromArgb(110, 170, 255);
            frame[z] = bolt;
            if (z > 0) frame[z - 1] = ScaleColor(bolt, 0.32f);
            if (z < 3) frame[z + 1] = ScaleColor(bolt, 0.32f);
        }

        private void GenerateStarlightFrame(Color[] frame, double step)
        {
            Color night = Color.FromArgb(6, 8, 20);
            Color star = Color.FromArgb(210, 225, 255);
            for (int i = 0; i < 4; i++)
            {
                double twinkle = (Math.Sin(step * 1.35 + i * 1.73) + 1.0) / 2.0;
                twinkle = Math.Pow(twinkle, 5.0);
                frame[i] = LerpColor(night, star, (float)twinkle);
            }
        }

        /// <summary>
        /// NeonPulse â€“ User brush color breathing with a sharp attack/slow decay giving a neon sign flicker character.
        /// All zones throb in sync. At the peak a bright near-white flash fires before decaying slowly.
        /// Uses <paramref name="step"/> (continuous time).
        /// </summary>
        private void GenerateNeonPulseFrame(Color[] frame, double step)
        {
            Color base_ = _activeBrushColor.IsEmpty ? Color.FromArgb(255, 0, 255) : _activeBrushColor;

            // Normalise step to [0,1) cycle. Speed influences cycle length via speedStep accumulation.
            double t = (step * 0.28) % 1.0;

            // Sharp attack (0â†’peak in 8% of cycle) then slow exponential decay back to dim.
            double pulse;
            if (t < 0.08)
            {
                // Fast linear ramp up
                pulse = t / 0.08;
            }
            else
            {
                // Slow exponential decay
                double decay = (t - 0.08) / 0.92;
                pulse = Math.Exp(-decay * 3.5);
            }
            pulse = Math.Clamp(pulse, 0.04, 1.0);

            // At peak, flash toward white (neon over-drive)
            Color lit;
            if (pulse > 0.88)
            {
                float blend = (float)((pulse - 0.88) / 0.12); // 0â†’1 as pulseâ†’1
                Color overdriven = LerpColor(base_, Color.White, blend * 0.65f);
                lit = ScaleColor(overdriven, (float)pulse);
            }
            else
            {
                lit = ScaleColor(base_, (float)pulse);
            }

            for (int i = 0; i < 4; i++)
                frame[i] = lit;
        }

        /// <summary>
        /// PlasmaOrb â€“ Swirling hue-rotation plasma across zones. Each zone has a phase-offset sine wave on
        /// the HSV hue that oscillates back-and-forth rather than cycling continuously (unlike RainbowCycle).
        /// Uses <paramref name="step"/> (continuous time).
        /// </summary>
        private void GeneratePlasmaOrbFrame(Color[] frame, double step)
        {
            // Hue oscillates Â±120Â° around a rotating center so it feels "swirling" not just cycling.
            double centerHue = (step * 22.0) % 360.0;
            for (int i = 0; i < 4; i++)
            {
                double phase = i * (Math.PI / 2.0); // 90Â° apart per zone
                double swing = Math.Sin(step * 0.6 + phase) * 110.0; // Â±110Â° hue swing
                float hue = (float)((centerHue + swing + 360.0) % 360.0);
                // Saturation pulses slightly for extra life
                float sat = (float)(0.80 + Math.Sin(step * 1.1 + phase) * 0.20);
                frame[i] = HsvToRgb(hue, Math.Clamp(sat, 0.6f, 1f), 1f);
            }
        }

        /// <summary>
        /// GlitchStorm â€“ Cyberpunk RGB corruption. Normally all zones are very dark. Randomly triggers
        /// glitch bursts on 1â€“3 zones simultaneously with random saturated colors and very short duration.
        /// Uses <paramref name="frameCount"/> and <c>_rng</c>.
        /// </summary>
        private void GenerateGlitchStormFrame(Color[] frame, int frameCount)
        {
            Color dark = Color.FromArgb(4, 4, 8);
            for (int i = 0; i < 4; i++)
                frame[i] = dark;

            // Base glitch probability scales with speed.
            double glitchChance = 0.04 + (_speed / 100.0) * 0.22;

            // Periodic forced burst so it never feels completely dead.
            int burstPeriod = Math.Max(8, 35 - (int)(_speed * 0.27));
            bool forcedBurst = (frameCount % burstPeriod) == 0;

            if (!forcedBurst && _rng.NextDouble() > glitchChance)
                return;

            // Determine how many zones to glitch simultaneously (1â€“3).
            int glitchCount = forcedBurst ? _rng.Next(2, 4) : _rng.Next(1, 3);
            for (int g = 0; g < glitchCount; g++)
            {
                int z = _rng.Next(4);
                // Pick a fully saturated random hue.
                float hue = (float)(_rng.NextDouble() * 360.0);
                // Occasionally spike to near-white for a "data corruption" flash.
                Color glitchColor = _rng.NextDouble() < 0.18
                    ? Color.FromArgb(240, 240, 255)
                    : HsvToRgb(hue, 1f, 1f);
                frame[z] = glitchColor;
            }
        }

        /// <summary>
        /// BioHazard â€“ Toxic green/yellow ripple. A bright lime/yellow-green pulse ripples
        /// through zones 0â†’1â†’2â†’3â†’2â†’1 (ping-pong) with a trailing glow. Uses smooth lerp.
        /// Uses <paramref name="step"/> (continuous time).
        /// </summary>
        private void GenerateBioHazardFrame(Color[] frame, double step)
        {
            Color ambient = Color.FromArgb(5, 28, 2);
            Color midGlow = Color.FromArgb(60, 180, 0);
            Color peak = Color.FromArgb(180, 255, 0); // Bright yellow-green

            // Ping-pong: position in [0, 6) maps zone 0â†’1â†’2â†’3â†’2â†’1 (length 6 steps)
            double pos = (step * 0.55) % 6.0;

            for (int i = 0; i < 4; i++)
            {
                // Mirror index for ping-pong
                double mirrorPos = pos <= 3.0 ? pos : 6.0 - pos;
                double dist = Math.Abs(mirrorPos - i);
                double t;
                if (dist < 0.5)
                    t = 1.0 - dist * 1.5; // Peak bright
                else if (dist < 1.5)
                    t = Math.Max(0.0, 0.55 - (dist - 0.5) * 0.55); // Trailing glow
                else
                    t = 0.0;

                // Blend: low â†’ midGlow â†’ peak
                Color zoneColor;
                if (t > 0.6)
                    zoneColor = LerpColor(midGlow, peak, (float)((t - 0.6) / 0.4));
                else if (t > 0.0)
                    zoneColor = LerpColor(ambient, midGlow, (float)(t / 0.6));
                else
                    zoneColor = ambient;

                frame[i] = zoneColor;
            }
        }

        /// <summary>
        /// SolarFlare â€“ Coronal heat simulation. Base is deep red/orange. Bright flares of yellow-white
        /// randomly erupt on individual zones and quickly decay. Similar to LightningStorm but warm.
        /// Uses <paramref name="frameCount"/> and <c>_rng</c>.
        /// </summary>
        private void GenerateSolarFlareFrame(Color[] frame, int frameCount)
        {
            // Warm corona base â€” different brightness per zone for depth.
            Color[] coronaBase =
            {
                Color.FromArgb(100, 20, 0),
                Color.FromArgb(130, 35, 0),
                Color.FromArgb(110, 25, 0),
                Color.FromArgb(90,  18, 0),
            };

            for (int i = 0; i < 4; i++)
                frame[i] = coronaBase[i];

            // Eruption chance scales with speed.
            double eruptChance = 0.05 + (_speed / 100.0) * 0.18;
            int period = Math.Max(6, 28 - (int)(_speed * 0.22));
            bool periodic = (frameCount % period) == 0;

            if (!periodic && _rng.NextDouble() > eruptChance)
                return;

            // Choose eruption zone.
            int z = _rng.Next(4);

            // Pick eruption color: yellow-white to orange-white spectrum.
            double flareRoll = _rng.NextDouble();
            Color flare;
            if (flareRoll < 0.35)
                flare = Color.FromArgb(255, 255, 220); // Near-white solar peak
            else if (flareRoll < 0.65)
                flare = Color.FromArgb(255, 230, 80);  // Bright yellow
            else
                flare = Color.FromArgb(255, 160, 20);  // Orange-yellow

            frame[z] = flare;
            // Warm halo on adjacent zones (slower decay than lightning).
            if (z > 0) frame[z - 1] = LerpColor(coronaBase[z - 1], flare, 0.45f);
            if (z < 3) frame[z + 1] = LerpColor(coronaBase[z + 1], flare, 0.45f);
        }

        #endregion

        #region Color Utilities

        private static Color ScaleColor(Color c, float factor)
        {
            factor = Math.Clamp(factor, 0f, 1f);
            return Color.FromArgb(
                (int)Math.Round(c.R * factor),
                (int)Math.Round(c.G * factor),
                (int)Math.Round(c.B * factor)
            );
        }

        private static Color LerpColor(Color a, Color b, float t)
        {
            t = Math.Clamp(t, 0f, 1f);
            return Color.FromArgb(
                (int)Math.Round(a.R + (b.R - a.R) * t),
                (int)Math.Round(a.G + (b.G - a.G) * t),
                (int)Math.Round(a.B + (b.B - a.B) * t)
            );
        }

        private static Color EmberColor(double intensity)
        {
            intensity = Math.Clamp(intensity, 0.0, 1.2);
            int r = (int)Math.Min(255, 255 * intensity);
            int g = (int)Math.Min(255, (55 + (intensity * 120)) * 0.75);
            int b = (int)Math.Min(255, (intensity * 18));
            return Color.FromArgb(r, g, b);
        }

        private static Color HsvToRgb(float hue, float saturation, float value)
        {
            hue = ((hue % 360f) + 360f) % 360f;
            saturation = Math.Clamp(saturation, 0f, 1f);
            value = Math.Clamp(value, 0f, 1f);

            float c = value * saturation;
            float x = c * (1f - Math.Abs((hue / 60f) % 2f - 1f));
            float m = value - c;
            float r, g, b;
            if (hue < 60f) { r = c; g = x; b = 0f; }
            else if (hue < 120f) { r = x; g = c; b = 0f; }
            else if (hue < 180f) { r = 0f; g = c; b = x; }
            else if (hue < 240f) { r = 0f; g = x; b = c; }
            else if (hue < 300f) { r = x; g = 0f; b = c; }
            else { r = c; g = 0f; b = x; }

            return Color.FromArgb(
                (int)Math.Round((r + m) * 255f),
                (int)Math.Round((g + m) * 255f),
                (int)Math.Round((b + m) * 255f));
        }

        #endregion

        private static int GetIdleSeconds(uint lastInputTick)
        {
            if (lastInputTick == 0)
                return 0;

            uint idleMs = unchecked((uint)Environment.TickCount - lastInputTick);
            return (int)(idleMs / 1000);
        }

        public void Dispose()
        {
            if (_isDisposed) return;
            _isDisposed = true;
            StopAndWait();
        }
    }
}
