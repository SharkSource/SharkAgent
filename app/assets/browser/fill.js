// Prepara um campo para receber `text`, ou já o muda, se ele não for de digitar.
function (text) {
  const el = this.nodeType === 1 ? this : this.parentElement;
  if (el.disabled || el.readOnly) return { problem: 'O campo não aceita mudanças' };
  const changed = () => {
    el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  el.focus();
  if (el.tagName === 'SELECT') {
    const options = [...el.options];
    const same = (option) => option.label.trim() === text.trim() || option.value === text;
    const option = options.find(same);
    if (!option) return { problem: `Não há essa opção. As que existem: ${options.map((o) => o.label.trim()).join(', ').slice(0, 2000)}` };
    el.value = option.value;
    changed();
    return { done: true };
  }
  const picked = ['date', 'time', 'month', 'week', 'datetime-local', 'color', 'range'];
  if (el.tagName === 'INPUT' && picked.includes(el.type)) {
    // Pelo caminho original: o React troca o do próprio campo para saber quem o mudou.
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, text);
    changed();
    return el.value ? { done: true } : { problem: `O campo não aceitou "${text}"; ele é do tipo ${el.type}` };
  }
  if (el.isContentEditable) getSelection().selectAllChildren(el);
  else if (typeof el.select === 'function') el.select();
  else return { problem: 'Isto não é um campo de texto' };
  return { done: false };
}
