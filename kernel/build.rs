fn main() {
    let root = env!("CARGO_MANIFEST_DIR");
    println!("cargo::rerun-if-changed=kernel.ld");
    // The first loader supports fixed-address ELF executables, not static PIE.
    println!("cargo::rustc-link-arg-bin=citros-kernel=--no-pie");
    println!("cargo::rustc-link-arg-bin=citros-kernel=-T{root}/kernel.ld");
}
