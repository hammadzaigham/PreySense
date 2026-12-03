namespace PreySense.Frontend.Services;

internal static class ExperimentalBuild
{
    internal static bool IsEnabled =>
#if PREYSENSE_EXPERIMENTAL
        true;
#else
        false;
#endif
}
