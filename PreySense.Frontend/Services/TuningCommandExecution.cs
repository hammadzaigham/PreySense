using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Gpu;

namespace PreySense.Frontend.Services;

internal static class TuningCommandExecution
{
    private const string Usage =
        "PreySense.exe --tune [--pl1 W] [--pl2 W] [--tau SECONDS] [--gpu-power-limit W | --clear-gpu-power-limit]";

    [DllImport("kernel32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool AttachConsole(uint processId);

    internal static int Run(string[] args, string mutexName)
    {
        AttachConsole(uint.MaxValue);
        if (TuningCommand.IsHelpRequest(args))
        {
            Console.WriteLine(Usage);
            Console.WriteLine("Options:");
            Console.WriteLine("  --pl1 W                   CPU sustained power limit (5..250 W)");
            Console.WriteLine("  --pl2 W                   CPU burst power limit (5..250 W)");
            Console.WriteLine("  --tau SECONDS             CPU turbo time limit (0..449 s)");
            Console.WriteLine("  --gpu-power-limit W       GPU runtime power limit");
            Console.WriteLine("  --clear-gpu-power-limit   Clear any active GPU runtime power limit");
            Console.WriteLine("  --minimized, --tray       Start the desktop app minimized to tray");
            Console.WriteLine("  --version                 Show PreySense version");
            Console.WriteLine("  -h, -?, --help            Show this help message");
            Console.WriteLine("Run --tune from an elevated terminal with the PreySense desktop app closed.");
            return 0;
        }

        if (TuningCommand.IsVersionRequest(args))
        {
            var version = typeof(TuningCommandExecution).Assembly
                .GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion
                ?? (typeof(TuningCommandExecution).Assembly.GetName().Version is { } assemblyVersion
                    ? PreySense.Core.ReleaseVersion.Format(assemblyVersion) : null)
                ?? "unknown";
            Console.WriteLine($"PreySense {version}");
            return 0;
        }

        if (!TuningCommand.TryParse(args, out var command))
        {
            Console.Error.WriteLine(Usage);
            return 2;
        }

        using var mutex = new Mutex(true, mutexName, out bool ownsMutex);
        if (!ownsMutex)
        {
            Console.Error.WriteLine("Close the PreySense desktop app or wait for the other tuning command to finish.");
            return 3;
        }

        bool cpuApplied = false;
        try
        {
            GpuPowerCap? gpu = null;
            if (command.GpuPowerCapWatts is int requestedCap)
            {
                gpu = GpuPowerCap.Find();
                var limits = gpu.Read();
                if (requestedCap < limits.MinimumWatts || requestedCap > limits.MaximumWatts)
                    throw new ArgumentOutOfRangeException(nameof(command), $"The GPU limit must be between {limits.MinimumWatts} and {limits.MaximumWatts} W.");
            }

            if (command.Pl1Watts.HasValue || command.Pl2Watts.HasValue || command.TauSeconds.HasValue)
            {
                Console.WriteLine(ApplyCpuLimits(command));
                cpuApplied = true;
            }

            if (command.ClearGpuPowerLimit)
            {
                GpuPowerCap.Find().Release(explicitReset: true);
                Console.WriteLine("GPU power limit cleared.");
            }
            else if (gpu is not null && command.GpuPowerCapWatts is int watts)
            {
                var applied = gpu.Apply(watts);
                Console.WriteLine(applied.EnforcedMilliwatts is int enforced
                    ? FormattableString.Invariant($"GPU limit verified at {watts} W. Driver enforced limit is {enforced / 1000.0:0.###} W.")
                    : $"GPU limit verified at {watts} W.");
            }
            return 0;
        }
        catch (Exception ex)
        {
            string error = cpuApplied ? $"CPU limits were applied. GPU limit failed. {ex.Message}" : ex.Message;
            Console.Error.WriteLine(error);
            AppLogger.Error($"CLI tuning failed. {error}");
            return 1;
        }
        finally
        {
            CpuDriverRuntime.Dispose();
            mutex.ReleaseMutex();
        }
    }

    private static string ApplyCpuLimits(TuningCommand command)
    {
        var backend = CpuDriverRuntime.Backend ?? throw new InvalidOperationException(CpuDriverRuntime.Status);
        var controller = CpuDriverRuntime.PowerLimits ?? throw new InvalidOperationException(CpuDriverRuntime.Status);
        if (!backend.TryReadMchbar(out ulong mchbar))
            throw new InvalidOperationException("Could not find CPU power registers.");

        var current = controller.ReadMmioPowerLimits(mchbar);
        if (!current.Success)
            throw new InvalidOperationException("Could not read the current CPU limits.");
        int pl1 = command.Pl1Watts ?? current.Pl1Watts;
        int pl2 = command.Pl2Watts ?? current.Pl2Watts;
        if (pl1 is < CpuPowerLimitConfiguration.MinPowerLimitWatts or > CpuPowerLimitConfiguration.MaxPowerLimitWatts
            || pl2 is < CpuPowerLimitConfiguration.MinPowerLimitWatts or > CpuPowerLimitConfiguration.MaxPowerLimitWatts)
            throw new InvalidOperationException("CPU limits must be between 5 W and 250 W.");

        double tau;
        if (command.TauSeconds is int seconds)
            tau = seconds;
        else
        {
            if (!backend.ReadMsr(CpuPowerLimitController.MSR_RAPL_POWER_UNIT, out ulong units))
                throw new InvalidOperationException("Could not read the CPU power time unit.");
            tau = CpuPowerLimitController.DecodeTau(current.Pl1TauRaw, units);
        }

        var tuning = ConfigurationService.Instance.GetCurrent().Tuning;
        if (!tuning.HasFactoryStaticCpuLimits)
            throw new InvalidOperationException("Complete PreySense factory CPU calibration before changing CPU power limits.");
        var result = controller.ExecuteCombinedTransaction(mchbar, pl1, pl2, current.Pl2Enabled || command.Pl2Watts.HasValue,
            tau, tuning.FactoryStaticCpuPl1Watts, tuning.FactoryStaticCpuPl2Watts);
        if (!result.Success)
            throw new InvalidOperationException(result.Status);
        return result.Status;
    }
}
