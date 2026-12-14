use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SendError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) type Task<T> = Arc<dyn Fn(&Path) -> io::Result<T> + Send + Sync>;

struct Worker<T> {
    jobs: Sender<PathBuf>,
    results: Receiver<io::Result<T>>,
}

pub(crate) struct Pending<T> {
    worker: Worker<T>,
    started: Instant,
}

pub(crate) enum Reply<T> {
    Done(io::Result<T>),
    TimedOut(Pending<T>),
    Lost,
}

pub(crate) struct Pool<T> {
    name: &'static str,
    task: Task<T>,
    idle: Vec<Worker<T>>,
    capacity: usize,
}

impl<T: Send + 'static> Pool<T> {
    pub(crate) fn new(name: &'static str, task: Task<T>, capacity: usize) -> Self {
        Self { name, task, idle: Vec::new(), capacity }
    }

    pub(crate) fn launch(&mut self, path: PathBuf) -> io::Result<Pending<T>> {
        let path = match self.idle.pop() {
            Some(worker) => match worker.jobs.send(path) {
                Ok(()) => return Ok(Pending::new(worker)),
                Err(SendError(returned)) => returned,
            },
            None => path,
        };
        let worker = self.spawn()?;
        worker
            .jobs
            .send(path)
            .map_err(|_| io::Error::other("a new probe thread ended before it took its work"))?;
        Ok(Pending::new(worker))
    }

    fn spawn(&self) -> io::Result<Worker<T>> {
        let (jobs, requests) = mpsc::channel::<PathBuf>();
        let (replies, results) = mpsc::channel();
        let task = Arc::clone(&self.task);
        thread::Builder::new().name(self.name.to_owned()).spawn(move || {
            for path in requests {
                if replies.send(task(&path)).is_err() {
                    break;
                }
            }
        })?;
        Ok(Worker { jobs, results })
    }
}

impl<T> Pool<T> {
    fn recycle(&mut self, worker: Worker<T>) {
        if self.idle.len() < self.capacity {
            self.idle.push(worker);
        }
    }
}

impl<T> Pending<T> {
    fn new(worker: Worker<T>) -> Self {
        Self { worker, started: Instant::now() }
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub(crate) fn wait(self, within: Duration, pool: &mut Pool<T>) -> Reply<T> {
        match self.worker.results.recv_timeout(within) {
            Ok(result) => {
                pool.recycle(self.worker);
                Reply::Done(result)
            }
            Err(RecvTimeoutError::Timeout) => Reply::TimedOut(self),
            Err(RecvTimeoutError::Disconnected) => Reply::Lost,
        }
    }

    pub(crate) fn poll(self, pool: &mut Pool<T>) -> Option<Self> {
        match self.worker.results.try_recv() {
            Ok(_) => {
                pool.recycle(self.worker);
                None
            }
            Err(TryRecvError::Empty) => Some(self),
            Err(TryRecvError::Disconnected) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::{self, ThreadId};
    use std::time::{Duration, Instant};

    use super::{Pending, Pool, Reply, Task, Worker};

    struct Gate {
        open: Mutex<bool>,
        changed: Condvar,
    }

    impl Gate {
        fn closed() -> Arc<Self> {
            Arc::new(Self { open: Mutex::new(false), changed: Condvar::new() })
        }

        fn wait(&self) {
            let mut open = self.open.lock().unwrap();
            while !*open {
                open = self.changed.wait(open).unwrap();
            }
        }

        fn release(&self) {
            *self.open.lock().unwrap() = true;
            self.changed.notify_all();
        }
    }

    const LONG: Duration = Duration::from_secs(10);

    fn who_runs_it() -> Task<ThreadId> {
        Arc::new(|_| Ok(thread::current().id()))
    }

    fn done<T>(reply: Reply<T>) -> T {
        match reply {
            Reply::Done(result) => result.unwrap(),
            Reply::TimedOut(_) => panic!("the probe missed its deadline"),
            Reply::Lost => panic!("the worker was lost"),
        }
    }

    fn eventually(mut condition: impl FnMut() -> bool) -> bool {
        let started = Instant::now();
        while started.elapsed() < LONG {
            if condition() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        condition()
    }

    #[test]
    fn a_worker_takes_the_next_probe_after_it_answered() {
        let mut pool = Pool::new("probe-test", who_runs_it(), 4);
        let mut threads = HashSet::new();
        for _ in 0..5 {
            let pending = pool.launch(PathBuf::from("/a")).unwrap();
            threads.insert(done(pending.wait(LONG, &mut pool)));
        }
        assert_eq!(threads.len(), 1);
        assert_eq!(pool.idle.len(), 1);
    }

    #[test]
    fn probes_that_run_together_get_a_worker_each_and_keep_them() {
        let started = Arc::new(AtomicUsize::new(0));
        let gate = Gate::closed();
        let task: Task<ThreadId> = {
            let started = Arc::clone(&started);
            let gate = Arc::clone(&gate);
            Arc::new(move |_| {
                started.fetch_add(1, Ordering::SeqCst);
                gate.wait();
                Ok(thread::current().id())
            })
        };
        let mut pool = Pool::new("probe-test", task, 4);
        let flights: Vec<Pending<ThreadId>> =
            (0..4).map(|_| pool.launch(PathBuf::from("/a")).unwrap()).collect();
        assert!(eventually(|| started.load(Ordering::SeqCst) == 4), "not all four ran at once");
        gate.release();
        let first: HashSet<ThreadId> =
            flights.into_iter().map(|pending| done(pending.wait(LONG, &mut pool))).collect();
        assert_eq!(first.len(), 4);
        assert_eq!(pool.idle.len(), 4);

        let again: HashSet<ThreadId> = (0..4)
            .map(|_| pool.launch(PathBuf::from("/a")).unwrap())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|pending| done(pending.wait(LONG, &mut pool)))
            .collect();
        assert!(again.is_subset(&first), "a new thread was started");
    }

    #[test]
    fn a_probe_that_misses_its_deadline_keeps_its_worker_and_leaves_the_others_free() {
        let gate = Gate::closed();
        let seen = Arc::new(Mutex::new(HashSet::new()));
        let task: Task<ThreadId> = {
            let gate = Arc::clone(&gate);
            let seen = Arc::clone(&seen);
            Arc::new(move |path| {
                let id = thread::current().id();
                seen.lock().unwrap().insert(id);
                if path.ends_with("slow") {
                    gate.wait();
                }
                Ok(id)
            })
        };
        let mut pool = Pool::new("probe-test", task, 4);

        let slow = pool.launch(PathBuf::from("/slow")).unwrap();
        let Reply::TimedOut(slow) = slow.wait(Duration::from_millis(20), &mut pool) else {
            panic!("the slow probe answered");
        };
        assert!(slow.elapsed() >= Duration::from_millis(20));
        assert_eq!(pool.idle.len(), 0);

        let fast = pool.launch(PathBuf::from("/fast")).unwrap();
        done(fast.wait(LONG, &mut pool));
        assert_eq!(pool.idle.len(), 1);

        let slow = slow.poll(&mut pool).expect("the slow probe is still in flight");
        gate.release();
        let mut slow = Some(slow);
        assert!(eventually(|| {
            slow = slow.take().and_then(|pending| pending.poll(&mut pool));
            slow.is_none()
        }));
        assert_eq!(pool.idle.len(), 2);

        for _ in 0..4 {
            let pending = pool.launch(PathBuf::from("/fast")).unwrap();
            done(pending.wait(LONG, &mut pool));
        }
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_task_that_panics_loses_its_worker_and_the_pool_starts_another() {
        let task: Task<ThreadId> = Arc::new(|path| {
            assert!(!path.ends_with("boom"), "a probe that fails on purpose");
            Ok(thread::current().id())
        });
        let mut pool = Pool::new("probe-test", task, 4);

        let doomed = pool.launch(PathBuf::from("/boom")).unwrap();
        assert!(matches!(doomed.wait(LONG, &mut pool), Reply::Lost));
        assert_eq!(pool.idle.len(), 0);

        let next = pool.launch(PathBuf::from("/fine")).unwrap();
        done(next.wait(LONG, &mut pool));
        assert_eq!(pool.idle.len(), 1);
    }

    #[test]
    fn a_failed_task_is_a_result_and_the_worker_stays() {
        let task: Task<u8> = Arc::new(|_| Err(io::Error::from(io::ErrorKind::PermissionDenied)));
        let mut pool = Pool::new("probe-test", task, 4);

        let pending = pool.launch(PathBuf::from("/a")).unwrap();
        let Reply::Done(result) = pending.wait(LONG, &mut pool) else {
            panic!("the probe did not answer");
        };

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(pool.idle.len(), 1);
    }

    #[test]
    fn a_pool_keeps_no_more_idle_workers_than_its_capacity_and_the_rest_end() {
        let gate = Gate::closed();
        let task: Task<()> = {
            let gate = Arc::clone(&gate);
            Arc::new(move |_| {
                gate.wait();
                Ok(())
            })
        };
        let mut pool = Pool::new("probe-test", Arc::clone(&task), 2);
        let flights: Vec<Pending<()>> =
            (0..4).map(|_| pool.launch(PathBuf::from("/a")).unwrap()).collect();
        assert_eq!(Arc::strong_count(&task), 6);
        gate.release();
        for pending in flights {
            done(pending.wait(LONG, &mut pool));
        }

        assert_eq!(pool.idle.len(), 2);
        assert!(eventually(|| Arc::strong_count(&task) == 4), "{}", Arc::strong_count(&task));
    }

    #[test]
    fn dropping_the_pool_ends_its_idle_workers() {
        let task: Task<()> = Arc::new(|_| Ok(()));
        let mut pool = Pool::new("probe-test", Arc::clone(&task), 4);
        let pending = pool.launch(PathBuf::from("/a")).unwrap();
        done(pending.wait(LONG, &mut pool));
        assert_eq!(Arc::strong_count(&task), 3);

        drop(pool);

        assert!(eventually(|| Arc::strong_count(&task) == 1), "{}", Arc::strong_count(&task));
    }

    #[test]
    fn an_idle_worker_that_is_gone_is_replaced_and_not_reused() {
        let mut pool = Pool::new("probe-test", who_runs_it(), 4);
        let (jobs, requests) = mpsc::channel::<PathBuf>();
        let (_replies, results) = mpsc::channel::<io::Result<ThreadId>>();
        drop(requests);
        pool.idle.push(Worker { jobs, results });

        let pending = pool.launch(PathBuf::from("/a")).unwrap();
        let ran_on = done(pending.wait(LONG, &mut pool));

        assert_ne!(ran_on, thread::current().id());
        assert_eq!(pool.idle.len(), 1);
    }

    #[test]
    fn the_task_gets_the_path_it_was_launched_with() {
        let task: Task<PathBuf> = Arc::new(|path: &Path| Ok(path.to_path_buf()));
        let mut pool = Pool::new("probe-test", task, 1);

        let pending = pool.launch(PathBuf::from("/mnt/data")).unwrap();

        assert_eq!(done(pending.wait(LONG, &mut pool)), PathBuf::from("/mnt/data"));
    }
}
