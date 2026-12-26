//! Live previews can use HTTPS and WSS. Legacy snapshots stay offline.
//! Generated HTML is an attribute value, never executable in the outer page.
//! This renderer has no GPUI dependencies.
const OFFLINE: &str = "script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; worker-src 'none'";
const WEB: &str = "script-src 'unsafe-inline' https:; style-src 'unsafe-inline' https:; img-src https: data: blob:; font-src https: data:; media-src https: data: blob:; connect-src https: wss:; worker-src blob:";

pub fn render(source: &str, light: bool, web: bool) -> String {
    let policy = if web { WEB } else { OFFLINE };
    // Keep the shared cascade layer inside srcdoc, before unlayered author CSS.
    let assets = include_str!("html_preview_assets.css");
    let defaults = include_str!("html_preview.css");
    let dark = if light {
        ""
    } else {
        include_str!("html_preview_dark.css")
    };
    let actions = include_str!("actions.js");
    let measure = include_str!("measure.js");
    let host = include_str!("host.js");
    let resize = include_str!("resize.js");
    let guest = format!(
        r#"<!doctype html><meta charset=utf-8><meta name=referrer content=no-referrer>
<script>({actions})({web})</script><script>{measure}</script>
<style>{assets}
{defaults}
{dark}</style>{source}"#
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
        }
    }

    #[test]
    fn theme_precedes_author_styles_in_live_and_snapshot_guests() {
        let source = "<style>html{--jc-bg:hotpink}</style><p>ok</p>";
        for web in [false, true] {
            for light in [false, true] {
                let doc = render(source, light, web);
                let (host, guest) = doc.split_once("srcdoc=\"").unwrap();
                assert!(!host.contains("--jc-bg"));
                let (theme, _) = guest
                    .split_once("&lt;/style&gt;&lt;style&gt;html{--jc-bg:hotpink}&lt;/style&gt;&lt;p&gt;ok&lt;/p&gt;")
                    .unwrap();
                let css: String = theme
                    .split_once("&lt;style&gt;")
                    .unwrap()
                    .1
                    .split_whitespace()
                    .collect();
                assert!(css.contains("@font-face"));
                assert!(css.contains("@layerjcode"));
                assert!(css.contains(":where(html)"));
                assert!(css.contains("--jc-bg:var(--bg)"));
                assert!(css.contains("--jc-text:var(--ink)"));
                let (_, rest) = css.split_once("--bg:#fff").unwrap();
                assert!(css.contains("--ink:#111"));
                assert_eq!(rest.contains("--bg:#111"), !light);
            }
        }
    }
}
