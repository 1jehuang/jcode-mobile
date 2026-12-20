// The empty editor and the opening screen each need the first pose before
// GPUI can return from the tap. Bake only their two phone-scale alpha masks.
// Reuse the actual CPU ink renderer, not an independently maintained image.
#[allow(dead_code)]
#[path = "src/ink.rs"]
mod ink;

fn main() {
    println!("cargo:rerun-if-changed=src/ink.rs");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    for points in [88, 120] {
        let side = points * 2;
        let mask: Vec<u8> = ink::draw(ink::Spin::default().orient, side, side, 2.)
            .into_iter()
            .map(|a| (a * 255.).round() as u8)
            .collect();
        assert_eq!(mask.len(), side * side);
        std::fs::write(out.join(format!("idle-{side}.alpha")), mask).unwrap();
    }
}
