using System.Text.RegularExpressions;
using PhoneNumbers;

namespace WhatsAppSender.Core;

public record Contact(string Phone, string Name, Dictionary<string,string> Fields, bool Consent, string Group = "", bool Excluded = false);
public record Message(string Text, string[] Files,
    [property: System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    bool RenameContact = false);
public record Job(long Id, long Campaign, string Phone, string Name, Message Message, JobStatus Status, DateTimeOffset? Updated, string Reason);
public record Campaign(long Id, string Name, DateTimeOffset Due, bool Enabled, int Duplicates);
public record Template(string Name, Message Message);
public record SendResult(JobStatus Status, string Reason = "", bool Halt = false);
public enum JobStatus { Pending, InProgress, Sent, Failed, Skipped, Unknown }
public enum Connection { Closed, Loading, Login, Ready, Offline, Restricted, Unsupported }
public interface IWebSender
{
    Task<Connection> StateAsync();
    Task<SendResult> SendAsync(Job job, CancellationToken stop);
}

public static partial class Content
{
    public static string? NormalizePhone(string input, string region = "KZ")
    {
        var value = input.Trim();
        if (!PhonePattern().IsMatch(value)) return null;
        if (value.StartsWith("00", StringComparison.Ordinal)) value = "+" + value[2..];
        var digits = string.Concat(value.Where(char.IsAsciiDigit));
        if (!value.StartsWith('+'))
        {
            if (region == "KZ" && digits.Length == 11 && digits[0] is '7' or '8') value = "+7" + digits[1..];
            else if (region == "KZ" && digits.Length == 10) value = "+7" + digits;
        }
        var util = PhoneNumberUtil.GetInstance();
        try
        {
            var phone = util.Parse(value, region);
            return util.IsValidNumber(phone) ? util.Format(phone, PhoneNumberFormat.E164) : null;
        }
        catch (NumberParseException) { return null; }
    }

    public static string Render(string text, Contact contact) => Variables().Replace(text, match =>
    {
        var field = match.Groups[1].Value;
        if (contact.Fields.TryGetValue(field, out var value)) return value;
        return field.ToUpperInvariant() switch
        {
            "ИМЯ" or "КЛИЕНТ" or "КЛИЕНТЫ" => contact.Name,
            "НОМЕР" => contact.Phone,
            _ => throw new FormatException($"Отсутствует поле «{field}».")
        };
    });

    public static bool HasConsent(string value) => value.Trim().ToLowerInvariant() is
        "да" or "yes" or "true" or "1" or "согласен" or "согласна";

    [GeneratedRegex(@"^\+?[0-9\s().-]{7,32}$")]
    private static partial Regex PhonePattern();
    [GeneratedRegex(@"\{([^{}\r\n]+)\}")]
    private static partial Regex Variables();
}
