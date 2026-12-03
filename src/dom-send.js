const [expected, kind] = arguments;
const main = document.querySelector('#main');
const header = main?.querySelector('header');
const visible = node => node.getClientRects().length && getComputedStyle(node).visibility === 'visible';
const clean = value => value.replace(/\r\n?/g, '\n').replace(/[\u200e\u200f]/g, '').replaceAll('\u00a0', ' ').trim();
const label = header?.querySelector('[data-testid="conversation-info-header-chat-title"]')
    || header?.querySelector('span[title],h1,h2');
const title = clean(label?.getAttribute('title') || label?.textContent || '');
const chat = title ? [performance.timeOrigin, location.href, title] : null;
if (!expected) return {chat};
const ticks = [
    '[data-icon=msg-check],[data-icon=msg-dblcheck],[data-icon=msg-dblcheck-ack]',
    '[data-testid=msg-meta] :is([aria-label=Sent i],[aria-label=Delivered i],[aria-label=Read i],'
        + '[aria-label=Отправлено i],[aria-label=Доставлено i],[aria-label=Прочитано i])'
].join(',');
const candidates = [...(main?.querySelectorAll('[data-id^=true_],.message-out') || [])];
const roots = new Set(candidates.map(node =>
    node.closest('[data-id^=true_]') || node.closest('.message-out')));
const bubbles = [...roots].filter(node => !node.parentElement?.closest('[data-id^=true_],.message-out'));
const plain = node => {
    const copy = node.cloneNode(true);
    // Keep line breaks and emoji even when WhatsApp renders them as elements.
    for (const br of copy.querySelectorAll('br')) br.replaceWith('\n');
    for (const img of copy.querySelectorAll('img[alt]')) img.replaceWith(img.alt);
    for (const meta of copy.querySelectorAll(ticks + ',[data-testid=msg-meta],time')) meta.remove();
    return clean(copy.textContent || '');
};
const formatted = expected.replace(/(?<![\p{L}\p{N}])([*_~])(?=\S)([^\n]+?)(?<=\S)\1(?![\p{L}\p{N}])/gu, '$2')
    .replace(/```([\s\S]+?)```/g, '$1').replace(/`([^`\n]+?)`/g, '$1');
return {chat, bubbles: bubbles.map(node => {
    const content = [...node.querySelectorAll('.selectable-text,.copyable-text,[data-testid=msg-text]')];
    const actual = (content.length ? content : [node]).map(plain);
    let matches = actual.some(value => value === clean(expected) || (kind === 'text' && value === clean(formatted)));
    if (kind !== 'text') {
        matches ||= [...node.querySelectorAll('[title],[download]')].some(item =>
            [item.title, item.getAttribute('download')].includes(expected));
        if (kind === 'media') matches ||= !!node.querySelector(
            'video,[data-testid="image-thumb"],[data-testid="video-thumb"],img[src^="blob:"]'
        );
    }
    return {
        element: node,
        key: node.getAttribute('data-id'),
        matches,
        confirmed: visible(node) && [...node.querySelectorAll(ticks)].some(visible)
    };
})};
