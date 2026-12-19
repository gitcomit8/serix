extern crate alloc;
use alloc::{string::String, vec::Vec};

/* normalize - Resolve a display path without crossing the root. */
pub fn normalize(cwd: &str, path: &str) -> Option<String> {
	let base = if path.starts_with('/') { "" } else { cwd };
	let mut parts = Vec::new();
	for part in base.split('/').chain(path.split('/')) {
		match part {
			"" | "." => (),
			".." => {
				parts.pop()?;
			}
			name if name.len() <= 112 && !name.contains('\0') => parts.push(name),
			_ => return None,
		}
	}
	Some(alloc::format!("/{}", parts.join("/")))
}

#[test]
fn paths() {
	assert_eq!(
		normalize("/usr/bin", ".././lib").as_deref(),
		Some("/usr/lib")
	);
	assert_eq!(normalize("/usr", "//bin/").as_deref(), Some("/bin"));
	for path in ["../bin", "a/../../bin", "a\0b"] {
		assert!(normalize("/", path).is_none());
	}
}
