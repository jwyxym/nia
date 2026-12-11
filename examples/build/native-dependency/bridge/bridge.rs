#![no_std]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
	loop {}
}

#[no_mangle]
pub extern "C" fn native_bridge_add(left: i32, right: i32) -> i32 {
	// Wrapping addition never introduces an overflow-panic path, even in debug.
	left.wrapping_add(right)
}
