using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using PreySense.GpuPower.Core;
namespace PreySense.GpuPower.Windows;
internal sealed record WindowsAdapter(Adapter Identity,string Name,int? PowerState);
internal static class WindowsAdapters {
 [StructLayout(LayoutKind.Sequential)] struct DeviceInfo {public int Size;public Guid Class;public uint Instance;public IntPtr Reserved;}
 [DllImport("setupapi.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern IntPtr SetupDiGetClassDevs(ref Guid cls,string? enumerator,IntPtr owner,uint flags);
 [DllImport("setupapi.dll",SetLastError=true)] static extern bool SetupDiEnumDeviceInfo(IntPtr set,uint index,ref DeviceInfo info);
 [DllImport("setupapi.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool SetupDiGetDeviceInstanceId(IntPtr set,ref DeviceInfo info,StringBuilder id,int size,out int needed);
 [DllImport("setupapi.dll",EntryPoint="SetupDiGetDeviceRegistryPropertyW",SetLastError=true)] static extern bool Property(IntPtr set,ref DeviceInfo info,uint property,out uint type,byte[] buffer,int size,out int needed);
 [DllImport("setupapi.dll")] static extern bool SetupDiDestroyDeviceInfoList(IntPtr set);
 public static IReadOnlyList<WindowsAdapter> Read() {
  Guid cls=new("4d36e968-e325-11ce-bfc1-08002be10318");var set=SetupDiGetClassDevs(ref cls,null,IntPtr.Zero,2);if(set==IntPtr.Zero||set==new IntPtr(-1))throw new IOException("Windows display enumeration unavailable.");
  try{var rows=new List<WindowsAdapter>();for(uint i=0;;i++) {var info=new DeviceInfo{Size=Marshal.SizeOf<DeviceInfo>()};if(!SetupDiEnumDeviceInfo(set,i,ref info))break;var id=new StringBuilder(2048);if(!SetupDiGetDeviceInstanceId(set,ref info,id,id.Capacity,out _))continue;string instance=id.ToString();if(!instance.Contains("VEN_10DE",StringComparison.OrdinalIgnoreCase))continue;
   byte[]? Get(uint key){var b=new byte[4096];return Property(set,ref info,key,out _,b,b.Length,out int n)&&n<=b.Length?b[..n]:null;}
   uint? Number(uint key){var b=Get(key);return b?.Length>=4?BitConverter.ToUInt32(b):null;}
   var bus=Number(21);var address=Number(28);string bdf=bus.HasValue&&address.HasValue?$"00000000:{bus:X2}:{address>>16:X2}.{address&65535:X1}":"";
   var pwr=Get(0x1E);int? state=pwr?.Length>=8&&BitConverter.ToUInt32(pwr)<=pwr.Length?BitConverter.ToInt32(pwr,4):null;
   byte[]? drv=Get(9);string? driverBinding=drv is not null&&drv.Length>2?Encoding.Unicode.GetString(drv).TrimEnd('\0').Trim():null;
   byte[]? name=Get(12)??Get(0);string title=name is null?"NVIDIA GPU":Encoding.Unicode.GetString(name).TrimEnd('\0');
   rows.Add(new(new(Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(instance))),bdf,Token(instance,"DEV_",4),Token(instance,"SUBSYS_",8),null,instance,driverBinding),title,state));
  }return rows;}finally{SetupDiDestroyDeviceInfoList(set);}
 }
 static string Token(string text,string key,int count){int i=text.IndexOf(key,StringComparison.OrdinalIgnoreCase);if(i<0)return "";int start=i+key.Length;return start+count<=text.Length?text.Substring(start,count):"";}
}
