// Roda em um mundo à parte, em que os scripts da página não mexem. `this` é o que o Claude apontou;
// a resposta diz o que ele é, onde está e o que usá-lo pode fazer.
function () {
  const text = (value, most) => String(value ?? '').replace(/\s+/g, ' ').trim().slice(0, most);
  const parent = (node) => node.parentNode ?? node.host;
  const within = (node, root) => {
    while (node && node !== root) node = parent(node);
    return !!node;
  };
  const CONTROLS =
    'button, input, a[href], summary, select, textarea, label, [contenteditable=""], [contenteditable=true], ' +
    '[role=button], [role=link], [role=menuitem], [role=tab], [role=switch], [role=option], [role=checkbox], [role=radio]';
  const controlOf = (node) => {
    let at = node;
    while (at && !(at.nodeType === 1 && at.matches(CONTROLS))) at = parent(at);
    return at?.tagName === 'LABEL' && at.control ? at.control : at;
  };
  const start = this.nodeType === 1 ? this : this.parentElement;
  if (!start?.isConnected) return null;
  const control = controlOf(start) ?? start;
  const kind = (el) => (el.tagName === 'INPUT' || el.tagName === 'BUTTON' ? el.type : el.tagName).toLowerCase();
  const TYPED = ['text', 'search', 'email', 'url', 'tel', 'number', 'password', 'textarea'];
  const typed = (el) => TYPED.includes(kind(el)) || el.isContentEditable;
  const caption = (label) => {
    const copy = label.cloneNode(true);
    for (const inner of copy.querySelectorAll('select, textarea, input, button, script, style')) inner.remove();
    return copy.textContent;
  };
  const name = (el) =>
    text(el.getAttribute('aria-label'), 200) ||
    text([...(el.labels ?? [])].map(caption).join(' '), 200) ||
    (['submit', 'button', 'reset'].includes(kind(el)) && text(el.value, 200)) ||
    (!typed(el) && el.tagName !== 'SELECT' && text(el.innerText, 200)) ||
    text(el.title || el.alt || el.placeholder || el.name, 200);
  const searches = (el) =>
    kind(el) === 'search' ||
    el.getAttribute('role') === 'searchbox' ||
    /^(q|s|query|search|busca|pesquisa|keywords?|termo?)$/i.test(el.name || el.id || '');

  start.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
  // Uma caixa de marcar desenhada pelo site costuma não ter tamanho: quem aparece é o rótulo dela.
  const drawn = [start, control, ...(control.labels ?? [])];
  const boxes = drawn.flatMap((el) => [...el.getClientRects()]);
  const box = boxes.find(({ width, height }) => width > 0 && height > 0);
  let spot = null;
  let cover = null;
  if (box) {
    const middle = (from, size, limit) =>
      (Math.max(from, 0) + Math.min(from + size, limit)) / 2;
    spot = { x: middle(box.x, box.width, innerWidth), y: middle(box.y, box.height, innerHeight) };
    let at = document.elementFromPoint(spot.x, spot.y);
    while (at?.shadowRoot) {
      const inner = at.shadowRoot.elementFromPoint(spot.x, spot.y);
      if (!inner || inner === at) break;
      at = inner;
    }
    const reached = at && (within(at, start) || controlOf(at) === control);
    if (!reached) cover = at ? text(at.innerText, 80) || at.tagName.toLowerCase() : 'nada';
  }

  const form = control.form ?? control.closest('form');
  const inside = form ? [...form.elements] : [];
  const lines = inside.filter((el) => typed(el) && el.getClientRects().length);
  const fields = inside
    .filter((el) => !['hidden', 'submit', 'button', 'reset', 'image', 'fieldset', 'output'].includes(kind(el)))
    .filter((el) => !['checkbox', 'radio'].includes(kind(el)) || el.checked)
    .map((el) => {
      const chosen = el.tagName === 'SELECT' && [...el.selectedOptions].map((option) => option.label).join(', ');
      const files = kind(el) === 'file' && [...el.files].map((file) => file.name).join(', ');
      const marked = ['checkbox', 'radio'].includes(kind(el)) && 'marcado';
      const value = kind(el) === 'password' ? '•'.repeat(el.value.length) : chosen || files || marked || el.value;
      return [name(el) || kind(el), String(value ?? '')];
    })
    .filter(([, value]) => value);
  const search = form
    ? lines.length === 1 && (form.getAttribute('role') === 'search' || searches(lines[0]))
    : searches(control);
  const dialog = control.closest('dialog, [role=dialog], [role=alertdialog], [aria-modal=true]');
  const target = form && new URL(form.getAttribute('action') || location.href, location.href);
  return {
    name: name(control),
    kind: control.getAttribute('role') ?? kind(control),
    typed: typed(control),
    password: kind(control) === 'password',
    file: kind(control) === 'file',
    disabled: !!control.disabled || control.getAttribute('aria-disabled') === 'true',
    submits: !!form && ['submit', 'image'].includes(kind(control)),
    search,
    fields,
    destination: target ? target.host : '',
    dialog: dialog ? text(dialog.innerText, 600) : '',
    spot,
    cover,
  };
}
