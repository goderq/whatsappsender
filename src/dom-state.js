const visible = selector => [...document.querySelectorAll(selector)].some(e => e.getClientRects().length);
if (location.origin !== new URL(arguments[0]).origin) return 'unsupported';
if (!navigator.onLine) return 'offline';
// Inspect WhatsApp notices outside message bubbles. Message content never controls the queue.
const notices = [...document.querySelectorAll('[role=alert], [role=alertdialog], [role=dialog], [data-testid*=banner]')]
    .filter(e => e.getClientRects().length && !e.closest('[data-id],.message-in,.message-out')).map(e => e.innerText).join('\n');
if (/account.{0,60}(restricted|banned)|temporarily banned|too many messages|spam activity|can(?:not|['’]t) use WhatsApp|аккаунт.{0,60}(ограничен|заблокирован)|слишком много сообщений|не можете использовать WhatsApp|из-за спама/i.test(notices)) return 'restricted';
if (/computer not connected|phone not connected|trying to reach phone|reconnecting|нет подключения|телефон не подключ/i.test(notices)) return 'offline';
if (visible('[data-ref] canvas, canvas[aria-label*=QR i], [data-testid=qrcode]')) return 'login';
if (visible('#pane-side, #main header, #main footer [contenteditable=true], [data-testid=contact-info-drawer]')) return 'ready';
// A compact window may display just the contact editor.
const editorTitle = /^(edit contact|edit contact info|new contact|add contact|изменить контакт|редактировать контакт|новый контакт|добавить контакт|добавить новый контакт)$/i;
const editor = [...document.querySelectorAll('h1,h2,h3,[role=heading],div,span')]
    .some(e => !e.closest('[data-id],.message-in,.message-out,#main footer,#pane-side')
        && editorTitle.test((e.textContent || '').trim()) && e.getClientRects().length);
return editor ? 'ready' : 'loading';
