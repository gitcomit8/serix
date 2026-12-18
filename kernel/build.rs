/* Keep high-half linker options local to the kernel binary. */
fn main() {
	let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
	println!("cargo:rerun-if-changed=linker.ld");
	println!("cargo:rustc-link-arg-bins=-T{root}/linker.ld");
	for flag in [
		"--nmagic",
		"-zmax-page-size=0x1000",
		"-zcommon-page-size=0x1000",
		"-zseparate-code",
	] {
		println!("cargo:rustc-link-arg-bins={flag}");
	}
}
