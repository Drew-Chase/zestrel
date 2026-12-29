use chrono::Timelike;

fn main() {
	println!("cargo:rerun-if-changed=src");
	generate_build_number();
}

fn generate_build_number() {
	let now = chrono::Local::now();
	println!(
		"cargo:rustc-env=BUILD={}.{:06}",
		now.format("%Y%m%d"),
		now.num_seconds_from_midnight()
	);
}
