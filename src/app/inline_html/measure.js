// This script runs inside the opaque document. Only numeric dimensions
// leave the frame. No selectors, document text, input or native callbacks.
(() => {
  let last, scheduled = false;
  function measure() {
    scheduled = false;
    const body = document.body, root = document.documentElement;
    if (!body || !innerWidth) return;
    // scrollHeight on the root is *at least* the viewport, even for a tiny
    // button. Use the end of the body unless something actually overflows.
    const bottom = body.getBoundingClientRect().bottom + scrollY;
    const margin = Math.max(0, parseFloat(getComputedStyle(body).marginBottom) || 0);
    let height = Math.ceil(bottom + margin);
    if (root.scrollHeight > innerHeight) height = Math.max(height, root.scrollHeight);
    if (!body.offsetHeight && body.childElementCount) height = Math.max(height, innerHeight);
    height = Math.min(65535, Math.max(1, height));
    // Acknowledge a change of iframe height even when the content is stable.
    const dimensions = [innerWidth, height, innerHeight];
    if (last && last.every((value, i) => value === dimensions[i])) return;
    last = dimensions;
    parent.postMessage(dimensions, '*');
  }
  function request() {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(measure);
  }
  addEventListener('DOMContentLoaded', () => {
    const observer = new ResizeObserver(request);
    observer.observe(document.body);
    observer.observe(document.documentElement);
    request();
  }, {once:true});
  addEventListener('resize', request);
  addEventListener('load', request, true);
})();
