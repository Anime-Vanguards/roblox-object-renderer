// Resizes the capture Studio's window: cargo run -p r-object --example tools -- resize_capture <width> <height> (physical px)
pub fn main() -> anyhow::Result<()> {
	let args: Vec<i32> = std::env::args().skip(1).map(|a| a.parse().unwrap()).collect();
	let mut studio = r_object::studio::CaptureStudio::connect()?;
	let window = studio.window()?;
	r_object::studio::capture::resize(window.hwnd, args[0], args[1])?;
	std::thread::sleep(std::time::Duration::from_millis(800));
	let viewport = studio.viewport()?;
	let window = studio.window()?;
	println!("window {}x{} viewport {}x{} logical", window.width, window.height, viewport.0, viewport.1);
	Ok(())
}
