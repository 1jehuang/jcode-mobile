// Trusted outer document. Only the embedded frame can suggest a size.
// Native UI observes a bounded numeric title, not arbitrary document text.
(() => {
  const frame = document.querySelector('iframe');
  let pending, timer, resizing, fitting;
  function current(width, viewport) {
    return Math.abs(width - frame.clientWidth) <= 2 && Math.abs(viewport - frame.clientHeight) <= 1;
  }
  function apply() {
    timer = null;
    const [width, height, viewport] = pending;
    if (!current(width, viewport)) return;
    document.title = 'jc-size:' + width + ':' + height;
    // Short and viewport-sized pages should follow the WebView. A taller
    // page scrolls in its native parent, not a nested gesture trap.
    const before = frame.clientHeight;
    frame.style.height = height > innerHeight ? height + 'px' : '';
    const after = frame.clientHeight;
    resizing = before === after ? null : {width, viewport: after};
    fitting = height < innerHeight ? {width, height, viewport} : null;
  }
  addEventListener('message', event => {
    if (event.source !== frame.contentWindow || event.origin !== 'null' ||
        !Array.isArray(event.data) || event.data.length !== 4) return;
    const [width, height, viewport, canceled] = event.data;
    if (typeof canceled !== 'boolean' ||
        ![width, height, viewport].every(n => Number.isInteger(n) && n >= 1 && n <= 65535) ||
        !current(width, viewport)) return;
    // A real edit can cancel a pending height transition before its echo.
    if (canceled) fitting = resizing = null;
    // The native host can shrink the WebView to our title without an iframe
    // style change. Don't fit 80vh to 80% of itself again. Consume this once:
    // later edits at the same viewport and newly overflowing content are real.
    if (fitting?.width === width && viewport < fitting.viewport &&
        Math.abs(viewport - fitting.height) <= 1) {
      fitting = resizing = null;
      if (height <= viewport) return;
    }
    // The result of our own height write at the same width isn't new content.
    // Feeding it back would grow a 100vh section plus footer forever.
    if (resizing?.width === width && Math.abs(viewport - resizing.viewport) <= 1) {
      resizing = null;
      return;
    }
    pending = event.data;
    if (!timer) timer = setTimeout(apply, document.title ? 80 : 0);
  });
})();
