//! Allocator trimming for a long-running client that decodes media on many threads.
//! Linux glibc trims freed arenas via `mallopt`/`malloc_trim`; Windows compacts the default
//! process heap via `HeapCompact` so decommitted pages return to the OS.

/// How often freed heap/arena memory is handed back while the client runs.
#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "windows"))]
const TRIM_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// Applied once at startup, before worker threads exist.
///
/// On Linux glibc, each GStreamer streaming thread otherwise gets its own arena, and glibc's
/// dynamic mmap threshold moves multi-megabyte video frames into those arenas once one is freed;
/// every arena then keeps tens of MB of freed frames resident. A fixed 1 MiB threshold maps such
/// buffers separately, so freeing them returns the memory, and four arenas bound what the
/// remaining heaps can keep. Transparent huge pages are disabled for the process so a single live
/// chunk cannot keep an entire 2 MiB page resident.
///
/// On both Linux glibc and Windows, a background thread trims/compacts periodically so freed
/// media/animation buffers return to the operating system instead of inflating Task Manager RSS.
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

/// Returns freed allocator memory to the system, such as once playback, a poster batch, or an
/// idle animation/texture sweep ends. Elsewhere this does nothing.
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
			fn GetProcessHeap() -> *mut std::ffi::c_void;
			fn HeapCompact(heap: *mut std::ffi::c_void, flags: u32) -> usize;
		}
		// SAFETY: GetProcessHeap returns the default process heap handle; HeapCompact with
		// flags = 0 is serialized by the OS heap lock and only coalesces/decommits free blocks.
		unsafe {
			let heap = GetProcessHeap();
			if !heap.is_null() {
				let _ = HeapCompact(heap, 0);
			}
		}
	}
}
