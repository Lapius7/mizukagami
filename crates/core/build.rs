fn main() {
    println!("cargo:rerun-if-changed=playfair");
    println!("cargo:rerun-if-changed=../../brand.env");
    for line in std::fs::read_to_string("../../brand.env").expect("brand.env").lines() {
        if let Some((k, v)) = line.split_once('=') {
            if !k.starts_with('#') {
                println!("cargo:rustc-env={}={}", k.trim(), v.trim());
            }
        }
    }
    cc::Build::new()
        .files(["hand_garble", "modified_md5", "omg_hax", "playfair", "sap_hash"].map(|f| format!("playfair/{f}.c")))
        .opt_level(2)
        .warnings(false)
        .compile("playfair");
}
