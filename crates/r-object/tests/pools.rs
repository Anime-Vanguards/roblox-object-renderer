//! Thread pools start with the work that needs them, and hold to their limits. The tests of this
//! file start none of the renderer's pools (the service's job threads are plain threads), so that the
//! process stays as a program on the library is before any work.

/// Giving free memory back asks each pool's threads to collect their own; a pool no work has
/// started stays unstarted (it took its threads and their heaps to free nothing).
#[test]
fn releasing_free_memory_starts_no_thread_pool() {
	r_object::release_free_memory();
	assert!(!r_object::render::inner_pool_started(), "the renderer's inner pool was started");
	// rayon's global pool can be built once: still to be built means nothing started it
	assert!(rayon::ThreadPoolBuilder::new().num_threads(1).build_global().is_ok(), "rayon's global pool was started");
}

/// A `/batch` request runs its jobs within the service's job limit (`R_OBJECT_SERVICE_JOBS`): the request
/// holds one job thread, and its jobs run on that thread and on helpers lent from the same limit,
/// beside the other requests' jobs. With a limit of three, two batches of ten jobs and four single
/// jobs never run more than three jobs at once, every job runs once, and a batch never waits for a
/// thread it holds itself. (A batch started a thread for each of its jobs before, whatever the limit.)
#[test]
fn a_batch_never_runs_more_jobs_at_once_than_the_job_limit() {
	use std::sync::Arc;
	use std::sync::atomic::{AtomicUsize, Ordering};
	use std::time::{Duration, Instant};
	const LIMIT: usize = 3;
	let (running, most, done) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
	let job = {
		let (running, most, done) = (running.clone(), most.clone(), done.clone());
		move || {
			most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
			std::thread::sleep(Duration::from_millis(5));
			running.fetch_sub(1, Ordering::SeqCst);
			done.fetch_add(1, Ordering::SeqCst);
		}
	};
	// what a connection asks for: one job, or a batch of so many
	let service = r_object::service::Workers::new(LIMIT, usize::MAX, Duration::from_millis(100), move |jobs: usize| {
		if jobs == 1 {
			job();
		} else {
			let results = r_object::service::side_by_side(jobs, |_| job());
			assert!(results.iter().all(Option::is_some));
		}
	});
	for jobs in [1, 10, 1, 10, 1, 1] {
		assert!(service.take(jobs).is_ok());
	}
	let deadline = Instant::now() + Duration::from_secs(60);
	while !(done.load(Ordering::SeqCst) == 24 && service.resting()) {
		assert!(Instant::now() < deadline, "{} of 24 jobs ran", done.load(Ordering::SeqCst));
		std::thread::sleep(Duration::from_millis(2));
	}
	assert_eq!(done.load(Ordering::SeqCst), 24);
	assert!(most.load(Ordering::SeqCst) <= LIMIT, "{} jobs ran at once, the limit is {LIMIT}", most.load(Ordering::SeqCst));
	assert_eq!(most.load(Ordering::SeqCst), LIMIT, "the limit's room was used");
	assert!(!r_object::render::inner_pool_started(), "a batch's helpers are not the renderer's pool");
}
