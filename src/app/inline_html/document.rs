//! Live previews can use HTTPS and WSS. Legacy snapshots stay offline.
//! Generated HTML is an attribute value, never executable in the outer page.
//! This renderer has no GPUI dependencies.
const OFFLINE: &str = "script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; worker-src 'none'";
const WEB: &str = "script-src 'unsafe-inline' https:; style-src 'unsafe-inline' https:; img-src https: data: blob:; font-src https: data:; media-src https: data: blob:; connect-src https: wss:; worker-src blob:";

pub fn render(source: &str, light: bool, web: bool) -> String {
    let policy = if web { WEB } else { OFFLINE };
    let colors = if light {
        "color-scheme:light;--jc-bg:#f7f7f7;--jc-surface:#fff;--jc-text:#171717;--jc-muted:#666;--jc-border:#ddd;--jc-accent:#175ccd;--jc-link:#175ccd"
    } else {
        "color-scheme:dark;--jc-bg:#101010;--jc-surface:#191919;--jc-text:#fafafa;--jc-muted:#aaa;--jc-border:#383838;--jc-accent:#89b6ff;--jc-link:#89b6ff"
    };
    let actions = include_str!("actions.js");
    let measure = include_str!("measure.js");
    let host = include_str!("host.js");
    let resize = include_str!("resize.js");
    let guest = format!(
        r#"<!doctype html><meta charset=utf-8><meta name=referrer content=no-referrer>
<script>({actions})({web})</script><script>{measure}</script>
<style>:where(html){{{colors};--jc-font:system-ui,sans-serif;--jc-mono:ui-monospace,monospace;background:var(--jc-bg);color:var(--jc-text);font:15px/1.45 var(--jc-font)}}:where(button,input,select,textarea){{font:inherit}}:where(img,video){{max-width:100%}}</style>{source}"#
    )
    .replace('&', "&amp;")
    .replace('"', "&quot;")
    .replace('<', "&lt;")
    .replace('>', "&gt;");
    format!(
        r#"<!doctype html><html><head><meta charset=utf-8>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; {policy}; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<meta http-equiv="x-dns-prefetch-control" content="off">
<style>html,body,iframe{{margin:0;border:0;display:block;width:100%;height:100%}}iframe{{min-height:100%}}</style>
</head><body><script>{host}</script><iframe title="Interactive preview" sandbox="allow-scripts" referrerpolicy="no-referrer"
allow="camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'; payment 'none'; autoplay 'none'"
srcdoc="{guest}"></iframe><script>{resize}</script></body></html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_and_snapshot_documents_keep_the_same_sandbox() {
        for web in [false, true] {
            let s = render(
                r#""</iframe><button onclick="go()">A &amp; B</button>"#,
                true,
                web,
            );
            assert_eq!(s.matches("</iframe>").count(), 1);
            assert!(!s.contains("<button"));
            assert!(s.contains("&lt;button onclick=&quot;go()&quot;&gt;A &amp;amp; B"));
            assert!(s.contains("sandbox=\"allow-scripts\""));
            assert_eq!(s.contains("connect-src 'none'"), !web);
            assert_eq!(s.contains("connect-src https: wss:"), web);
            assert_eq!(s.contains("img-src https:"), web);
            assert_eq!(s.contains("script-src 'unsafe-inline' https:"), web);
            assert!(s.contains("frame-src 'none'"));
            assert!(s.contains("form-action 'none'"));
            assert!(s.contains("base-uri 'none'"));
            assert!(!s.contains("allow-same-origin"));
            assert!(!s.contains("allow-popups"));
            assert!(s.contains(":where(html)"));
            assert!(s.contains("--jc-bg:#f7f7f7"));
        }
        assert!(render("<p>ok</p>", false, false).contains("--jc-bg:#101010"));
    }
}
