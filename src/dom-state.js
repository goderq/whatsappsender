const visible = selector => [...document.querySelectorAll(selector)].some(e => e.getClientRects().length);
if (location.origin !== new URL(arguments[0]).origin) return 'unsupported';
if (!navigator.onLine) return 'offline';
// Inspect WhatsApp notices outside message bubbles. Message content never controls the queue.
const notices = [...document.querySelectorAll('[role=alert], [role=alertdialog], [role=dialog], [data-testid*=banner]')]
    .filter(e => e.getClientRects().length && !e.closest('[data-id]')).map(e => e.innerText).join('\n');
if (/account.{0,60}(restricted|banned)|temporarily banned|too many messages|spam activity|can't use WhatsApp|аккаунт.{0,60}(ограничен|заблокирован)|слишком много сообщений/i.test(notices)) return 'restricted';
if (/computer not connected|phone not connected|trying to reach phone|reconnecting|нет подключения|телефон не подключ/i.test(notices)) return 'offline';
if (visible('[data-ref] canvas, canvas[aria-label*=QR], [data-testid=qrcode]')) return 'login';
if (visible('#pane-side, #main header, #main footer [contenteditable=true], [data-testid=contact-info-drawer]')) return 'ready';
return 'loading';
