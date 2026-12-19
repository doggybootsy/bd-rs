fn main() {
	std::thread::Builder::new()
		.name("inspector-ui-build".into())
		.stack_size(16 * 1024 * 1024)
		.spawn(|| bd_ui_build::compile("ui"))
		.expect("start inspector UI compiler")
		.join()
		.unwrap_or_else(|error| std::panic::resume_unwind(error));
}
