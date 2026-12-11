using System.Runtime.Intrinsics.X86;

namespace PreySense.Core.Hardware;

/// <summary>
/// Model-specific bitmasks for MSR_TEMPERATURE_TARGET TCC offset and
/// IA32_[PACKAGE]_THERM_STATUS digital readout fields.
/// Derived from Linux <c>drivers/thermal/intel/intel_tcc.c</c> (GPL-2.0, pattern only —
/// masks/values are Intel MSR field widths, not copied code). TjMax width is always 0xFF.
/// These are field masks, not per-SKU thermal-limit tables.
/// </summary>
public readonly record struct IntelTccTempMasks(uint TccOffset, uint DigitalReadout, uint PkgDigitalReadout)
{
    /// <summary>Linux default for CPUs not listed in intel_tcc_cpu_ids (recent client/server).</summary>
    public static IntelTccTempMasks Default { get; } = new(0x7F, 0xFF, 0xFF);

    public static IntelTccTempMasks Nehalem { get; } = new(0, 0x7F, 0x7F);
    public static IntelTccTempMasks HaswellX { get; } = new(0xF, 0x7F, 0x7F);
    public static IntelTccTempMasks Broadwell { get; } = new(0x3F, 0x7F, 0x7F);
    public static IntelTccTempMasks Goldmont { get; } = new(0x7F, 0x7F, 0x7F);
    public static IntelTccTempMasks TigerLake { get; } = new(0x3F, 0xFF, 0xFF);
    public static IntelTccTempMasks SapphireRapids { get; } = new(0x3F, 0x7F, 0xFF);

    /// <summary>True when MSR_TEMPERATURE_TARGET exposes a TCC offset field.</summary>
    public bool SupportsTccOffset => TccOffset != 0;

    /// <summary>Rejects unknown CPUs whose read-only masks are only inferred from the Linux default.</summary>
    public static IntelTccTempMasks? ResolveWritable(int family, int model)
    {
        if (family != 6) return null;
        var masks = Resolve(family, model);
        bool knownDefaultWidth = model is 0x5C or 0x5F or 0x7A or 0xAA or 0xAC or 0xBD or 0xC5 or 0xC6 or 0xCC;
        return masks.SupportsTccOffset && (masks != Default || knownDefaultWidth) ? masks : null;
    }

    /// <summary>Resolves masks from CPUID leaf 1 family/model (Intel only).</summary>
    public static IntelTccTempMasks ResolveForCurrentCpu()
    {
        if (!TryGetIntelFamilyModel(out int family, out int model))
            return Default;
        return Resolve(family, model);
    }

    public static IntelTccTempMasks Resolve(int family, int model)
    {
        if (family != 6)
            return Default;

        // Family-6 model IDs aligned with Linux intel-family.h / intel_tcc_cpu_ids groups.
        return model switch
        {
            // Nehalem → Sandy Bridge / client Haswell (no or legacy offset field)
            0x0E or 0x0F or 0x16 or 0x17 or 0x1A or 0x1D or 0x1E or 0x1F
                or 0x25 or 0x2C or 0x2E or 0x2F
                or 0x2A or 0x2D
                or 0x3A
                or 0x3C or 0x45 or 0x46
                or 0x1C or 0x26 or 0x27 or 0x35 or 0x36
                => Nehalem,

            // Ivy Bridge-X / Haswell-X / Broadwell-X/D / Skylake-X
            0x3E or 0x3F or 0x56 or 0x4F or 0x55 => HaswellX,

            // Broadwell client through Comet/Cannon/Ice/Rocket Lake; Lakefield; Silvermont/Airmont/Tremont; Xeon Phi
            0x3D or 0x47
                or 0x4E or 0x5E or 0x8E or 0x9E or 0xA5 or 0xA6 or 0x66
                or 0x6A or 0x6C or 0x7D or 0x7E or 0x9D or 0xA7
                or 0x8A
                or 0x37 or 0x4A or 0x4D or 0x5A or 0x5D or 0x4C or 0x75
                or 0x86 or 0x96 or 0x9C
                or 0x57 or 0x85
                => Broadwell,

            // Goldmont / Goldmont Plus
            0x5C or 0x5F or 0x7A => Goldmont,

            // Tiger Lake → Raptor Lake / Gracemont (ADL-N)
            0x8C or 0x8D
                or 0x97 or 0x9A or 0xB7 or 0xBA or 0xBF
                or 0xBE
                => TigerLake,

            // Sapphire / Emerald Rapids
            0x8F or 0xCF => SapphireRapids,

            // Unlisted modern client (Meteor/Arrow/Lunar/Panther Lake, …): Linux default
            // tcc_offset=0x7F (bits 30:24), digital_readout/pkg=0xFF — not in intel_tcc_cpu_ids.
            _ => Default
        };
    }

    public static bool TryGetIntelFamilyModel(out int family, out int model)
    {
        family = 0;
        model = 0;
        if (!X86Base.IsSupported) return false;
        var vendor = X86Base.CpuId(0, 0);
        if (vendor.Ebx != 0x756E6547 || vendor.Edx != 0x49656E69 || vendor.Ecx != 0x6C65746E)
            return false;

        uint eax = unchecked((uint)X86Base.CpuId(1, 0).Eax);
        int baseFamily = (int)((eax >> 8) & 0xF);
        int baseModel = (int)((eax >> 4) & 0xF);
        int extModel = (int)((eax >> 16) & 0xF);
        int extFamily = (int)((eax >> 20) & 0xFF);
        family = baseFamily == 0xF ? baseFamily + extFamily : baseFamily;
        model = (baseFamily == 0x6 || baseFamily == 0xF) ? baseModel + (extModel << 4) : baseModel;
        return true;
    }
}
