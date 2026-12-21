// This script belongs only to the native wrapper, not the guest document.
// Keep the Android main-frame port and iOS handler out of the guest realm.
(() => {
  let guest, android;
  const actions = new Set(['openURL', 'copyToClipboard', 'share', 'sendPrompt']);
  function reply(id, ok) { guest.postMessage({id, ok:ok === true}); }
  async function route({data}) {
    const {id, action, value} = data || {};
    if (!Number.isInteger(id) || id < 1 || id > 2147483647) return;
    if (!actions.has(action) || typeof value !== 'string' || !value.trim() ||
        value.length > 4096 || new TextEncoder().encode(value).length > 4096 ||
        (navigator.userActivation && !navigator.userActivation.isActive)) return reply(id, false);
    try {
      if (action === 'openURL') {
        const authority = /^https?:\/\/([^/?#]+)/i.exec(value)?.[1];
        if (!authority || authority.includes('@') || /[\x00-\x20\x7f\\]/.test(value)) return reply(id, false);
        const url = new URL(value);
        if (!url.hostname || url.username || url.password) return reply(id, false);
      }
      const json = JSON.stringify({id, action, value});
      if (android) android.postMessage(json);
      else reply(id, await window.webkit.messageHandlers.jcode.postMessage(json));
    } catch { reply(id, false); }
  }
  addEventListener('message', event => {
    if (!event.isTrusted || event.ports.length !== 1) return;
    if (event.data === 'jcode:preview' && !guest && event.origin === 'null' &&
        event.source === document.querySelector('iframe')?.contentWindow) {
      guest = event.ports[0];
      guest.onmessage = route;
    } else if (event.data === 'jcode:actions' && !android && !event.source) {
      android = event.ports[0];
      android.onmessage = ({data}) => {
        const {id, ok} = JSON.parse(data);
        if (guest) reply(id, ok);
      };
    }
  });
})();
