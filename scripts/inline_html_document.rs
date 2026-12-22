//! Generate an actual mobile preview wrapper for WebKit and Android fixtures.
//! rustc --edition=2024 scripts/inline_html_document.rs -o <binary>
//! <binary> [--offline] [--light] < page.html > wrapped.html
#[path = "../src/app/inline_html/document.rs"]
mod document;

fn main() -> std::io::Result<()> {
    let (mut web, mut light) = (true, false);
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--offline" => web = false,
            "--light" => light = true,
            _ => panic!("expected --offline or --light"),
        }
    }
    let html = std::io::read_to_string(std::io::stdin())?;
    print!("{}", document::render(&html, light, web));
    Ok(())
}
