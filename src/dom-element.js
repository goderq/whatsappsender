const [selector, names] = arguments;
const visible = e => e.getClientRects().length && getComputedStyle(e).visibility !== 'hidden';
const clean = s => (s || '').trim().toLocaleLowerCase().replace(/\s+/g, ' ');
const wanted = names.map(clean);
const candidates = [...document.querySelectorAll(selector)].filter(e =>
    visible(e) && (!wanted.length || [
        e.getAttribute('aria-label'), e.getAttribute('title'), e.getAttribute('placeholder'),
        ...[...e.labels || []].map(label => label.innerText), e.innerText
    ].some(s => wanted.includes(clean(s))))
);
const leaves = candidates.filter(e => !candidates.some(other => other !== e && e.contains(other)));
return leaves.length === 1 ? leaves[0] : null;
