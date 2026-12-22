// Runs first in the opaque frame, before any generated JavaScript. The
// original page gets one private port. A navigation cannot inherit it.
web => {
  // Match the iOS host. Live resource loading does not need peer transports.
  for (const name of ['RTCPeerConnection', 'webkitRTCPeerConnection', 'WebTransport']) {
    try { Object.defineProperty(window, name, {value:undefined, configurable:false}); } catch {}
  }
  const {port1, port2} = new MessageChannel();
  const send = port1.postMessage.bind(port1);
  parent.postMessage('jcode:preview', '*', [port2]);
  const waiting = new Map();
  let next = 0, activation;
  port1.onmessage = ({data}) => waiting.get(data.id)?.(data.ok === true);

  // One action during the actual event dispatch, not on load, synthetic
  // clicks, timers or an arbitrary message from another script or iframe.
  function activate(event) {
    if (event.isTrusted && (event.type === 'click' ||
        (!event.repeat && (event.key === 'Enter' || event.key === ' ')))) activation = event;
  }
  addEventListener('click', activate, true);
  addEventListener('keydown', activate, true);
  function request(action, value) {
    if (!activation?.eventPhase || typeof value !== 'string' || !value.length || value.length > 4096)
      return Promise.resolve(false);
    activation = null;
    const id = ++next;
    return new Promise(resolve => {
      const timeout = setTimeout(() => finish(false), 8000);
      function finish(ok) {
        clearTimeout(timeout);
        waiting.delete(id);
        resolve(ok);
      }
      waiting.set(id, finish);
      send({id, action, value});
    });
  }
  const api = Object.freeze({
    web,
    openURL: url => request('openURL', url),
    copyToClipboard: text => request('copyToClipboard', text),
    share: text => request('share', text),
    // A draft, never an automatic turn or a shell invocation.
    sendPrompt: text => request('sendPrompt', text),
  });
  // Allow a classic script to declare `const jcode = window.jcode`. Neither
  // the private port nor link handling relies on the guest's global binding.
  Object.defineProperty(window, 'jcode', {value:api, configurable:true});

  // Keep the card (and any user selections) mounted behind the system browser.
  addEventListener('click', event => {
    if (event.defaultPrevented) return;
    const link = event.composedPath().find(node => node.matches?.('a[href],area[href]'));
    const url = link?.getAttribute('href')?.trim();
    if (!url || url.startsWith('#')) return;
    event.preventDefault();
    api.openURL(url);
  });
  window.open = url => { api.openURL(String(url ?? '').trim()); return null; };
}
