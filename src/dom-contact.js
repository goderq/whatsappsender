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
const editTitle = /^(edit contact|edit contact info|изменить контакт|редактировать контакт)$/i;
const formTitle = /^(edit contact|edit contact info|new contact|add contact|изменить контакт|редактировать контакт|новый контакт|добавить контакт|добавить новый контакт)$/i;
const titleText = node => clean(node.textContent || node.getAttribute('title'));
const cardLabel = node => cardTitle.test(titleText(node));
const formLabel = node => formTitle.test(titleText(node));
const isFormAction = ['save','editor-back'].includes(action);
const activeLabel = isFormAction ? formLabel : cardLabel;
const drawer = '[data-testid="contact-info-drawer"],[data-testid="contact-info"]';
const identifiable = query(panel).filter(node => visible(node) && node.id !== 'pane-side' &&
    ((!isFormAction && node.matches(drawer)) || query('h1,h2,h3,[role=heading],[data-testid=drawer-title]', node).some(activeLabel)));
const inferred = [];
if (['edit','menu','close','save','editor-back','diagnostics','phone'].includes(action) && !identifiable.length) {
    for (const heading of query('h1,h2,h3,[role=heading],span,div,[title]')) {
        if (!outsideChat(heading) || !activeLabel(heading) || !visible(heading) || [...heading.children].some(activeLabel)) continue;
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
const toolbar = (isLeft = false) => {
    for (const card of cards) {
        const titles = query('h1,h2,h3,[role=heading],span,div', card)
            .filter(node => outsideChat(node) && activeLabel(node) && visible(node) && ![...node.children].some(activeLabel)
                && (!isLeft || editTitle.test(titleText(node))));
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
                if (isLeft && left) return left;
                if (!isLeft && left && right && !labelsMatch(right, menuLabel) && !right.querySelector(menuIcons)) return right;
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
if (action === 'phone') {
    const number = value => {
        const text = (value || '').replace(/[\u200e\u200f]/g, '').trim();
        return /^\+(?:[\s().-]*[0-9]){7,15}$/.test(text) ? text.replace(/\D/g, '') : null;
    };
    const scopes = names[1] === 'header' ? [header].filter(Boolean) : cards;
    const found = new Set(scopes.flatMap(root => query('a[href^="tel:"],span,div,p,[title]', root)
        .filter(node => visible(node) && outsideChat(node))
        .flatMap(node => [number(node.getAttribute('href')?.replace(/^tel:/i, '')),
            number(node.getAttribute('title')), number(node.textContent)]).filter(Boolean)));
    return found.size === 1 ? [...found][0] === names[0] ? 'match' : 'different' : null;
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
    || toolbar();
if (action === 'menu') return one(scoped(buttons, node => labelsMatch(node, menuLabel)
    || node.matches('[data-testid="contact-info-menu"]')))
    || one(cards.flatMap(card => iconButtons(card, menuIcons)));
if (action === 'chat-menu') return header && (
    one(query(buttons, header).filter(node => labelsMatch(node, menuLabel) || node.matches('[data-testid="conversation-menu"]')))
    || one(iconButtons(header, menuIcons))
);
if (action === 'close') return one(scoped(buttons, node => labelsMatch(node, /^(close|close contact info|закрыть|закрыть сведения о контакте)$/i)))
    || one(cards.flatMap(card => iconButtons(card, '[data-icon=x],[data-icon=x-alt],[data-icon=close],[data-icon="wds-ic-cross-filled"]')));
const editable = 'input:not([type=hidden]):not([type=file]),textarea,[contenteditable=true][role=textbox]';
if (action === 'editor-back') return toolbar(true);
if (action === 'first' || action === 'last') {
    const fields = query(editable).filter(node => outsideChat(node) && !node.closest('#side'));
    const identifier = action === 'first' ? /first[-_ ]?name|given[-_ ]?name/i : /last[-_ ]?name|family[-_ ]?name/i;
    return one(named(fields)) || one(fields.filter(node => ['id', 'name', 'data-testid', 'autocomplete'].some(key => identifier.test(node.getAttribute(key) || ''))));
}
if (action === 'save') {
    const enabled = node => !node.matches(':disabled,[aria-disabled=true]') && !node.closest('[aria-disabled=true]');
    const glyph = '[data-icon=check],[data-icon=checkmark],[data-icon^=checkmark-],[data-icon^="wds-ic-check"]';
    const explicit = one(named(scoped(buttons, enabled)))
        || one(named(query(buttons).filter(node => outsideChat(node) && enabled(node))));
    if (explicit) return explicit;
    return one(cards.flatMap(card => {
        const fields = query(editable, card).filter(visible);
        if (!fields.length) return [];
        const bottom = Math.max(...fields.map(field => field.getBoundingClientRect().bottom));
        const afterFields = node => enabled(node) && outsideChat(node)
            && !node.closest('[role=switch],[role=checkbox],[aria-checked]')
            && node.getBoundingClientRect().top >= bottom - 2;
        const known = iconButtons(card, glyph).filter(afterFields);
        if (known.length) return known;
        return query('button,[role=button],[tabindex="0"]', card).filter(node => afterFields(node)
            && (node.querySelector('svg') || node.querySelector('[data-icon]'))
            && !labels(node).some(label => clean(label)));
    }));
}
const sendIcon = '[data-icon="send"],[data-icon="wds-ic-send-filled"]';
const actionable = node => !node.matches(':disabled,[aria-disabled=true]') && !node.closest('[aria-disabled=true]');
if (action === 'send' || action === 'attach') {
    const footer = document.querySelector('#main footer');
    if (!footer) return null;
    const glyph = action === 'send' ? sendIcon : '[data-icon="plus"],[data-icon="clip"],[data-icon="attach-menu-plus"],[data-icon^="wds-ic-plus"]';
    return one(named(query(buttons, footer)).filter(actionable))
        || one(iconButtons(footer, glyph).filter(actionable));
}
if (action === 'file') {
    // File inputs are hidden by WhatsApp. Do not choose arbitrarily between inputs.
    const files = query('input[type=file]').filter(node => !node.disabled && !node.closest('#side,[data-id]') && !node.hasAttribute('capture'));
    const media = accept => /image\/|video\//i.test(accept);
    if (names[0] === 'media') {
        const gallery = files.filter(node => /image\//i.test(node.accept) && /video\//i.test(node.accept));
        if (gallery.length === 1) return gallery[0];
    }
    const wanted = files.filter(node => names[0] === 'media' ? media(node.accept) : !media(node.accept));
    return wanted.length === 1 ? wanted[0] : null;
}
if (action === 'preview-send') {
    const outside = node => !node.closest('footer,[data-id],.message-out,.message-in,#side,#pane-side') && actionable(node);
    return one([...named(query(buttons)), ...iconButtons(document, sendIcon)].filter(outside));
}
return null;
