// Trusted outer document. Only the embedded frame can suggest a size.
// Native UI observes a bounded numeric title, not arbitrary document text.
(() => {
  const frame = document.querySelector('iframe');
  let pending, timer, resizing;
  function apply() {
    timer = null;
    const [width, height] = pending;
    if (Math.abs(width - frame.clientWidth) > 2) return;
    document.title = 'jc-size:' + width + ':' + height;
    // Short and viewport-sized pages should follow the WebView. A taller
    // page scrolls in its native parent, not a nested gesture trap.
    const before = frame.clientHeight;
    frame.style.height = height > innerHeight ? height + 'px' : '';
    const after = frame.clientHeight;
    resizing = before === after ? null : after;
  }
  addEventListener('message', event => {
    if (event.source !== frame.contentWindow || event.origin !== 'null' ||
        !Array.isArray(event.data) || event.data.length !== 3 ||
        ![...event.data].every(n => Number.isInteger(n) && n >= 1 && n <= 65535)) return;
    const [width, , viewport] = event.data;
    if (Math.abs(width - frame.clientWidth) > 2 || Math.abs(viewport - frame.clientHeight) > 1) return;
    // The immediate result of our own height write isn't new content.
    // Feeding it back would grow a 100vh section plus footer forever.
    if (resizing && Math.abs(viewport - resizing) <= 1) {
      resizing = null;
      return;
    }
    pending = event.data;
    if (!timer) timer = setTimeout(apply, document.title ? 80 : 0);
  });
})();
