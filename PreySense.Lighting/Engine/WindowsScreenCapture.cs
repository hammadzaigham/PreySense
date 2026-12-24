// Copyright (C) 2026 PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Runtime.InteropServices;
using Vortice.D3DCompiler;
using Vortice.Direct3D;
using Vortice.Direct3D11;
using Vortice.DXGI;

namespace PreySense.Lighting.Engine;

internal interface IScreenCapture : IDisposable
{
    // False means no new image. The previous colors remain valid.
    bool TrySample(int[] pixels);
}

/// <summary>One desktop duplication session on the adapter driving the Windows primary display.</summary>
internal sealed class WindowsScreenCapture : IScreenCapture
{
    ID3D11Device _device = null!;
    ID3D11DeviceContext _context = null!;
    IDXGIOutputDuplication _desktop = null!;
    ID3D11Texture2D _grid = null!, _readback = null!;
    ID3D11UnorderedAccessView _target = null!;
    ID3D11ComputeShader? _shader;
    ID3D11Texture2D? _copy;
    ModeRotation _rotation;

    public WindowsScreenCapture()
    {
        try
        {
            using var factory = DXGI.CreateDXGIFactory1<IDXGIFactory1>();
            for (uint i = 0; factory.EnumAdapters1(i, out var adapter).Success; i++)
            using (adapter)
            {
                for (uint j = 0; adapter.EnumOutputs(j, out var output).Success; j++)
                using (output)
                {
                    var display = output.Description;
                    if (!display.AttachedToDesktop || display.DesktopCoordinates.Left != 0 || display.DesktopCoordinates.Top != 0)
                        continue;

                    _rotation = display.Rotation;
                    using var primary = output.QueryInterface<IDXGIOutput1>();
                    D3D11.D3D11CreateDevice(adapter, DriverType.Unknown, DeviceCreationFlags.BgraSupport,
                        [FeatureLevel.Level_11_0], out _device, out _context).CheckError();
                    _desktop = primary.DuplicateOutput(_device);
                    _grid = _device.CreateTexture2D(new Texture2DDescription(Format.R32_UInt, ScreenGrid.Width, ScreenGrid.Height,
                        mipLevels: 1, bindFlags: BindFlags.UnorderedAccess));
                    _target = _device.CreateUnorderedAccessView(_grid);
                    _readback = _device.CreateTexture2D(new Texture2DDescription(Format.R32_UInt, ScreenGrid.Width, ScreenGrid.Height,
                        mipLevels: 1, bindFlags: BindFlags.None, usage: ResourceUsage.Staging, cpuAccessFlags: CpuAccessFlags.Read));
                    return;
                }
            }
            throw new InvalidOperationException("No primary display available.");
        }
        catch
        {
            Dispose();
            throw;
        }
    }

    public bool TrySample(int[] pixels)
    {
        var result = _desktop.AcquireNextFrame(0, out var info, out var resource);
        if (result == Vortice.DXGI.ResultCode.WaitTimeout) return false;
        result.CheckError();
        try
        {
            using (resource)
            {
                if (info.LastPresentTime == 0 && _shader != null) return false; // Pointer only.
                using var texture = resource.QueryInterface<ID3D11Texture2D>();
                var desc = texture.Description;
                _shader ??= CompileSampler(desc.Format == Format.R16G16B16A16_Float);
                // Some drivers don't expose the desktop texture for shader reads.
                if ((desc.BindFlags & BindFlags.ShaderResource) == 0)
                {
                    _copy ??= _device.CreateTexture2D(new Texture2DDescription(desc.Format, desc.Width, desc.Height, mipLevels: 1));
                    _context.CopyResource(_copy, texture);
                }
                using var source = _device.CreateShaderResourceView(_copy ?? texture);
                _context.CSSetShader(_shader);
                _context.CSSetShaderResource(0, source);
                _context.CSSetUnorderedAccessView(0, _target);
                _context.Dispatch(ScreenGrid.Width / 8, ScreenGrid.Height / 8, 1);
                _context.CSUnsetShaderResource(0);
                _context.CopyResource(_readback, _grid);
            }
            // Finish reading the frame before handing its surface back to the compositor.
            ReadGrid(pixels);
            return true;
        }
        finally { _desktop.ReleaseFrame().CheckError(); }
    }

    void ReadGrid(int[] pixels)
    {
        var mapped = _context.Map(_readback, 0, MapMode.Read);
        try
        {
            for (int y = 0; y < ScreenGrid.Height; y++)
                Marshal.Copy(mapped.DataPointer + y * (int)mapped.RowPitch, pixels, y * ScreenGrid.Width, ScreenGrid.Width);
        }
        finally { _context.Unmap(_readback, 0); }
    }

    ID3D11ComputeShader CompileSampler(bool linear)
    {
        string uv = _rotation switch
        {
            ModeRotation.Rotate90 => "float2(uv.y, 1 - uv.x)",
            ModeRotation.Rotate180 => "1 - uv",
            ModeRotation.Rotate270 => "float2(1 - uv.y, uv.x)",
            _ => "uv"
        };
        // Stratified samples cover each tile. Convert linear scRGB desktops to display
        // colors, compressing HDR highlights together to preserve their hue.
        string source = $$"""
            Texture2D<float4> desktop : register(t0);
            RWTexture2D<uint> grid : register(u0);
            [numthreads(8,8,1)]
            void main(uint3 id : SV_DispatchThreadID) {
                uint w,h;
                desktop.GetDimensions(w,h);
                float3 rgb = 0;
                for (uint y = 0; y < 8; y++)
                for (uint x = 0; x < 8; x++) {
                    float2 uv = (id.xy + (float2(x,y) + 0.5) / 8) / float2({{ScreenGrid.Width}}, {{ScreenGrid.Height}});
                    rgb += desktop.Load(int3(({{uv}}) * float2(w,h),0)).rgb;
                }
                rgb = max(rgb / 64, 0);
                if ({{(linear ? "true" : "false")}}) {
                    rgb /= max(1, max(rgb.r, max(rgb.g, rgb.b)));
                    rgb = lerp(12.92 * rgb, 1.055 * pow(rgb, 1.0/2.4) - 0.055, step(0.0031308, rgb));
                }
                uint3 c = round(saturate(rgb) * 255);
                grid[id.xy] = (c.r << 16) | (c.g << 8) | c.b;
            }
            """;
        return _device.CreateComputeShader(Compiler.Compile(source, "main", "ScreenMirror", "cs_5_0").Span);
    }

    public void Dispose()
    {
        _copy?.Dispose();
        _shader?.Dispose();
        _target?.Dispose();
        _readback?.Dispose();
        _grid?.Dispose();
        _desktop?.Dispose();
        _context?.Dispose();
        _device?.Dispose();
    }
}
