using System;
using System.Diagnostics;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;

namespace PreySense.Frontend.Services;

/// <summary>Renders untrusted release-note Markdown into native WPF FlowDocument blocks without HTML or script execution.</summary>
internal static partial class MarkdownNotesRenderer
{
    [GeneratedRegex(@"(\*\*[^*]+\*\*|`[^`]+`|\[[^\]]+\]\(https://[^\s)]+\))")]
    private static partial Regex InlineTokenRegex();

    public static FlowDocument Render(string? markdown)
    {
        var doc = new FlowDocument
        {
            PagePadding = new Thickness(0),
            FontFamily = new FontFamily("Segoe UI"),
            FontSize = 12.5
        };
        doc.SetResourceReference(FlowDocument.ForegroundProperty, "TextPrimaryBrush");

        if (string.IsNullOrWhiteSpace(markdown))
        {
            doc.Blocks.Add(CreateParagraph("No release notes were provided for this release.", secondary: true));
            return doc;
        }

        string[] lines = markdown.Replace("\r\n", "\n", StringComparison.Ordinal).Split('\n');
        List? currentList = null;

        foreach (string rawLine in lines)
        {
            string line = rawLine.Trim();
            if (string.IsNullOrEmpty(line))
            {
                currentList = null;
                continue;
            }

            if (line.StartsWith("### ", StringComparison.Ordinal))
            {
                currentList = null;
                doc.Blocks.Add(CreateHeading(line[4..], 13, new Thickness(0, 8, 0, 2)));
                continue;
            }
            if (line.StartsWith("## ", StringComparison.Ordinal))
            {
                currentList = null;
                doc.Blocks.Add(CreateHeading(line[3..], 13.5, new Thickness(0, 10, 0, 3)));
                continue;
            }
            if (line.StartsWith("# ", StringComparison.Ordinal))
            {
                currentList = null;
                doc.Blocks.Add(CreateHeading(line[2..], 14.5, new Thickness(0, 6, 0, 4)));
                continue;
            }

            if (line.StartsWith("- ", StringComparison.Ordinal) || line.StartsWith("* ", StringComparison.Ordinal))
            {
                currentList ??= new List { MarkerStyle = TextMarkerStyle.Disc, Margin = new Thickness(16, 2, 0, 4), Padding = new Thickness(0) };
                if (!doc.Blocks.Contains(currentList))
                    doc.Blocks.Add(currentList);
                var p = new Paragraph { Margin = new Thickness(0, 1, 0, 2) };
                AppendInlines(p.Inlines, line[2..].Trim());
                currentList.ListItems.Add(new ListItem(p));
                continue;
            }

            currentList = null;
            doc.Blocks.Add(CreateParagraph(line));
        }

        if (doc.Blocks.Count == 0)
            doc.Blocks.Add(CreateParagraph("No release notes were provided for this release.", secondary: true));

        return doc;
    }

    private static Paragraph CreateHeading(string text, double fontSize, Thickness margin)
    {
        var p = new Paragraph
        {
            FontSize = fontSize,
            FontWeight = FontWeights.SemiBold,
            Margin = margin
        };
        AppendInlines(p.Inlines, text.Trim());
        return p;
    }

    private static Paragraph CreateParagraph(string text, bool secondary = false)
    {
        var p = new Paragraph { Margin = new Thickness(0, 2, 0, 4) };
        if (secondary)
            p.SetResourceReference(TextElement.ForegroundProperty, "TextSecondaryBrush");
        AppendInlines(p.Inlines, text);
        return p;
    }

    private static void AppendInlines(InlineCollection inlines, string text)
    {
        int pos = 0;
        foreach (Match m in InlineTokenRegex().Matches(text))
        {
            if (m.Index > pos)
                inlines.Add(new Run(text[pos..m.Index]));

            string token = m.Value;
            if (token.StartsWith("**", StringComparison.Ordinal) && token.EndsWith("**", StringComparison.Ordinal) && token.Length > 4)
            {
                inlines.Add(new Run(token[2..^2]) { FontWeight = FontWeights.SemiBold });
            }
            else if (token.StartsWith('`') && token.EndsWith('`') && token.Length > 2)
            {
                var code = new Run(token[1..^1]) { FontFamily = new FontFamily("Consolas, Segoe UI") };
                code.SetResourceReference(TextElement.ForegroundProperty, "AccentBrush");
                inlines.Add(code);
            }
            else if (token.StartsWith('['))
            {
                int mid = token.IndexOf("](", StringComparison.Ordinal);
                if (mid > 1 && token.EndsWith(')'))
                {
                    string label = token[1..mid];
                    string url = token[(mid + 2)..^1];
                    if (Uri.TryCreate(url, UriKind.Absolute, out var uri) && uri.Scheme == Uri.UriSchemeHttps)
                    {
                        var link = new Hyperlink(new Run(label)) { NavigateUri = uri };
                        link.SetResourceReference(TextElement.ForegroundProperty, "AccentBrush");
                        link.RequestNavigate += (_, e) =>
                        {
                            try { Process.Start(new ProcessStartInfo { FileName = e.Uri.AbsoluteUri, UseShellExecute = true }); }
                            catch { }
                        };
                        inlines.Add(link);
                    }
                    else
                    {
                        inlines.Add(new Run(label));
                    }
                }
            }
            pos = m.Index + m.Length;
        }

        if (pos < text.Length)
            inlines.Add(new Run(text[pos..]));
    }
}
