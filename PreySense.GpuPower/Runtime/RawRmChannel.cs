namespace PreySense.GpuPower.Runtime;

public interface IRawRmDispatcher
{
    // Mutates packet with the native reply. These are the seven recovered native arguments.
    int Dispatch(uint api, byte[] packet, uint bytes, uint arg4, uint arg5, uint arg6, uint arg7);
}

public sealed class RawRmChannel
{
    private readonly IRawRmDispatcher dispatcher;
    private readonly uint gpuHandle;

    public RawRmChannel(IRawRmDispatcher dispatcher, uint gpuHandle)
    {
        this.dispatcher = dispatcher;
        this.gpuHandle = gpuHandle;
    }

    public uint Read(byte selector) => Invoke(RawRmPacket.PrepareGet(gpuHandle, selector));

    private uint Invoke(byte[] packet)
    {
        int status = dispatcher.Dispatch(RawRmPacket.Api, packet, (uint)packet.Length, 0, 1, 0, 0);
        return RawRmPacket.ValidateReply(status, packet);
    }
}
