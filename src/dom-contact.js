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
const buttons = 'button,[role=button],[role=menuitem],[tabindex="0"],a';
const outsideChat = node => !node.closest('[data-id],.message-in,.message-out,#pane-side,#main footer');
const panel = '[data-testid="contact-info-drawer"],[data-testid="contact-info"],aside,[role=complementary],[role=dialog]';
const one = nodes => {
    const found = [...new Set(nodes)].filter(visible);
    const leaves = found.filter(a => !found.some(b => a !== b && a.contains(b)));
    return leaves.length === 1 ? leaves[0] : null;
};
const query = (selector, root = document) => [...root.querySelectorAll(selector)];
const named = nodes => nodes.filter(node => labels(node).some(label => exact.includes(clean(label))));
const cardTitle = /^(contact info|информация о контакте|сведения о контакте|данные контакта|контактные данные)$/i;
const cardLabel = node => cardTitle.test(clean(node.textContent || node.getAttribute('title')));
const drawer = '[data-testid="contact-info-drawer"],[data-testid="contact-info"]';
const identifiable = query(panel).filter(node => visible(node) && node.id !== 'pane-side' &&
    (node.matches(drawer) || query('h1,h2,h3,[role=heading],[data-testid=drawer-title]', node).some(cardLabel)));
const inferred = [];
if (['edit','menu','close','save','diagnostics'].includes(action) && !identifiable.length) {
    for (const heading of query('h1,h2,h3,[role=heading],span,div,[title]')) {
        if (!outsideChat(heading) || !cardLabel(heading) || !visible(heading) || [...heading.children].some(cardLabel)) continue;
        const dedicated = heading.closest(`${drawer},[data-animate-drawer]`);
        if (dedicated && visible(dedicated)) { inferred.push(dedicated); continue; }
        let region = heading.parentElement;
        let candidate = null;
        for (let depth = 0; region && depth < 10; depth++, region = region.parentElement) {
            if (region.matches('#main,#app,body') || query('#pane-side,#main footer', region).some(visible)) break;
            candidate = region;
        }
        if (candidate) inferred.push(candidate);
    }
}
const cards = identifiable.length ? identifiable : inferred;
const scoped = (selector, filter) => cards.flatMap(card => query(selector, card).filter(node => outsideChat(node) && filter(node)));
const control = node => node.closest(buttons) || node;
const iconButtons = (root, selector) => query(selector, root).map(node => node.closest(buttons)).filter(Boolean);
const labelsMatch = (node, regex) => labels(node).some(label => regex.test(clean(label)));
const menuLabel = /^(menu|more|more options|more actions|меню|ещё|еще|другие действия|дополнительные параметры)$/i;
const menuIcons = '[data-icon=menu],[data-icon=more],[data-icon=more-refreshed],[data-icon=overflow],[data-icon="wds-ic-more-vertical-filled"],[data-icon="wds-ic-more-vertical-outline"]';
const header = document.querySelector('#main header');
// The compact Contact info header may expose only a close icon and an unlabelled pencil.
const toolbarEdit = () => {
    for (const card of cards) {
        const titles = query('h1,h2,h3,[role=heading],span,div', card)
            .filter(node => outsideChat(node) && cardLabel(node) && visible(node) && ![...node.children].some(cardLabel));
        for (const title of titles) {
            const bounds = title.getBoundingClientRect();
            const center = bounds.top + bounds.height / 2;
            const isIcon = node => node.matches('[data-icon],svg') || !!node.querySelector('svg,[data-icon]');
            let row = title.parentElement;
            for (let depth = 0; row && card.contains(row) && depth < 5; depth++, row = row.parentElement) {
                const controls = query(`${buttons},[tabindex="-1"]`, row)
                    .filter(node => outsideChat(node) && visible(node) && !node.contains(title) && isIcon(node))
                    .filter(node => {
                        const rect = node.getBoundingClientRect();
                        return Math.abs(rect.top + rect.height / 2 - center) <= Math.max(10, bounds.height / 2);
                    });
                const left = one(controls.filter(node => node.getBoundingClientRect().right <= bounds.left + 2));
                const right = one(controls.filter(node => node.getBoundingClientRect().left >= bounds.right - 2));
                if (left && right && !labelsMatch(right, menuLabel) && !right.querySelector(menuIcons)) return right;
            }
        }
    }
    return null;
};
if (action === 'diagnostics') {
    const icons = roots => [...new Set(roots.flatMap(root => query('[data-icon]', root))
        .filter(node => visible(node) && outsideChat(node))
        .map(node => node.dataset.icon).filter(name => /^[a-z][a-z_-]{0,60}$/i.test(name)))].slice(0, 16);
    return { card: cards.length > 0, chatHeader: !!header, cardIcons: icons(cards), chatIcons: icons(header ? [header] : []) };
}
if (action === 'open') {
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
if (action === 'edit') return one(named(query(buttons).filter(outsideChat)))
    || one(named(query('[role=menu] span,[role=menu] li,[role=listbox] [role=option]').filter(outsideChat)).map(control))
    || one(scoped(buttons, node => labelsMatch(node, /^(edit|изменить|редактировать)$/i)))
    || one(scoped('[data-icon="pencil"],[data-icon="pencil-refreshed"],[data-icon="edit"],[data-icon="contact-add"],[data-icon="add-contact"],[data-icon^="wds-ic-edit"],[data-icon^="wds-ic-pencil"]', visible).map(node => node.closest(buttons)).filter(Boolean))
    || toolbarEdit();
if (action === 'menu') return one(scoped(buttons, node => labelsMatch(node, menuLabel)
    || node.matches('[data-testid="contact-info-menu"]')))
    || one(cards.flatMap(card => iconButtons(card, menuIcons)));
if (action === 'chat-menu') return header && (
    one(query(buttons, header).filter(node => labelsMatch(node, menuLabel) || node.matches('[data-testid="conversation-menu"]')))
    || one(iconButtons(header, menuIcons))
);
if (action === 'close') return one(scoped(buttons, node => labelsMatch(node, /^(close|close contact info|закрыть|закрыть сведения о контакте)$/i)))
    || one(cards.flatMap(card => iconButtons(card, '[data-icon=x],[data-icon=x-alt],[data-icon=close],[data-icon="wds-ic-cross-filled"]')));
if (action === 'first' || action === 'last') {
    const fields = query('input:not([type=hidden]),[contenteditable=true][role=textbox]').filter(node => !node.closest('#main footer,#side'));
    const identifier = action === 'first' ? /first[-_ ]?name|given[-_ ]?name/i : /last[-_ ]?name|family[-_ ]?name/i;
    return one(named(fields)) || one(fields.filter(node => ['id', 'name', 'data-testid', 'autocomplete'].some(key => identifier.test(node.getAttribute(key) || ''))));
}
if (action === 'save') return one(named(query(buttons).filter(outsideChat))) || one(scoped('[data-icon="checkmark"],[data-icon="check"]', visible).map(node => node.closest(buttons)).filter(Boolean));
if (action === 'send') {
    const footer = document.querySelector('#main footer');
    if (!footer) return null;
    return one(named(query(buttons, footer))) || one(query('[data-icon="send"],[data-icon="wds-ic-send-filled"]', footer).map(node => node.closest(buttons)).filter(Boolean));
}
return null;
