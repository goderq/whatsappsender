using System;
using System.Collections.Generic;
using System.Data;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using WhatsAppSender.Excel;

namespace WhatsAppSender.App;

public sealed record ImportOptions(Sheet Sheet, int Phone, int Name, int Consent, string Group);

public sealed class ImportWindow : Window
{
    private readonly ComboBox _sheets = new() { MinWidth = 160, DisplayMemberPath = "Name" };
    private readonly ComboBox _phone = new() { MinWidth = 140 };
    private readonly ComboBox _name = new() { MinWidth = 115 };
    private readonly ComboBox _consent = new() { MinWidth = 130 };
    private readonly TextBox _group = new() { MinWidth = 110 };
    private readonly DataGrid _preview = new() { IsReadOnly = true, EnableRowVirtualization = true, EnableColumnVirtualization = true, AutoGenerateColumns = false };
    private readonly string _region;
    public ImportOptions? Options { get; private set; }

    public ImportWindow(List<Sheet> sheets, string region)
    {
        _region = region;
        Title = "Импорт контактов";
        Width = 830;
        Height = 500;
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        var dock = new DockPanel { Margin = new Thickness(16) };
        Content = dock;
        var fields = new WrapPanel();
        DockPanel.SetDock(fields, Dock.Top);
        dock.Children.Add(fields);
        AddField(fields, "Лист", _sheets);
        AddField(fields, "Телефон", _phone);
        AddField(fields, "Имя", _name);
        AddField(fields, "Согласие", _consent);
        AddField(fields, "Группа", _group);
        var bottom = new DockPanel { Margin = new Thickness(0, 10, 0, 0) };
        DockPanel.SetDock(bottom, Dock.Bottom);
        dock.Children.Add(bottom);
        var import = new Button { Content = "Импортировать", IsDefault = true, Padding = new Thickness(14, 6, 14, 6) };
        DockPanel.SetDock(import, Dock.Right);
        bottom.Children.Add(import);
        bottom.Children.Add(new TextBlock { Text = "Без явного согласия контакт будет пропущен.", VerticalAlignment = VerticalAlignment.Center });
        dock.Children.Add(_preview);
        import.Click += (_, _) =>
        {
            if (_sheets.SelectedItem is not Sheet sheet || _phone.SelectedIndex < 0) return;
            Options = new(sheet, _phone.SelectedIndex, _name.SelectedIndex - 1, _consent.SelectedIndex - 1, _group.Text.Trim());
            DialogResult = true;
        };
        _sheets.SelectionChanged += (_, _) => ShowSheet();
        _sheets.ItemsSource = sheets;
        _sheets.SelectedIndex = 0;
    }

    private void ShowSheet()
    {
        if (_sheets.SelectedItem is not Sheet sheet) return;
        _phone.ItemsSource = sheet.Headers;
        _phone.SelectedIndex = sheet.DetectPhone(_region);
        _name.ItemsSource = _consent.ItemsSource = new[] { "Без столбца" }.Concat(sheet.Headers).ToArray();
        _name.SelectedIndex = Find(sheet, "Имя", "Name", "ФИО", "Ф.И.О.") + 1;
        _consent.SelectedIndex = Find(sheet, "Согласие", "Consent", "Opt-in", "OptIn") + 1;
        var table = new DataTable();
        _preview.Columns.Clear();
        for (var index = 0; index < sheet.Headers.Length; index++)
        {
            table.Columns.Add($"C{index}");
            _preview.Columns.Add(new DataGridTextColumn { Header = sheet.Headers[index], Binding = new System.Windows.Data.Binding($"C{index}") });
        }
        foreach (var row in sheet.Rows.Take(50)) table.Rows.Add(row);
        _preview.ItemsSource = table.DefaultView;
    }

    private static int Find(Sheet sheet, params string[] names) =>
        Array.FindIndex(sheet.Headers, header => names.Contains(header, StringComparer.OrdinalIgnoreCase));

    private static void AddField(Panel panel, string label, Control control)
    {
        var field = new StackPanel { Margin = new Thickness(0, 0, 10, 10) };
        field.Children.Add(new TextBlock { Text = label, Margin = new Thickness(0, 0, 0, 4) });
        field.Children.Add(control);
        panel.Children.Add(field);
    }
}
