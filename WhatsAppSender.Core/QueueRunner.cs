namespace WhatsAppSender.Core;

public sealed class QueueRunner(IWebSender sender, Func<bool> hasDue, Func<Job?> claim,
    Action<Job,SendResult> finish, Action disable, Action<Exception> log)
{
    public event Action<string>? Notice;
    public event Action? Changed;

    public async Task RunAsync(CancellationToken shutdown, Func<CancellationToken> operationToken, Func<bool> paused, Func<TimeSpan>? interval = null)
    {
        while (!shutdown.IsCancellationRequested)
        {
            try
            {
                if (!paused() && hasDue())
                {
                    var token = operationToken();
                    var state = await sender.StateAsync();
                    if (state is Connection.Offline or Connection.Restricted or Connection.Unsupported or Connection.Login)
                    {
                        disable();
                        Changed?.Invoke();
                        Notice?.Invoke("Очередь приостановлена. Проверьте подключение и предупреждения WhatsApp Web.");
                    }
                    if (!token.IsCancellationRequested && state == Connection.Ready &&
                        !token.IsCancellationRequested && !paused() && claim() is { } job)
                    {
                        Changed?.Invoke();
                        SendResult result;
                        try { result = await sender.SendAsync(job, token); }
                        catch (Exception error)
                        {
                            log(error);
                            result = new(JobStatus.Unknown, "Сбой во время операции. Проверьте чат вручную.", true);
                        }

                        try { finish(job, result); }
                        catch
                        {
                            disable();
                            throw;
                        }
                        Changed?.Invoke();
                        if (result.Halt) Notice?.Invoke($"Очередь приостановлена. {result.Reason}");
                        var delay = interval?.Invoke() ?? TimeSpan.Zero;
                        if (delay > TimeSpan.Zero) await Task.Delay(delay, shutdown);
                        continue;
                    }
                }
            }
            catch (OperationCanceledException) when (shutdown.IsCancellationRequested) { break; }
            catch (Exception error)
            {
                log(error);
                Notice?.Invoke("Работа очереди остановлена из-за ошибки. Проверьте журнал.");
                return;
            }
            try { await Task.Delay(900, shutdown); }
            catch (OperationCanceledException) { break; }
        }
    }
}
