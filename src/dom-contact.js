const [action, names] = arguments;
const visible = node => node.getClientRects().length && getComputedStyle(node).visibility === 'visible';
const clean = text => (text || '').trim().replace(/\s+/g, ' ').toLocaleLowerCase();
const exact = names.map(clean);
const labels = element => [
    element.getAttribute('aria-label'), element.getAttribute('title'), element.getAttribute('placeholder'),
    ...(element.getAttribute('aria-labelledby') || '').split(/\s+/).map(id => document.getElementById(id)?.innerText),
    ...[...element.labels || []].map(label => label.innerText),
    element.innerText
];
const buttons = 'button,[role=button],[role=menuitem]';
const panel = '[data-testid="contact-info-drawer"],[data-testid="contact-info"],aside,[role=complementary],[role=dialog]';
const one = nodes => {
    const found = [...new Set(nodes)].filter(visible);
    const leaves = found.filter(a => !found.some(b => a !== b && a.contains(b)));
    return leaves.length === 1 ? leaves[0] : null;
};
const query = (selector, root = document) => [...root.querySelectorAll(selector)];
const named = nodes => nodes.filter(node => labels(node).some(label => exact.includes(clean(label))));
const contactPanel = node => visible(node) && node.id !== 'pane-side' && (
    node.matches('[data-testid="contact-info-drawer"],[data-testid="contact-info"]')
    || query('h1,h2,h3,[role=heading],[data-testid=drawer-title]', node).some(heading =>
        /^(contact info|информация о контакте|сведения о контакте|данные контакта|контактные данные)$/i.test(clean(heading.innerText)))
);
const scoped = (selector, filter) => query(panel).filter(contactPanel)
    .flatMap(panel => query(selector, panel).filter(filter));
const control = node => node.closest(buttons) || node;
if (action === 'open') {
    const header = document.querySelector('#main header');
    if (!header) return null;
    const controls = query(buttons, header);
    const title = query('[data-testid="conversation-info-header-chat-title"]', header);
    return one(controls.filter(node => /^(open contact info|contact info|информация о контакте|данные контакта|сведения о контакте)$/i.test(clean(node.getAttribute('aria-label') || node.getAttribute('title')))))
        || one(title.map(control))
        || one(query('span[title]', header).map(control));
}
if (action === 'title') {
    const normalize = text => (text || '').trim().replace(/\s+/g, ' ');
    const title = normalize(names[0]);
    return one(query('#main header span,#main header [title],#main header h1,#main header h2,#main header [role=heading]')
        .filter(node => [node.innerText, node.getAttribute('title')].some(value => normalize(value) === title)));
}
if (action === 'edit') return one(named(query(buttons)))
    || one(scoped(buttons, node => /^(edit|изменить|редактировать)$/i.test(clean(node.getAttribute('aria-label') || node.getAttribute('title')))))
    || one(scoped('[data-icon="pencil"],[data-icon="edit"],[data-icon="contact-add"],[data-icon="add-contact"]', visible).map(node => node.closest(buttons)).filter(Boolean));
if (action === 'menu') return one(scoped(buttons, node => {
    if (node.closest('#pane-side,#main footer')) return false;
    return /^(menu|more options|меню|другие действия|дополнительные параметры)$/i.test(clean(node.getAttribute('aria-label') || node.getAttribute('title')))
        || node.matches('[data-testid="contact-info-menu"]');
}));
if (action === 'close') return one(scoped(buttons, node => /^(close|close contact info|закрыть|закрыть сведения о контакте)$/i.test(clean(node.getAttribute('aria-label') || node.getAttribute('title')))));
if (action === 'first' || action === 'last') {
    const fields = query('input:not([type=hidden]),[contenteditable=true][role=textbox]').filter(node => !node.closest('#main footer,#side'));
    const identifier = action === 'first' ? /first[-_ ]?name|given[-_ ]?name/i : /last[-_ ]?name|family[-_ ]?name/i;
    return one(named(fields)) || one(fields.filter(node => ['id', 'name', 'data-testid', 'autocomplete'].some(key => identifier.test(node.getAttribute(key) || ''))));
}
if (action === 'save') return one(named(query(buttons))) || one(scoped('[data-icon="checkmark"],[data-icon="check"]', visible).map(node => node.closest(buttons)).filter(Boolean));
if (action === 'send') {
    const footer = document.querySelector('#main footer');
    if (!footer) return null;
    return one(named(query(buttons, footer))) || one(query('[data-icon="send"],[data-icon="wds-ic-send-filled"]', footer).map(node => node.closest(buttons)).filter(Boolean));
}
return null;
