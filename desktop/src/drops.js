// Runs in every page and frame the window loads (see window.rs). A web view goes to a link or a
// file dropped on a page that doesn't take it, and that would take the place of the chat, in a
// window without an address bar. So what no other handler took (attach.js takes files on the
// message box) and no field can take is refused here.
(function () {
  const TEXT = ['text', 'search', 'url', 'email', 'tel', 'password', 'number'];

  /** Whether the web view itself puts what is dropped on `node` into a field. */
  function takesDrops(node, files) {
    const el = node && node.nodeType === Node.TEXT_NODE ? node.parentElement : node;
    if (!(el instanceof Element)) return false;
    if (el.matches('input, textarea')) {
      if (el.disabled) return false;
      if (el.type === 'file') return files;
      return !files && !el.readOnly && (el.localName === 'textarea' || TEXT.includes(el.type));
    }
    return !files && el.isContentEditable;
  }

  function refuse(e) {
    if (e.defaultPrevented) return;
    const files = Array.from(e.dataTransfer?.types || []).includes('Files');
    if (takesDrops(e.composedPath()[0], files)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'none';
  }

  // On the window, so after the page's own handlers. Both: on a Mac wry allows the drop even
  // where `dragover` says "none".
  window.addEventListener('dragover', refuse);
  window.addEventListener('drop', refuse);
})();
