using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;

namespace WhatsAppSender.App;

public static partial class MessagePreview
{
    public static readonly DependencyProperty TextProperty = DependencyProperty.RegisterAttached(
        "Text", typeof(string), typeof(MessagePreview), new PropertyMetadata("", Update));

    public static void SetText(DependencyObject target, string value) => target.SetValue(TextProperty, value);
    public static string GetText(DependencyObject target) => (string)target.GetValue(TextProperty);

    private static void Update(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        if (sender is not TextBlock block) return;
        var text = (string?)args.NewValue ?? "";
        block.Inlines.Clear();
        var position = 0;
        foreach (Match token in Tokens().Matches(text))
        {
            if (token.Index > position) block.Inlines.Add(new Run(text[position..token.Index]));
            var content = token.Groups[2];
            Inline inline = content.Success ? token.Groups[1].Value switch
            {
                "*" => new Bold(new Run(content.Value)),
                "_" => new Italic(new Run(content.Value)),
                "~" => new Run(content.Value) { TextDecorations = TextDecorations.Strikethrough },
                _ => new Run(content.Value) { FontFamily = new FontFamily("Consolas") }
            } : new Run(token.Value) { TextDecorations = TextDecorations.Underline };
            block.Inlines.Add(inline);
            position = token.Index + token.Length;
        }
        if (position < text.Length) block.Inlines.Add(new Run(text[position..]));
    }

    [GeneratedRegex(@"(```|`|\*|_|~)([^\r\n]+?)\1|https?://[^\s<>]+", RegexOptions.IgnoreCase)]
    private static partial Regex Tokens();
}
