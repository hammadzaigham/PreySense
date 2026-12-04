using PreySense.Core.Diagnostics;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class ExperimentalDiagnosticRoutingTests
{
    [TestMethod]
    [DataRow("--diagnose-gpu-power")]
    [DataRow("--diagnose-wmi-fans")]
    [DataRow("--validate-compass-ec")]
    [DataRow("--recover-compass-ec")]
    [DataRow("--validate-macan-ec")]
    [DataRow(ZpcFanValidation.ValidateFlag)]
    [DataRow(ZpcFanValidation.RecoverFlag)]
    [DataRow(ZpcFanValidation.DiagnoseActpFlag)]
    public void ExperimentalDiagnosticsBypassNormalStartup(string command)
    {
        Assert.IsTrue(ExperimentalBuild.IsDiagnosticCommand(command));
        Assert.IsTrue(ExperimentalBuild.IsDiagnosticCommand(command.ToUpperInvariant()));
    }

    [TestMethod]
    [DataRow(null)]
    [DataRow("--tune")]
    [DataRow("--version")]
    public void NormalAndTuningCommandsKeepTheirOwnStartupRoute(string? command) =>
        Assert.IsFalse(ExperimentalBuild.IsDiagnosticCommand(command));
}
