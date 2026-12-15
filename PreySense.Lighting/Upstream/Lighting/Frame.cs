// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting;

/// <summary>One colour per lighting cell of the keyboard.</summary>
public sealed class Frame
{
    public const int CellCount = 128;

    readonly Rgb[] cells = new Rgb[CellCount];

    public Rgb this[int cell]
    {
        get => cells[cell];
        set => cells[cell] = value;
    }

    public ReadOnlySpan<Rgb> Cells => cells;

    public Span<Rgb> MutableCells => cells;

    public void Fill(Rgb color) => Array.Fill(cells, color);

    public void CopyTo(Frame other) => cells.CopyTo(other.cells, 0);

    public void CopyTo(Span<Rgb> destination) => cells.AsSpan().CopyTo(destination);

    public bool SameAs(Frame other) => cells.AsSpan().SequenceEqual(other.cells);

    public bool SameAs(ReadOnlySpan<Rgb> other) => cells.AsSpan().SequenceEqual(other);
}
