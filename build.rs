// Bake the opening poses and static environment marks so drawing the editor
// never needs to raymarch them. Use the same ink renderer as the live objects.
#[allow(dead_code)]
#[path = "src/ink.rs"]
mod ink;

fn main() {
    println!("cargo:rerun-if-changed=src/ink.rs");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let (empty, active) = ink::kernel_icons();
    std::fs::write(out.join("kernel-empty.alpha"), empty).unwrap();
    std::fs::write(out.join("kernel-active.alpha"), active).unwrap();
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
