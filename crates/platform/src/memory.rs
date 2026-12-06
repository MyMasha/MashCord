//! Allocator tuning and periodic heap trimming for a long-running client that decodes media on
//! many threads.

/// How often freed heap memory is returned to the OS while the client runs.
#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "windows"))]
const TRIM_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// Applied once at startup, before worker threads exist. On glibc Linux each GStreamer streaming
/// thread otherwise gets its own arena, and dynamic mmap thresholds keep freed multi-megabyte
/// video frames resident. On Windows, periodic `HeapCompact` returns coalesced free heap blocks
/// after streams or animation batches end.
#[allow(unsafe_code)]
pub fn tune_allocator() {
	#[cfg(all(target_os = "linux", target_env = "gnu"))]
	{
		const M_MMAP_THRESHOLD: i32 = -3;
		const M_ARENA_MAX: i32 = -8;
		const PR_SET_THP_DISABLE: i32 = 41;
		unsafe extern "C" {
			fn mallopt(param: i32, value: i32) -> i32;
			fn prctl(option: i32, ...) -> i32;
		}
		// SAFETY: mallopt only changes allocator tuning and is called before other threads;
		// PR_SET_THP_DISABLE only sets a process flag and takes no pointers.
		unsafe {
			mallopt(M_MMAP_THRESHOLD, 1024 * 1024);
			mallopt(M_ARENA_MAX, 4);
			prctl(PR_SET_THP_DISABLE, 1usize, 0usize, 0usize, 0usize);
		}
	}
	#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "windows"))]
	{
		let _ = std::thread::Builder::new()
			.name("mashcord-memory".into())
			.spawn(|| {
				loop {
					std::thread::sleep(TRIM_INTERVAL);
					release_freed_memory();
				}
			});
	}
}

/// Returns freed allocator memory to the system, such as once playback or a poster batch ends.
/// Elsewhere this does nothing.
#[allow(unsafe_code)]
pub fn release_freed_memory() {
	#[cfg(all(target_os = "linux", target_env = "gnu"))]
	{
		unsafe extern "C" {
			fn malloc_trim(pad: usize) -> i32;
		}
		// SAFETY: glibc's malloc_trim is thread-safe and only releases free pages.
		unsafe {
			malloc_trim(0);
		}
	}
	#[cfg(target_os = "windows")]
	{
		unsafe extern "system" {
			fn GetProcessHeap() -> *mut core::ffi::c_void;
			fn HeapCompact(heap: *mut core::ffi::c_void, flags: u32) -> usize;
		}
		// SAFETY: GetProcessHeap returns the default serialized process heap; HeapCompact(h, 0)
		// is thread-safe and only coalesces and decommits free pages.
		unsafe {
			let heap = GetProcessHeap();
			if !heap.is_null() {
				HeapCompact(heap, 0);
			}
		}
	}
}
