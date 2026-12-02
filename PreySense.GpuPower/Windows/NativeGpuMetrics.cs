using System.Runtime.InteropServices;
using System.Text;
using NvAPIWrapper;
using NvAPIWrapper.GPU;
using NvAPIWrapper.Native;
using NvAPIWrapper.Native.GPU;
using NvAPIWrapper.Native.GPU.Structures;
using PreySense.GpuPower.Core;
namespace PreySense.GpuPower.Windows;
// Uses the read-only NVAPI/NVML sources used by PreySense. No tuning facade is imported.
public static class NativeGpuMetrics {
 static readonly object Gate=new(); static bool initializedMl,initializedApi;
 static readonly Lazy<IntPtr> Shim=new(()=>NativeLibrary.Load(Path.Combine(Environment.SystemDirectory,"nvapi64.dll")));
 static readonly NvmlFieldValue[] PowerFieldScratch=new NvmlFieldValue[7];
 [StructLayout(LayoutKind.Sequential,CharSet=CharSet.Ansi)] struct PciInfo {
  [MarshalAs(UnmanagedType.ByValTStr,SizeConst=16)] public string LegacyBusId;
  public uint Domain,Bus,Device,DeviceId,Subsystem;
  [MarshalAs(UnmanagedType.ByValTStr,SizeConst=32)] public string BusId;
 }
 [StructLayout(LayoutKind.Sequential)] struct Memory {public ulong Total,Free,Used;}
 [StructLayout(LayoutKind.Explicit,Size=40)]
 struct NvmlFieldValue
 {
  [FieldOffset(0)] public uint FieldId;
  [FieldOffset(4)] public uint ScopeId;
  [FieldOffset(8)] public long Timestamp;
  [FieldOffset(16)] public long LatencyUsec;
  [FieldOffset(24)] public uint ValueType;
  [FieldOffset(28)] public int NvmlReturn;
  [FieldOffset(32)] public double DoubleValue;
  [FieldOffset(32)] public uint UIntValue;
  [FieldOffset(32)] public long SLongLongValue;
  [FieldOffset(32)] public ulong ULongLongValue;
  [FieldOffset(32)] public int SIntValue;
 }
 const uint NvmlFiDevPowerAverage=185,NvmlFiDevPowerInstant=186,NvmlFiDevPowerMinLimit=187,NvmlFiDevPowerMaxLimit=188,
  NvmlFiDevPowerDefaultLimit=189,NvmlFiDevPowerCurrentLimit=190,NvmlFiDevPowerRequestedLimit=192;
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlInit_v2();
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlShutdown();
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll",CharSet=CharSet.Ansi)] static extern int nvmlDeviceGetHandleByPciBusId_v2(string bus,out IntPtr device);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetPciInfo_v3(IntPtr device,out PciInfo pci);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll",CharSet=CharSet.Ansi)] static extern int nvmlDeviceGetName(IntPtr device,StringBuilder name,uint length);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll",CharSet=CharSet.Ansi)] static extern int nvmlSystemGetDriverVersion(StringBuilder text,uint length);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll",CharSet=CharSet.Ansi)] static extern int nvmlDeviceGetVbiosVersion(IntPtr device,StringBuilder text,uint length);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetPowerUsage(IntPtr device,out uint value);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetPowerManagementLimit(IntPtr device,out uint value);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetEnforcedPowerLimit(IntPtr device,out uint value);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetPowerManagementDefaultLimit(IntPtr device,out uint value);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetPowerManagementLimitConstraints(IntPtr device,out uint minimum,out uint maximum);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetTemperature(IntPtr device,uint sensor,out uint value);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetClockInfo(IntPtr device,uint domain,out uint value);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetMemoryInfo(IntPtr device,out Memory memory);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetCurrentClocksThrottleReasons(IntPtr device,out ulong value);
 [DefaultDllImportSearchPaths(DllImportSearchPath.System32)][DllImport("nvml.dll")] static extern int nvmlDeviceGetFieldValues(IntPtr device,int valuesCount,[In,Out] NvmlFieldValue[] values);
 static decimal? FieldMilliwattsToWatts(in NvmlFieldValue field)
 {
  if(field.NvmlReturn!=0)return null;
  return field.ValueType switch
  {
   0=>(decimal)field.DoubleValue/1000m,
   1=>field.UIntValue/1000m,
   2=>field.UIntValue/1000m,
   3=>field.ULongLongValue/1000m,
   4=>field.SLongLongValue/1000m,
   5=>field.SIntValue/1000m,
   _=>null
  };
 }
 delegate int UIntGet(IntPtr device,out uint value);
 static decimal? Metric(IntPtr gpu,UIntGet get,decimal scale=1){try{return get(gpu,out uint v)==0?v/scale:null;}catch{return null;}}
 static T? Read<T>(Func<T?> query) where T:struct {try{return query();}catch{return null;}}
 static string Text(Func<StringBuilder,int> get){try{var s=new StringBuilder(128);return get(s)==0?s.ToString():"N/A";}catch{return "N/A";}}
 public static IReadOnlyList<PowerSnapshot> ReadBatch(CancellationToken token) {
  lock(Gate){token.ThrowIfCancellationRequested();var physical=WindowsAdapters.Read();var rows=new List<PowerSnapshot>();bool ml=initializedMl;PhysicalGPU[] devices=[];
   try {
    if(physical.Any(p=>p.PowerState==1)){
     try{_=Shim.Value;if(!initializedApi){NVIDIA.Initialize();initializedApi=true;}devices=PhysicalGPU.GetPhysicalGPUs();}catch(Exception ex){System.Diagnostics.Debug.WriteLine($"NativeGpuMetrics NVAPI init/enum failed: {ex.Message}");}
     try{if(!initializedMl)initializedMl=nvmlInit_v2()==0;ml=initializedMl;}catch(Exception ex){System.Diagnostics.Debug.WriteLine($"NativeGpuMetrics NVML init failed: {ex.Message}");}
    }
    string driver=ml?Text(s=>nvmlSystemGetDriverVersion(s,128)):"N/A";
    foreach(var p in physical){token.ThrowIfCancellationRequested();if(p.PowerState!=1){rows.Add(new(DateTimeOffset.Now,p.Name,driver,"N/A",p.Identity.Bdf,p.Identity.Subsystem??"N/A",null,null,null,null,null,new(false,false,"GPU is asleep or Windows power state is unavailable; sensor queries skipped.",p.Identity,null),"Windows CM_POWER_DATA checked before initializing NVIDIA APIs."));continue;}
     IntPtr gpu=IntPtr.Zero;PciInfo pci=default;bool linked=false;try{linked=ml&&!string.IsNullOrEmpty(p.Identity.Bdf)&&nvmlDeviceGetHandleByPciBusId_v2(p.Identity.Bdf,out gpu)==0&&nvmlDeviceGetPciInfo_v3(gpu,out pci)==0&&IdentityBinding.NormalizeBdf(pci.BusId)==IdentityBinding.NormalizeBdf(p.Identity.Bdf);}catch{}
     var candidates=devices.Where(d=>{try{return GPUApi.GetBusId(d.Handle)==pci.Bus&&(GPUApiExtensions.GetPCIIdentifiersDevice(d)==p.Identity.Device);}catch{return false;}}).ToArray();
     // NVAPI does not expose a complete domain/function tuple here: require a unique bus/device candidate.
     PhysicalGPU? nv=linked&&candidates.Length==1?candidates[0]:null; if(nv is not null){try{_ = GPUApi.GetCurrentPerformanceState(nv.Handle);}catch{nv=null;}}
     uint sub=pci.Subsystem;if(nv is not null){try{GPUApi.GetPCIIdentifiers(nv.Handle,out _,out sub,out _,out _);}catch{}}
     var runtime=linked?new Adapter("",pci.BusId??"",((pci.DeviceId>>16)&65535).ToString("X4"),sub.ToString("X8")):null;
     var binding=runtime is null?new Binding(false,false,"NVIDIA device association unavailable.",p.Identity,null):IdentityBinding.Bind(runtime,physical.Select(x=>x.Identity).ToArray());
     decimal? draw=linked?Metric(gpu,nvmlDeviceGetPowerUsage,1000):null;
     decimal? requested=linked?Metric(gpu,nvmlDeviceGetPowerManagementLimit,1000):null;
     decimal? enforced=linked?Metric(gpu,nvmlDeviceGetEnforcedPowerLimit,1000):null;
     decimal? def=linked?Metric(gpu,nvmlDeviceGetPowerManagementDefaultLimit,1000):null;
     var limits = linked ? Read(() =>
     {
         int status = nvmlDeviceGetPowerManagementLimitConstraints(gpu, out uint minimumMw, out uint maximumMw);
         return status == 0 ? ((decimal Minimum, decimal Maximum)?)(minimumMw / 1000m, maximumMw / 1000m) : null;
     }) : null;
     decimal? max = limits?.Maximum;
     decimal? minimum = limits?.Minimum;
     decimal? temp = null;
     decimal? clock = null;
     decimal? voltage=null;decimal? usage=null;uint? voltageRaw=null;int? voltageStatus=null;
     if(nv is not null){
      // Match PreySense: one GET per sample. A successful zero is unavailable, not 0 V.
      try{var sample=GPUApi.GetCurrentVoltage(nv.Handle);voltageRaw=sample.ValueInMicroVolt;voltageStatus=0;voltage=TelemetryValues.VoltsFromMicrovolts(voltageRaw,voltageStatus);}catch{}
      clock=Read(()=>{var c=GPUApi.GetAllClockFrequencies(nv.Handle,new ClockFrequenciesV2(ClockType.CurrentClock)).GraphicsClock;return c.IsPresent?(decimal?)Math.Round(c.Frequency/1000m):null;});
      usage=Read(()=>(decimal?)GPUApi.GetUsages(nv.Handle).GPU?.Percentage);
      temp=Read(()=>(decimal?)GPUApi.GetThermalSettings(nv.Handle).Sensors?.FirstOrDefault(s=>s.Target==ThermalSettingsTarget.GPU)?.CurrentTemperature);
     }
     if (linked)
     {
         temp ??= Read(() => nvmlDeviceGetTemperature(gpu, 0, out uint celsius) == 0 ? (decimal?)celsius : null);
         clock ??= Read(() => nvmlDeviceGetClockInfo(gpu, 0, out uint megahertz) == 0 ? (decimal?)megahertz : null);
     }
     ulong? reasons=linked?Read(()=>nvmlDeviceGetCurrentClocksThrottleReasons(gpu,out ulong v)==0?(ulong?)v:null):null;
     var extras=new Dictionary<string,decimal?>{{"GpuUsagePercent",usage},{"VoltageRawMicrovolts",voltageRaw},{"VoltageApiStatus",voltageStatus}};
     extras["PowerMinimumWatts"]=minimum;
     extras["MemoryClockMHz"]=linked?Read(()=>nvmlDeviceGetClockInfo(gpu,2,out uint v)==0?(decimal?)v:null):null;
     try{if(linked&&nvmlDeviceGetMemoryInfo(gpu,out var memory)==0){extras["VramUsedMiB"]=memory.Used/1048576m;extras["VramTotalMiB"]=memory.Total/1048576m;}}catch{}
     if(linked){
      try{
       var fi=PowerFieldScratch;
       Array.Clear(fi);
       fi[0].FieldId=NvmlFiDevPowerAverage;
       fi[1].FieldId=NvmlFiDevPowerInstant;
       fi[2].FieldId=NvmlFiDevPowerMinLimit;
       fi[3].FieldId=NvmlFiDevPowerMaxLimit;
       fi[4].FieldId=NvmlFiDevPowerDefaultLimit;
       fi[5].FieldId=NvmlFiDevPowerCurrentLimit;
       fi[6].FieldId=NvmlFiDevPowerRequestedLimit;
       int fiRc=nvmlDeviceGetFieldValues(gpu,fi.Length,fi);
       (string Key,int Index)[] map=[
        ("NvmlFiPowerAverage",0),("NvmlFiPowerInstant",1),("NvmlFiPowerMinLimit",2),
        ("NvmlFiPowerMaxLimit",3),("NvmlFiPowerDefaultLimit",4),("NvmlFiPowerCurrentLimit",5),
        ("NvmlFiPowerRequestedLimit",6)
       ];
       foreach(var(key,idx)in map){
        int entryRc=fiRc!=0?fiRc:fi[idx].NvmlReturn;
        extras[key+"Status"]=entryRc;
        extras[key+"Watts"]=fiRc==0?FieldMilliwattsToWatts(fi[idx]):null;
       }
      }catch(Exception ex){System.Diagnostics.Debug.WriteLine($"NativeGpuMetrics field query failed: {ex.Message}");}
     }
     rows.Add(new(DateTimeOffset.Now,linked?Text(s=>nvmlDeviceGetName(gpu,s,128)):p.Name,driver,linked?Text(s=>nvmlDeviceGetVbiosVersion(gpu,s,128)):"N/A",p.Identity.Bdf,runtime?.Subsystem??"N/A",max,def,enforced,requested,draw,binding,"PreySense-style read-only NVAPI/NVML batch; no external telemetry process. PCF, Base and requested runtime originals remain unavailable.",temp,clock,voltage,Reasons(reasons),null,extras));
    }return rows;
   }finally{if(initializedMl){try{nvmlShutdown();}catch{}initializedMl=false;}}
  }
 }
 public static void Release(){lock(Gate){initializedApi=false;if(initializedMl){try{nvmlShutdown();}catch{}initializedMl=false;}}}
 public static string? Reasons(ulong? raw){if(raw is null)return null;if(raw==0)return "None active";string[] names=["GPU idle","Application clocks","Power cap","Hardware slowdown","Sync boost","Thermal cap","Hardware thermal","Power brake","Display clocks","Board limit","Reliability"];var parts=new List<string>();ulong known=0;for(int i=0;i<names.Length;i++){ulong bit=1UL<<i;known|=bit;if((raw&bit)!=0)parts.Add(names[i]);}if((raw.Value&~known)!=0)parts.Add($"Other 0x{raw.Value&~known:X}");return string.Join(", ",parts);}
}
internal static class GPUApiExtensions {
 public static string GetPCIIdentifiersDevice(PhysicalGPU d){GPUApi.GetPCIIdentifiers(d.Handle,out uint device,out _,out _,out _);return ((device&65535)==0x10DE?device>>16:device&65535).ToString("X4");}
}






