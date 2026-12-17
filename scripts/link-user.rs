/* Link each daemon at the userspace base even during a workspace build. */
fn main() {
	let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
	println!("cargo:rerun-if-changed=../user.ld");
	println!("cargo:rustc-link-arg-bins=-T{root}/../user.ld");
	println!("cargo:rustc-link-arg-bins=-no-pie");
}
