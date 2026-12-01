using System.Windows;
using System.Windows.Data;
using System.Windows.Markup;

namespace PreySense.Frontend.Services;

/// <summary>
/// Markup extension: <c>Text="{loc:Translate Fans}"</c> binds to <see cref="LocalizationService"/> and
/// refreshes when the language changes.
/// </summary>
[MarkupExtensionReturnType(typeof(string))]
public sealed class TranslateExtension : MarkupExtension
{
    public TranslateExtension()
    {
    }

    public TranslateExtension(string key) => Key = key;

    [ConstructorArgument("key")]
    public string Key { get; set; } = string.Empty;

    public override object ProvideValue(IServiceProvider serviceProvider)
    {
        if (string.IsNullOrEmpty(Key))
            return string.Empty;

        var binding = new Binding($"[{Key}]")
        {
            Source = LocalizationService.Instance,
            Mode = BindingMode.OneWay,
        };

        if (serviceProvider.GetService(typeof(IProvideValueTarget)) is IProvideValueTarget
            {
                TargetObject: DependencyObject,
                TargetProperty: DependencyProperty
            })
        {
            return binding.ProvideValue(serviceProvider);
        }

        // Shared styles / templates: return the BindingBase so WPF can apply it later.
        return binding.ProvideValue(serviceProvider);
    }
}
