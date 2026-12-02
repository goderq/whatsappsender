using System.Text.Json;
using Microsoft.Data.Sqlite;
using WhatsAppSender.Core;

namespace WhatsAppSender.Database;

public sealed class Store(string path)
{
    static Store() => SQLitePCL.Batteries_V2.Init();

    private readonly string _connectionString = new SqliteConnectionStringBuilder { DataSource = path, Pooling = false }.ToString();

    public void Initialize()
    {
        using var db = Open();
        Execute(db, """
            PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS contacts(phone TEXT PRIMARY KEY, payload TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS optouts(phone TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS templates(name TEXT PRIMARY KEY, payload TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS campaigns(id INTEGER PRIMARY KEY, name TEXT NOT NULL, due INTEGER NOT NULL, enabled INTEGER NOT NULL, duplicates INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS jobs(id INTEGER PRIMARY KEY, campaign INTEGER NOT NULL REFERENCES campaigns(id) ON DELETE CASCADE,
                phone TEXT NOT NULL, name TEXT NOT NULL, payload TEXT NOT NULL, status INTEGER NOT NULL,
                updated INTEGER, reason TEXT NOT NULL DEFAULT '', UNIQUE(campaign,phone));
            CREATE INDEX IF NOT EXISTS job_queue ON jobs(campaign,status,id);
            CREATE INDEX IF NOT EXISTS job_phone ON jobs(phone,status);
            CREATE TABLE IF NOT EXISTS campaign_timing(campaign INTEGER PRIMARY KEY REFERENCES campaigns(id) ON DELETE CASCADE, started INTEGER NOT NULL);
            CREATE TRIGGER IF NOT EXISTS campaign_started AFTER UPDATE OF status ON jobs
                WHEN OLD.status=0 AND NEW.status=1
                BEGIN INSERT OR IGNORE INTO campaign_timing(campaign,started) VALUES(NEW.campaign,NEW.updated); END;
            """);
        using var tx = db.BeginTransaction();
        Execute(db, "UPDATE campaigns SET enabled=0 WHERE id IN (SELECT campaign FROM jobs WHERE status=$active)", tx, ("$active", JobStatus.InProgress));
        Execute(db, "UPDATE jobs SET status=$unknown,updated=$now,reason=$reason WHERE status=$active", tx,
            ("$unknown", JobStatus.Unknown), ("$active", JobStatus.InProgress), ("$now", Now()),
            ("$reason", "Приложение завершило работу во время отправки. Проверьте чат вручную."));
        tx.Commit();
    }

    public List<Contact> Contacts() => Read("SELECT payload FROM contacts ORDER BY phone", r =>
    {
        var contact = Deserialize<Contact>(r.GetString(0));
        return contact with { Fields = new(contact.Fields, StringComparer.OrdinalIgnoreCase) };
    });

    public void SaveContacts(IEnumerable<Contact> contacts, bool importing = false)
    {
        using var db = Open();
        using var tx = db.BeginTransaction();
        foreach (var contact in contacts)
        {
            // An import cannot clear a manually set exclusion.
            var value = contact;
            if (importing)
            {
                using var old = Command(db, "SELECT payload FROM contacts WHERE phone=$phone", tx, ("$phone", contact.Phone));
                if (old.ExecuteScalar() is string json && Deserialize<Contact>(json).Excluded)
                    value = contact with { Excluded = true };
            }
            Execute(db, "INSERT OR REPLACE INTO contacts VALUES($phone,$payload)", tx, ("$phone", value.Phone), ("$payload", Serialize(value)));
            if (value.Excluded || !value.Consent)
                SkipPending(db, tx, value.Phone, value.Excluded ? "Контакт исключён." : "Согласие отсутствует.");
        }
        tx.Commit();
    }

    public List<string> Optouts() => Read("SELECT phone FROM optouts ORDER BY phone", r => r.GetString(0));
    public void OptOut(string phone, bool blocked)
    {
        using var db = Open();
        using var tx = db.BeginTransaction();
        Execute(db, blocked ? "INSERT OR IGNORE INTO optouts VALUES($phone)" : "DELETE FROM optouts WHERE phone=$phone", tx, ("$phone", phone));
        if (blocked) SkipPending(db, tx, phone, "Получатель отказался от сообщений.");
        tx.Commit();
    }

    private static void SkipPending(SqliteConnection db, SqliteTransaction tx, string phone, string reason) =>
        Execute(db, "UPDATE jobs SET status=$skip,updated=$now,reason=$reason WHERE phone=$phone AND status=$pending", tx,
            ("$skip", JobStatus.Skipped), ("$now", Now()), ("$reason", reason), ("$phone", phone), ("$pending", JobStatus.Pending));

    public List<Template> Templates() => Read("SELECT name,payload FROM templates ORDER BY name", r => new Template(r.GetString(0), Deserialize<Message>(r.GetString(1))));
    public void SaveTemplate(Template template) => Write("INSERT OR REPLACE INTO templates VALUES($name,$payload)", ("$name", template.Name), ("$payload", Serialize(template.Message)));
    public void DeleteTemplate(string name) => Write("DELETE FROM templates WHERE name=$name", ("$name", name));
    public string? Setting(string key) => Read("SELECT value FROM settings WHERE key=$key", r => r.GetString(0), ("$key", key)).FirstOrDefault();
    public void Set(string key, string value) => Write("INSERT OR REPLACE INTO settings VALUES($key,$value)", ("$key", key), ("$value", value));

    public long CreateCampaign(string name, DateTimeOffset due, int duplicates,
        IEnumerable<(Contact Contact, Message Message, JobStatus Status, string Reason)> jobs)
    {
        using var db = Open();
        using var tx = db.BeginTransaction();
        Execute(db, "INSERT INTO campaigns(name,due,enabled,duplicates) VALUES($name,$due,1,$duplicates)", tx,
            ("$name", name), ("$due", due.ToUnixTimeMilliseconds()), ("$duplicates", duplicates));
        using var idCommand = Command(db, "SELECT last_insert_rowid()", tx);
        var id = (long)idCommand.ExecuteScalar()!;
        foreach (var entry in jobs)
        {
            var payload = Serialize(entry.Message);
            var status = entry.Status;
            var reason = entry.Reason;
            if (status == JobStatus.Pending)
            {
                using var duplicate = Command(db, """
                    SELECT 1 FROM jobs WHERE phone=$phone AND status IN (0,1,5)
                    AND json_remove(payload, '$.RenameContact')=json_remove($payload, '$.RenameContact') LIMIT 1
                    """, tx, ("$phone", entry.Contact.Phone), ("$payload", payload));
                if (duplicate.ExecuteScalar() != null)
                {
                    status = JobStatus.Skipped;
                    reason = "Такое сообщение уже в очереди или его предыдущий результат неизвестен.";
                }
            }
            Execute(db, "INSERT INTO jobs(campaign,phone,name,payload,status,updated,reason) VALUES($id,$phone,$name,$payload,$status,$updated,$reason)", tx,
                ("$id", id), ("$phone", entry.Contact.Phone), ("$name", entry.Contact.Name),
                ("$payload", payload), ("$status", status),
                ("$updated", status == JobStatus.Pending ? DBNull.Value : Now()), ("$reason", reason));
        }
        tx.Commit();
        return id;
    }

    public List<Campaign> Campaigns() => Read("SELECT * FROM campaigns ORDER BY id DESC", r =>
        new Campaign(r.GetInt64(0), r.GetString(1), DateTimeOffset.FromUnixTimeMilliseconds(r.GetInt64(2)).ToLocalTime(), r.GetBoolean(3), r.GetInt32(4)));

    public DateTimeOffset? Started(long campaign) => Read("SELECT started FROM campaign_timing WHERE campaign=$id",
        r => (DateTimeOffset?)DateTimeOffset.FromUnixTimeMilliseconds(r.GetInt64(0)), ("$id", campaign)).FirstOrDefault();

    public List<Job> Jobs(long campaign) => Read("SELECT * FROM jobs WHERE campaign=$id ORDER BY id", ReadJob, ("$id", campaign));
    public List<Job> History() => Read("SELECT * FROM jobs WHERE status>1 ORDER BY updated DESC,id DESC", ReadJob);

    private static Job ReadJob(SqliteDataReader r) => new(r.GetInt64(0), r.GetInt64(1), r.GetString(2), r.GetString(3),
        Deserialize<Message>(r.GetString(4)), (JobStatus)r.GetInt32(5),
        r.IsDBNull(6) ? null : DateTimeOffset.FromUnixTimeMilliseconds(r.GetInt64(6)), r.GetString(7));

    public bool HasDue() => Read("""
        SELECT 1 FROM jobs JOIN campaigns ON campaign=campaigns.id
        WHERE status=0 AND enabled=1 AND due<=$now LIMIT 1
        """, r => r.GetInt32(0), ("$now", Now())).Count != 0;

    public Job? Claim()
    {
        using var db = Open();
        using var command = Command(db, """
            UPDATE jobs SET status=1,updated=$now WHERE id=(
              SELECT jobs.id FROM jobs JOIN campaigns ON campaign=campaigns.id
              WHERE status=0 AND enabled=1 AND due<=$now ORDER BY due,campaign,jobs.id LIMIT 1
            ) RETURNING *
            """, null, ("$now", Now()));
        using var reader = command.ExecuteReader();
        return reader.Read() ? ReadJob(reader) : null;
    }

    public void Finish(Job job, SendResult result)
    {
        using var db = Open();
        using var tx = db.BeginTransaction();
        Execute(db, "UPDATE jobs SET status=$status,updated=$now,reason=$reason WHERE id=$id AND status=1", tx,
            ("$status", result.Status), ("$now", Now()), ("$reason", result.Reason), ("$id", job.Id));
        if (result.Halt) Execute(db, "UPDATE campaigns SET enabled=0 WHERE enabled=1", tx);
        tx.Commit();
    }

    public void Enable(long id, bool enabled) => Write("UPDATE campaigns SET enabled=$enabled WHERE id=$id", ("$enabled", enabled), ("$id", id));
    public void DisableAll() => Write("UPDATE campaigns SET enabled=0 WHERE enabled=1");
    public void Stop(long id) => Write("UPDATE jobs SET status=4,updated=$now,reason='Кампания остановлена.' WHERE campaign=$id AND status=0",
        ("$now", Now()), ("$id", id));

    public void Backup(string destination)
    {
        using var source = Open();
        using var target = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = destination, Pooling = false }.ToString());
        target.Open();
        source.BackupDatabase(target);
    }

    public void Clear() => Write("DELETE FROM jobs; DELETE FROM campaigns; DELETE FROM contacts; DELETE FROM optouts; DELETE FROM templates; DELETE FROM settings; VACUUM;");

    private SqliteConnection Open()
    {
        var db = new SqliteConnection(_connectionString);
        db.Open();
        Execute(db, "PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;");
        return db;
    }

    private void Write(string sql, params (string Key, object Value)[] args)
    {
        using var db = Open();
        Execute(db, sql, null, args);
    }

    private List<T> Read<T>(string sql, Func<SqliteDataReader,T> read, params (string Key, object Value)[] args)
    {
        using var db = Open();
        using var command = Command(db, sql, null, args);
        using var reader = command.ExecuteReader();
        var rows = new List<T>();
        while (reader.Read()) rows.Add(read(reader));
        return rows;
    }

    private static SqliteCommand Command(SqliteConnection db, string sql, SqliteTransaction? tx, params (string Key, object Value)[] args)
    {
        var command = db.CreateCommand();
        command.Transaction = tx;
        command.CommandText = sql;
        foreach (var (key, value) in args) command.Parameters.AddWithValue(key, value is JobStatus status ? (int)status : value);
        return command;
    }

    private static void Execute(SqliteConnection db, string sql, SqliteTransaction? tx = null, params (string Key, object Value)[] args)
    {
        using var command = Command(db, sql, tx, args);
        command.ExecuteNonQuery();
    }

    private static long Now() => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
    private static string Serialize<T>(T value) => JsonSerializer.Serialize(value);
    private static T Deserialize<T>(string value) => JsonSerializer.Deserialize<T>(value)!;
}
