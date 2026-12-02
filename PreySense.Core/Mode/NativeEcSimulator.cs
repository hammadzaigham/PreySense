using System;

namespace PreySense.Mode;

/// <summary>
/// Offline 1 Hz simulator of the verified ZBJ-KQ EC 1.08 FanTempCtrl (B1:91D5..9381) state machine.
/// Reproduces 5-sample moving-average filtering, rise-before-fall precedence, coupled CPU/GPU thresholds,
/// and shared rising/falling transition counters (0xFF = immediate).
/// </summary>
public sealed class NativeEcSimulator
{
    private readonly byte[] _table132;
    private readonly int[] _cpuSamples = new int[5];
    private readonly int[] _gpuSamples = new int[5];
    private int _sampleCount;
    private int _sampleIndex;
    private int _stage;
    private int _riseCounter;
    private int _fallCounter;

    public NativeEcSimulator(byte[] table132)
    {
        if (table132 is null || table132.Length != NativeEcFanTableController.TableSizeBytes)
            throw new ArgumentException("Expected 132-byte EC fan table.", nameof(table132));
        _table132 = (byte[])table132.Clone();
    }

    public int Stage => _stage;

    public void Reset(int initialStage = 0)
    {
        _stage = Math.Clamp(initialStage, 0, 11);
        _riseCounter = 0;
        _fallCounter = 0;
        _sampleCount = 0;
        _sampleIndex = 0;
        Array.Clear(_cpuSamples);
        Array.Clear(_gpuSamples);
    }

    /// <summary>Advances the EC state machine by one 1 Hz tick.</summary>
    public (int Stage, int CpuTargetRpm, int GpuTargetRpm) Step(int cpuTempC, int gpuTempC)
    {
        int off = _stage * 11;
        byte counter = _table132[off + 1];
        byte cpuRise = _table132[off + 2];
        byte cpuFall = _table132[off + 3];
        byte gpuRise = _table132[off + 4];
        byte gpuFall = _table132[off + 5];
        bool filter = _table132[off + 10] == 1;

        int evalCpu = cpuTempC;
        int evalGpu = gpuTempC;
        if (filter)
        {
            _cpuSamples[_sampleIndex] = cpuTempC;
            _gpuSamples[_sampleIndex] = gpuTempC;
            _sampleIndex = (_sampleIndex + 1) % 5;
            if (_sampleCount < 5) _sampleCount++;

            int sumCpu = 0, sumGpu = 0;
            for (int i = 0; i < _sampleCount; i++)
            {
                sumCpu += _cpuSamples[i];
                sumGpu += _gpuSamples[i];
            }
            evalCpu = sumCpu / _sampleCount;
            evalGpu = sumGpu / _sampleCount;
        }
        else
        {
            _sampleCount = 0;
            _sampleIndex = 0;
            Array.Clear(_cpuSamples);
            Array.Clear(_gpuSamples);
        }

        // B1:91D5..9381 evaluates rising BEFORE falling.
        bool wantRise = _stage < 11 && (evalCpu >= cpuRise || evalGpu >= gpuRise);
        if (wantRise)
        {
            _fallCounter = 0;
            _riseCounter++;
            if (counter == 0xFF || _riseCounter >= counter)
            {
                _stage = Math.Min(11, _stage + 1);
                _riseCounter = 0;
            }
        }
        else
        {
            _riseCounter = 0;
            bool wantFall = _stage > 0 && evalCpu <= cpuFall && evalGpu <= gpuFall;
            if (wantFall)
            {
                _fallCounter++;
                if (counter == 0xFF || _fallCounter >= counter)
                {
                    _stage = Math.Max(0, _stage - 1);
                    _fallCounter = 0;
                }
            }
            else
            {
                _fallCounter = 0;
            }
        }

        int finalOff = _stage * 11;
        int cpuRpm = (_table132[finalOff + 6] << 8) | _table132[finalOff + 7];
        int gpuRpm = (_table132[finalOff + 8] << 8) | _table132[finalOff + 9];
        return (_stage, cpuRpm, gpuRpm);
    }
}
