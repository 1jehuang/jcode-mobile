// Sizing hints are separate from the user-action port.
(() => {
  let last, transition, scheduled = false;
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
    // A viewport resize can start a CSS height transition. Acknowledge it
    // once, after it finishes or is canceled. Two identical frames aren't
    // enough: the transition may be delayed or moving less than a pixel.
    const canceled = transition?.playState === 'idle';
    if (last && last[0] === innerWidth && last[2] !== innerHeight) {
      if (transition?.playState === 'running') return;
      transition = document.getAnimations?.().find(a => a.playState === 'running' &&
        /^(min-|max-)?(height|block-size)$/.test(a.transitionProperty));
      if (transition) {
        transition.finished.then(request, request);
        return;
      }
    }
    transition = null;
    last = dimensions;
    parent.postMessage([...dimensions, canceled], '*');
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
