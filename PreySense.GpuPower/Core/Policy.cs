namespace PreySense.GpuPower.Core;
public sealed record Adapter(string InstanceHash,string Bdf,string Device,string? Subsystem,string? UuidHash=null,string? PnpInstanceId=null,string? DriverBinding=null);
public sealed record Binding(bool Readable,bool Writable,string Reason,Adapter? Physical,Adapter? Runtime);
public static class IdentityBinding {
 public static string NormalizeBdf(string value) { var s=value.Trim().ToUpperInvariant(); return s.Length==12?"0000"+s:s; }
 public static Binding Bind(Adapter runtime,IReadOnlyList<Adapter> physical) {
  if(string.IsNullOrWhiteSpace(runtime.Bdf))return new(false,false,"PCI address unavailable; cannot uniquely bind.",null,runtime);
  var matches=physical.Where(p=>NormalizeBdf(p.Bdf)==NormalizeBdf(runtime.Bdf)&&p.Device.Equals(runtime.Device,StringComparison.OrdinalIgnoreCase)).ToArray();
  if(matches.Length!=1)return new(false,false,$"Physical binding has {matches.Length} candidates.",null,runtime);
  var p=matches[0];
  bool isCrossFlashedMismatch=p.Subsystem is not null&&runtime.Subsystem is not null&&!p.Subsystem.Equals(runtime.Subsystem,StringComparison.OrdinalIgnoreCase);
  string reason=isCrossFlashedMismatch
      ? "Unique physical adapter identified (cross-flashed VBIOS: Windows and NVIDIA subsystem IDs differ). Runtime identity bound."
      : "Unique physical adapter association. Runtime identity bound.";
  return new(true,true,reason,p,runtime);
 }
}
public sealed record PowerSnapshot(DateTimeOffset Timestamp,string Name,string Driver,string Vbios,string Bdf,string RuntimeSubsystem,decimal? ActiveMax,decimal? Default,decimal? Enforced,decimal? Requested,decimal? Draw,Binding Binding,string Diagnostics,decimal? Temperature=null,decimal? Clock=null,decimal? Voltage=null,string? CapReason=null,decimal? Base=null,IReadOnlyDictionary<string,decimal?>? AdditionalMetrics=null);
public static class TelemetryValues {
 public static decimal? VoltsFromMicrovolts(uint? value,int? status)=>status==0&&value is >0?value.Value/1000000m:null;
}
