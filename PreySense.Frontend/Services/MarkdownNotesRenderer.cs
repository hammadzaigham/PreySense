using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;

namespace PreySense.Frontend.Services;

/// <summary>Renders untrusted release-note Markdown into native WPF FlowDocument blocks without HTML or script execution.</summary>
internal static partial class MarkdownNotesRenderer
{
    [GeneratedRegex(@"(\*\*[^*]+\*\*|\*[^*\n]+\*|`[^`]+`|\[[^\]]+\]\(https://[^\s)]+\))")]
    private static partial Regex InlineTokenRegex();

    [GeneratedRegex(@"<(script|style)\b[^>]*>[\s\S]*?</\1>", RegexOptions.IgnoreCase)]
    private static partial Regex ScriptOrStyleBlockRegex();

    [GeneratedRegex(@"<!--[\s\S]*?-->")]
    private static partial Regex HtmlCommentRegex();

    [GeneratedRegex(@"!\[[^\]]*\]\([^\)]*\)")]
    private static partial Regex MarkdownImageRegex();

    [GeneratedRegex(@"<img\b[^>]*>", RegexOptions.IgnoreCase)]
    private static partial Regex HtmlImageRegex();

    [GeneratedRegex(@"<a\b[^>]*href\s*=\s*[""']([^""']+)[""'][^>]*>([\s\S]*?)</a>", RegexOptions.IgnoreCase)]
    private static partial Regex HtmlAnchorRegex();

    [GeneratedRegex(@"<br\s*/?>|</(?:p|div|h[1-6]|li|tr)>", RegexOptions.IgnoreCase)]
    private static partial Regex HtmlBlockBreakRegex();

    [GeneratedRegex(@"<[^>]+>")]
    private static partial Regex AnyHtmlTagRegex();

    [GeneratedRegex(@"^\d+\.\s+")]
    private static partial Regex NumberedListPrefixRegex();

    [GeneratedRegex(@"^[\s|:-]+$")]
    private static partial Regex TableSeparatorRowRegex();

    public static FlowDocument Render(string? markdown)
    {
        var doc = new FlowDocument
        {
            PagePadding = new Thickness(0, 0, 8, 0),
            TextAlignment = TextAlignment.Left
        };
        doc.SetResourceReference(FlowDocument.FontFamilyProperty, "AppFontFamily");
        doc.SetResourceReference(FlowDocument.FontSizeProperty, "FontSizeBody");
        doc.SetResourceReference(FlowDocument.ForegroundProperty, "TextPrimaryBrush");

        if (string.IsNullOrWhiteSpace(markdown))
        {
            doc.Blocks.Add(CreateParagraph("No release notes were provided for this release.", secondary: true));
            return doc;
        }

        string sanitized = SanitizeMarkup(markdown);
        string[] lines = sanitized.Split('\n');
        List? currentList = null;

        for (int i = 0; i < lines.Length; i++)
        {
            string line = lines[i].Trim();
            if (string.IsNullOrEmpty(line))
            {
                currentList = null;
                continue;
            }

            if (IsTableRow(line) && i + 1 < lines.Length && IsTableSeparator(lines[i + 1].Trim()))
            {
                currentList = null;
                var tableRows = new List<string[]> { SplitTableCells(line) };
                i += 2;
                while (i < lines.Length && IsTableRow(lines[i].Trim()))
                {
                    tableRows.Add(SplitTableCells(lines[i].Trim()));
                    i++;
                }
                i--;
                doc.Blocks.Add(CreateTable(tableRows));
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
                currentList = EnsureList(doc, currentList, TextMarkerStyle.Disc);
                var p = new Paragraph { Margin = new Thickness(0, 1, 0, 2) };
                AppendInlines(p.Inlines, line[2..].Trim());
                currentList.ListItems.Add(new ListItem(p));
                continue;
            }

            var numbered = NumberedListPrefixRegex().Match(line);
            if (numbered.Success)
            {
                currentList = EnsureList(doc, currentList, TextMarkerStyle.Decimal);
                var p = new Paragraph { Margin = new Thickness(0, 1, 0, 2) };
                AppendInlines(p.Inlines, line[numbered.Length..].Trim());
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

    private static string SanitizeMarkup(string markdown)
    {
        string text = markdown.Replace("\r\n", "\n", StringComparison.Ordinal);
        text = ScriptOrStyleBlockRegex().Replace(text, string.Empty);
        text = HtmlCommentRegex().Replace(text, string.Empty);
        text = MarkdownImageRegex().Replace(text, string.Empty);
        text = HtmlImageRegex().Replace(text, string.Empty);
        text = HtmlAnchorRegex().Replace(text, m =>
        {
            string url = m.Groups[1].Value.Trim();
            string inner = AnyHtmlTagRegex().Replace(m.Groups[2].Value, string.Empty).Trim();
            if (string.IsNullOrEmpty(inner))
                return string.Empty;
            return Uri.TryCreate(url, UriKind.Absolute, out var uri) && uri.Scheme == Uri.UriSchemeHttps
                ? $"[{inner}]({uri.AbsoluteUri})"
                : inner;
        });
        text = HtmlBlockBreakRegex().Replace(text, "\n");
        text = AnyHtmlTagRegex().Replace(text, string.Empty);
        return WebUtility.HtmlDecode(text);
    }

    private static List EnsureList(FlowDocument doc, List? currentList, TextMarkerStyle markerStyle)
    {
        if (currentList is not null && currentList.MarkerStyle == markerStyle)
            return currentList;
        var list = new List { MarkerStyle = markerStyle, Margin = new Thickness(16, 2, 0, 4), Padding = new Thickness(0) };
        doc.Blocks.Add(list);
        return list;
    }

    private static bool IsTableRow(string line) =>
        line.StartsWith('|') && line.EndsWith('|') && line.IndexOf('|', 1) > 0;

    private static bool IsTableSeparator(string line) =>
        IsTableRow(line) && TableSeparatorRowRegex().IsMatch(line);

    private static string[] SplitTableCells(string line)
    {
        string inner = line.Trim().Trim('|');
        string[] cells = inner.Split('|');
        for (int i = 0; i < cells.Length; i++)
            cells[i] = cells[i].Trim();
        return cells;
    }

    private static Table CreateTable(List<string[]> rows)
    {
        int colCount = 0;
        foreach (var row in rows)
            colCount = Math.Max(colCount, row.Length);

        var table = new Table { CellSpacing = 0, Margin = new Thickness(0, 4, 0, 8) };
        for (int c = 0; c < colCount; c++)
            table.Columns.Add(new TableColumn());

        var group = new TableRowGroup();
        table.RowGroups.Add(group);

        for (int r = 0; r < rows.Count; r++)
        {
            var tr = new TableRow();
            bool isHeader = r == 0;
            for (int c = 0; c < colCount; c++)
            {
                string cellText = c < rows[r].Length ? rows[r][c] : string.Empty;
                var p = new Paragraph
                {
                    Margin = new Thickness(0),
                    FontWeight = isHeader ? FontWeights.SemiBold : FontWeights.Normal
                };
                AppendInlines(p.Inlines, cellText);
                var cell = new TableCell(p)
                {
                    Padding = new Thickness(6, 4, 8, 4),
                    BorderThickness = new Thickness(0, 0, 0, isHeader ? 1 : 0.5)
                };
                cell.SetResourceReference(TableCell.BorderBrushProperty, "BorderSubtleBrush");
                tr.Cells.Add(cell);
            }
            group.Rows.Add(tr);
        }

        return table;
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
            else if (token.StartsWith('*') && token.EndsWith('*') && token.Length > 2)
            {
                inlines.Add(new Run(token[1..^1]) { FontStyle = FontStyles.Italic });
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
