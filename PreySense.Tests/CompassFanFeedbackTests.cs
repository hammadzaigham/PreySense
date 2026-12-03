using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class CompassFanFeedbackTests
{
    [TestMethod]
    public void FeedbackStepsWithinAQualifiedRangeAndStopsWhenItCannotMeetTheTarget()
    {
        var range = new CompassFanFeedback.VerifiedRange(25, 75, 2000, 5000);
        Assert.AreEqual(51, CompassFanFeedback.NextPercent(range, 50, 3500, 3100));
        Assert.AreEqual(49, CompassFanFeedback.NextPercent(range, 50, 3500, 3900));
        Assert.AreEqual(50, CompassFanFeedback.NextPercent(range, 50, 3500, 3450));
        Assert.IsNull(CompassFanFeedback.NextPercent(range, 75, 4500, 4000));
        Assert.IsNull(CompassFanFeedback.NextPercent(range, 50, 0, 3200));
        Assert.IsNull(CompassFanFeedback.NextPercent(range, 50, 3500, null));
    }
}
