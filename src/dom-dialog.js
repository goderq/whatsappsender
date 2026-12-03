const [allowDialog] = arguments;
const visible = node => node.getClientRects().length
    && getComputedStyle(node).visibility === 'visible';
const clean = value => (value || '').replace(/[\u200e\u200f]/g, '')
    .replace(/[–—‑]/g, '-').replace(/\s+/g, ' ').trim();
const callTip = /^(?:теперь (?:вы можете|можно) совершать аудио- и видеозвонки в WhatsApp Web|you can now (?:make|place) (?:voice|audio) and video calls (?:on|in) WhatsApp Web)\.?$/i;
const controls = 'button,[role=button],[tabindex="0"]';
const closeLabel = /^(close|dismiss|закрыть|×|✕|✖)$/i;
const closeIcon = '[data-icon=x],[data-icon=x-alt],[data-icon=close],[data-icon="wds-ic-cross-filled"],[data-icon="wds-ic-cross-outline"]';
// A welcome tip may be marked as modal even though it only introduces calling.
let close = null;
for (const dialog of document.querySelectorAll('[role=alertdialog],[role=dialog]')) {
    if (!visible(dialog)) continue;
    const label = clean(dialog.innerText).replace(/\s*[×✕✖]$/, '');
    if (callTip.test(label)) {
        const buttons = [...dialog.querySelectorAll(controls)].filter(node =>
            visible(node) && !node.matches(':disabled,[aria-disabled=true]')
            && ([node.getAttribute('aria-label'), node.getAttribute('title'), node.innerText]
                .some(value => closeLabel.test(clean(value))) || node.matches(closeIcon) || node.querySelector(closeIcon))
        );
        const leaves = buttons.filter(node => !buttons.some(other => other !== node && node.contains(other)));
        close ||= leaves.length === 1 ? leaves[0] : null;
    } else if (dialog.matches('[role=alertdialog]') || (!allowDialog && dialog.matches('[aria-modal=true]'))) {
        return 'blocked';
    }
}
return close;
