// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class LedCurveTests
{
    [TestMethod]
    public void EndsStayPut()
    {
        Assert.AreEqual(0, LedCurve.Apply((byte)0));
        Assert.AreEqual(255, LedCurve.Apply((byte)255));
    }

    [TestMethod]
    public void NeverGoesDownAsTheInputGoesUp()
    {
        for (int i = 1; i < 256; i++)
            Assert.IsGreaterThanOrEqualTo(LedCurve.Apply((byte)(i - 1)), LedCurve.Apply((byte)i), $"at {i}");
    }

    [TestMethod]
    public void DarkBackgroundsGoFullyOff()
    {
        Assert.AreEqual(Rgb.Black, LedCurve.Apply(new Rgb(10, 0, 5)));
        Assert.AreEqual(Rgb.Black, LedCurve.Apply(new Rgb(255, 255, 255).Scale(0.08)));
    }

    [TestMethod]
    public void MidTonesAreDimmedAsOnAScreen()
    {
        Assert.IsInRange(50, 60, LedCurve.Apply((byte)128));
    }
}
