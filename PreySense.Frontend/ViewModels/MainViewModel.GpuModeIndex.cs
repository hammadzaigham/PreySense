namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    public static int GpuModeIndex(byte mode) => mode switch
    {
        0x06 => 0, 0x00 => 1, 0x04 => 3, 0x05 => 4, _ => 2
    };

    internal static int ModeByteToIndex(byte mode) => GpuModeIndex(mode);

    public static byte ModeIndexToByte(int modeIndex) => modeIndex switch
    {
        0 => 0x06,
        1 => 0x00,
        3 => 0x04,
        4 => 0x05,
        _ => 0x01
    };

}
