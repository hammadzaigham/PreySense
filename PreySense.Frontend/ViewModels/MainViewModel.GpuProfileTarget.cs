using PreySense.Core.Configuration;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private static ModeTuningConfig ProfileForMode(TuningConfig tuning, byte mode) => mode switch
    {
        0 => tuning.Quiet, 1 => tuning.Balanced, 4 => tuning.Performance,
        5 => tuning.Turbo, 6 => tuning.Eco, _ => throw new ArgumentOutOfRangeException(nameof(mode))
    };
}
