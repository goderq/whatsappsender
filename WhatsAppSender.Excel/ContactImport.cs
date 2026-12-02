using System.Globalization;
using System.Text;
using ClosedXML.Excel;
using ExcelDataReader;
using Microsoft.VisualBasic.FileIO;
using WhatsAppSender.Core;

namespace WhatsAppSender.Excel;

public record Sheet(string Name, string[] Headers, string[][] Rows)
{
    public int DetectName() => Array.FindIndex(Headers, h => new[] { "Имя", "Name", "ФИО", "Ф.И.О.", "Клиент", "Клиенты" }
        .Contains(h, StringComparer.OrdinalIgnoreCase));

    public int DetectPhone(string region)
    {
        var named = Array.FindIndex(Headers, h => h.Contains("телефон", StringComparison.OrdinalIgnoreCase)
            || h.Contains("phone", StringComparison.OrdinalIgnoreCase) || h.Equals("номер", StringComparison.OrdinalIgnoreCase)
            || h.Equals("номера", StringComparison.OrdinalIgnoreCase) || h.Contains("мобильн", StringComparison.OrdinalIgnoreCase));
        if (named >= 0) return named;
        return Headers.Select((_, index) => (index, score: Rows.Take(100).Count(r => Content.NormalizePhone(Cell(r, index), region) != null)))
            .OrderByDescending(pair => pair.score).First().index;
    }

    public (List<Contact> Contacts, int Invalid, int Duplicates) Import(int phone, int name, int consent, string region, string group)
    {
        var contacts = new Dictionary<string, Contact>();
        var invalid = 0;
        var duplicates = 0;
        foreach (var row in Rows)
        {
            if (row.All(string.IsNullOrWhiteSpace)) continue;
            var number = Content.NormalizePhone(Cell(row, phone), region);
            if (number == null) { invalid++; continue; }
            var fields = Headers.Select((header, i) => (header, value: Cell(row, i)))
                .ToDictionary(pair => pair.header, pair => pair.value, StringComparer.OrdinalIgnoreCase);
            var contact = new Contact(number, Cell(row, name), fields, Content.HasConsent(Cell(row, consent)), group);
            if (!contacts.TryAdd(number, contact))
            {
                duplicates++;
                if (!contact.Consent) contacts[number] = contacts[number] with { Consent = false };
            }
        }
        return (contacts.Values.ToList(), invalid, duplicates);
    }

    private static string Cell(string[] row, int index) => index >= 0 && index < row.Length ? row[index] : "";
}

public static class ContactImport
{
    static ContactImport() => Encoding.RegisterProvider(CodePagesEncodingProvider.Instance);

    public static List<Sheet> File(string path) => Path.GetExtension(path).ToLowerInvariant() switch
    {
        ".xls" or ".xlsx" => Workbook(path),
        ".csv" or ".txt" => [Delimited(ReadText(path))],
        _ => throw new FormatException("Выберите XLS, XLSX, CSV или TXT.")
    };

    private static string ReadText(string path)
    {
        var bytes = System.IO.File.ReadAllBytes(path);
        if (bytes.AsSpan().StartsWith(Encoding.Unicode.GetPreamble()) || bytes.AsSpan().StartsWith(Encoding.BigEndianUnicode.GetPreamble()))
            return System.IO.File.ReadAllText(path);
        try { return new UTF8Encoding(false, true).GetString(bytes).TrimStart('\uFEFF'); }
        catch (DecoderFallbackException) { return Encoding.GetEncoding(1251).GetString(bytes); }
    }

    public static Sheet Delimited(string text)
    {
        var line = text.Split('\n', 2)[0];
        var delimiter = line.Contains('\t') ? "\t" : line.Contains(';') ? ";" : ",";
        using var parser = new TextFieldParser(new StringReader(text));
        parser.SetDelimiters(delimiter);
        var rows = new List<string[]>();
        while (!parser.EndOfData)
            if (parser.ReadFields() is { } fields) rows.Add(fields);
        return CreateSheet("Данные", rows);
    }

    private static List<Sheet> Workbook(string path)
    {
        var sheets = new List<Sheet>();
        using var stream = System.IO.File.Open(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
        using var reader = ExcelReaderFactory.CreateReader(stream);
        do
        {
            var rows = new List<string[]>();
            while (reader.Read())
            {
                var row = new string[reader.FieldCount];
                for (var i = 0; i < row.Length; i++)
                    row[i] = reader.GetValue(i) switch
                    {
                        double number => number.ToString("0.################", CultureInfo.InvariantCulture),
                        object value => Convert.ToString(value, CultureInfo.InvariantCulture) ?? "",
                        null => ""
                    };
                if (row.Any(value => value.Length != 0))
                {
                    var length = Array.FindLastIndex(row, value => value.Length != 0) + 1;
                    rows.Add(row[..length]);
                }
            }
            sheets.Add(CreateSheet(reader.Name, rows));
        } while (reader.NextResult());
        return sheets;
    }

    private static Sheet CreateSheet(string name, List<string[]> rows)
    {
        var first = rows.FirstOrDefault();
        var hasHeader = first != null && !first.Any(value => Content.NormalizePhone(value) != null);
        var width = Math.Max(1, rows.Count == 0 ? 0 : rows.Max(row => row.Length));
        var used = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var headers = new string[width];
        for (var i = 0; i < width; i++)
        {
            var label = hasHeader && first!.Length > i ? first[i].Trim() : "";
            if (label.Length == 0) label = $"Столбец {i + 1}";
            var candidate = label;
            for (var suffix = 2; !used.Add(candidate); suffix++) candidate = $"{label} ({suffix})";
            headers[i] = candidate;
        }
        if (hasHeader) rows.RemoveAt(0);
        return new(name, headers, rows.ToArray());
    }
}

public static class Report
{
    private static readonly string[] Headers = ["Номер", "Имя", "Сообщение", "Дата", "Время", "Статус", "Причина ошибки"];
    public static string Label(JobStatus status) => status switch
    {
        JobStatus.Pending => "В очереди", JobStatus.InProgress => "В процессе", JobStatus.Sent => "Отправлено",
        JobStatus.Failed => "Ошибка", JobStatus.Skipped => "Пропущено", _ => "Результат неизвестен"
    };

    public static void Export(string path, IReadOnlyList<Job> jobs)
    {
        IEnumerable<string[]> Rows()
        {
            yield return Headers;
            foreach (var job in jobs)
                yield return [job.Phone, job.Name, job.Message.Text, job.Updated?.ToLocalTime().ToString("yyyy-MM-dd") ?? "",
                    job.Updated?.ToLocalTime().ToString("HH:mm:ss") ?? "", Label(job.Status), job.Reason];
        }
        if (Path.GetExtension(path).Equals(".csv", StringComparison.OrdinalIgnoreCase))
        {
            using var writer = new StreamWriter(path, false, new UTF8Encoding(true));
            foreach (var row in Rows())
                writer.WriteLine(string.Join(";", row.Select(field =>
                {
                    var trimmed = field.TrimStart();
                    var safe = trimmed.Length != 0 && "=+-@".Contains(trimmed[0]) ? "'" + field : field;
                    return "\"" + safe.Replace("\"", "\"\"") + "\"";
                })));
            return;
        }
        using var workbook = new XLWorkbook();
        var sheet = workbook.AddWorksheet("История");
        sheet.Cell(1, 1).InsertData(Rows());
        sheet.Row(1).Style.Font.Bold = true;
        sheet.SheetView.FreezeRows(1);
        sheet.Columns(1, 7).Width = 24;
        sheet.Column(3).Width = 60;
        workbook.SaveAs(path);
    }
}
